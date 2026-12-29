import { fetch } from "exact:http"
import { read, write, remove } from "exact:secrets"

export const grants = `net.fetch http://192.168.1.2:8787
secret.keep auth.token
fs.read app:/tmp/picked`

// A release build cannot keep a client between calls, so every call reads the token again.
const api = "http://192.168.1.2:8787/v1"
const empty = { id: "", name: "", email: "", error: "", photo: "", notify: true }
const unreachable = "Could not reach Chater. Try again."

export async function account(operation: string, name: string, email: string, password: string) {
  try {
    if (operation === "restore" || operation === "logout") {
      const token = await read("auth.token")
      if (!token) return empty
      const headers = { Authorization: "Bearer " + token }
      const logout = operation === "logout"
      const response = await fetch(api + (logout ? "/auth/logout" : "/me"), {
        method: logout ? "POST" : "GET", headers
      })
      if (response.status === 401 || (logout && response.status === 204)) {
        await remove("auth.token")
        return empty
      }
      if (response.status !== 200) return { ...empty, error: unreachable }
      const user = JSON.parse(new TextDecoder().decode(response.body))
      return toAccount(user)
    }
    const response = await fetch(api + "/auth/" + operation, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name, email, password })
    })
    const result = JSON.parse(new TextDecoder().decode(response.body))
    if (response.status !== 200) return { ...empty, error: result.message }
    await write("auth.token", result.token)
    return toAccount(result.user)
  } catch {
    return { ...empty, error: "Could not access your account. Try again." }
  }
}

export async function socketTicket(): Promise<string> {
  const token = await read("auth.token")
  if (!token) return ""
  const response = await fetch(api + "/ws-ticket", {
    method: "POST", headers: { Authorization: "Bearer " + token }
  })
  if (response.status === 401) return ""
  if (response.status !== 200) throw new Error("Could not connect")
  return JSON.parse(new TextDecoder().decode(response.body)).ticket
}

type Saved = {
  id: string, conversation_id: string, sender_id: string, sender_name: string,
  client_id: string, sequence: number, text: string, sent_at: number, status: string,
  reactions?: { user_id: string, emoji: string }[],
  media?: { id: string, width: number, height: number } | null
  reply_to?: { id: string, sender_id: string, sender_name: string, text: string, photo: boolean, deleted?: boolean } | null
  edited?: boolean
  deleted?: boolean
}
type Summary = {
  id: string, kind: string, title: string, peer_id: string | null, last_sequence: number,
  last_message: Saved | null, delivered: number, unread_count: number,
  peer_email?: string | null, avatar_key?: string | null, member_count: number, online?: boolean
  // The last sequence I cleared from this chat.
  cleared?: number
}

// A signed-in request. With a body and no method it is a POST.
async function request(path: string, body?: object, method?: string): Promise<{ status: number, data: any }> {
  const token = await read("auth.token")
  if (!token) return { status: 401, data: null }
  const response = await fetch(api + path, body === undefined
    ? { method: method ?? "GET", headers: { Authorization: "Bearer " + token } }
    : {
      method: method ?? "POST",
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: JSON.stringify(body)
    })
  const text = new TextDecoder().decode(response.body)
  return { status: response.status, data: text ? JSON.parse(text) : null }
}

// Times are formatted here by arithmetic: `offset` is the phone's zone in minutes.
const DAY = 86400000
const weekdays = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]
const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
const dayOf = (at: number, offset: number) => Math.floor((at + offset * 60000) / DAY)
const two = (n: number) => (n < 10 ? "0" : "") + n

function clock(at: number, offset: number): string {
  const minutes = Math.floor((at + offset * 60000 - dayOf(at, offset) * DAY) / 60000)
  return two(Math.floor(minutes / 60)) + ":" + two(minutes % 60)
}

// Day number to "5 Dec", after Howard Hinnant's civil_from_days.
function date(day: number): string {
  const z = day + 719468
  const doe = z - Math.floor(z / 146097) * 146097
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365)
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100))
  const mp = Math.floor((5 * doy + 2) / 153)
  return (doy - Math.floor((153 * mp + 2) / 5) + 1) + " " + months[+(mp < 10 ? mp + 2 : mp - 10)]
}

function dayLabel(day: number, today: number): string {
  if (day >= today) return "Today"
  if (day === today - 1) return "Yesterday"
  return today - day < 7 ? weekdays[+((day + 4) % 7)] : date(day)
}

// The pictures bundled in the app. Someone who has not chosen one keeps one picked by their ID.
const pictures = ["luffy", "saitama", "uzumaki", "oggy", "baiju"]
const picture = (key: string) => "assets/avatars/" + key + ".jpg"

// A photo the server keeps. An `image` element sends no token, so its ID is the permission.
const mediaUrl = (id: string) => api + "/media/" + id

// A photo shows 220 wide in a bubble, and between 140 and 300 tall.
const shownHeight = (m: { width: number, height: number }) =>
  Math.min(300, Math.max(140, Math.round(220 * m.height / m.width)))

function photo(key: string | null | undefined, id: string): string {
  if (key?.startsWith("m-")) return mediaUrl(key.slice(2))
  if (key && pictures.includes(key)) return picture(key)
  let sum = 0
  for (let i = 0; i < id.length; i++) sum += id.charCodeAt(i)
  return picture(pictures[+(sum % pictures.length)])
}

function toAccount(user: any) {
  return {
    id: user.id, name: user.name, email: user.email, error: "",
    photo: photo(user.avatar_key, user.id), notify: user.notifications_enabled !== false
  }
}

// A message split around the members tagged in it; empty when no one is.
function tagged(text: string, names: string[]) {
  const pieces = text.split("@")
  const parts: { key: number, text: string, tag: boolean }[] = []
  let plain = pieces[0]
  for (let i = 1; i < pieces.length; i++) {
    const piece = pieces[+i]
    let found = ""
    for (const name of names) {
      // A longer name wins, and a name must not run on into another word.
      const next = piece.charAt(name.length)
      if (name.length > found.length && next.toLowerCase() === next.toUpperCase()
        && piece.toLowerCase().startsWith(name.toLowerCase())) found = name
    }
    if (!found || parts.length > 29) {
      plain += "@" + piece
      continue
    }
    if (plain) parts.push({ key: parts.length, text: plain, tag: false })
    parts.push({ key: parts.length, text: "@" + piece.slice(0, found.length), tag: true })
    plain = piece.slice(found.length)
  }
  if (parts.length === 0) return parts
  if (plain) parts.push({ key: parts.length, text: plain, tag: false })
  return parts
}

function tally(reactions: Saved["reactions"], me: string) {
  const all = reactions ?? []
  return [...new Set(all.map(r => r.emoji))].sort().slice(0, 64).map(emoji => {
    const who = all.filter(r => r.emoji === emoji)
    return { emoji, count: who.length, mine: who.some(r => r.user_id === me) }
  })
}

// The reactions on offer. The server reads them from a folder, so new ones need no app build.
export async function reactionList() {
  try {
    const reply = await request("/reactions")
    if (reply.status !== 200) return { ok: false, reactions: [] }
    const origin = api.slice(0, -"/v1".length)
    return {
      ok: true,
      reactions: reply.data.reactions.slice(0, 64).map((r: any) =>
        ({ emoji: r.emoji, offered: r.offered, picture: r.url ? origin + r.url : "" }))
    }
  } catch {
    return { ok: false, reactions: [] }
  }
}

function toChat(c: Summary, me: string, open: string, offset: number, now: number) {
  const last = c.last_message
  const group = c.kind === "group"
  const from = last && group && last.sender_id !== me ? last.sender_name + ": " : ""
  let time = ""
  if (last) {
    const day = dayOf(last.sent_at, offset)
    const today = dayOf(now, offset)
    const label = dayLabel(day, today)
    time = label === "Today" ? clock(last.sent_at, offset)
      : label === "Yesterday" || today - day >= 7 ? label : label.slice(0, 3)
  }
  return {
    id: c.id, name: c.title, short: c.title.split(" ")[0], photo: photo(c.avatar_key, c.peer_id ?? c.id),
    preview: last ? (from + (last.deleted ? "Message deleted" : last.text || (last.media ? "📷 Photo" : ""))).slice(0, 120) : "No messages yet", time,
    unread: c.id === open ? 0 : c.unread_count, online: c.online === true, typing: false, group,
    peer: c.peer_id ?? "", email: c.peer_email ?? "", members: c.member_count,
    status: last && last.sender_id === me ? last.status : ""
  }
}

// Saved messages of one chat, in order, as the screen shows them.
// A request from Claude on the PC ends with the words that answer it (bridge/channel.py).
const request_for_permission = /\n\nReply yes ([a-km-z]{5}) or no \1$/
const verdict = /^\s*(y|yes|n|no)\s+([a-km-z]{5})\s*$/i

function toMessages(saved: Saved[], chat: Summary, me: string, names: string[], offset: number, now: number) {
  const verdicts = new Map<string, string>()
  for (const m of saved) {
    const found = m.sender_id === me ? verdict.exec(m.text) : null
    if (found) verdicts.set(found[2].toLowerCase(), found[1][0].toLowerCase() === "y" ? "Allowed" : "Denied")
  }
  const today = dayOf(now, offset)
  let previous = -1
  return saved.map(m => {
    const day = dayOf(m.sent_at, offset)
    const newDay = day !== previous
    previous = day
    const mine = m.sender_id === me
    const ask = !mine && chat.kind === "direct" ? request_for_permission.exec(m.text) : null
    const body = ask ? m.text.slice(0, ask.index) : m.text
    return {
      // My own messages keep the ID made on this phone, so a sent one does not jump.
      id: mine ? m.client_id : m.id, chat: chat.id, body, mine,
      ask: ask?.[1] ?? "", verdict: ask ? verdicts.get(ask[1]) ?? "" : "",
      sender: chat.kind === "group" && !mine ? m.sender_name : "",
      time: clock(m.sent_at, offset), day: dayLabel(day, today), newDay, status: mine ? m.status : "",
      parts: tagged(body, names), server: m.id, tallies: tally(m.reactions, me),
      media: m.media ? mediaUrl(m.media.id) : "", tall: m.media ? shownHeight(m.media) : 0,
      quoteId: m.reply_to?.id ?? "",
      quoteName: !m.reply_to ? "" : m.reply_to.sender_id === me ? "You" : m.reply_to.sender_name,
      quoteText: !m.reply_to ? "" : m.reply_to.deleted ? "Deleted message" : m.reply_to.text || (m.reply_to.photo ? "📷 Photo" : ""),
      edited: !!m.edited && !m.deleted, deleted: !!m.deleted
    }
  })
}

// The chat list, and the open chat from sequence `from` (0 means its latest 30 messages).
// It also reports what arrived as delivered, and the open chat as read. For reading offline it
// returns the latest messages of recent chats whose newest is not among `held`, the server IDs kept.
export async function syncChats(me: string, open: string, from: number, offset: number, now: number, held: string) {
  const failed = (error: string) => ({ error, me, chats: [], chat: "", messages: [], first: 0, more: false, others: [] })
  try {
    const list = await request("/conversations")
    if (list.status === 401) {
      await remove("auth.token")
      return failed("signed-out")
    }
    if (list.status !== 200) return failed(unreachable)
    const summaries: Summary[] = list.data.conversations.slice(0, 256)
    const current = summaries.find(c => c.id === open)
    let messages: any[] = []
    let first = 0
    const cleared = current?.cleared ?? 0
    if (current && current.last_sequence > cleared) {
      first = Math.max(cleared + 1, from > 0 ? from : current.last_sequence - 29, current.last_sequence - 499)
      const saved: Saved[] = []
      let after: number | null = first - 1
      while (after !== null && saved.length < 500) {
        const page: { status: number, data: any } = await request(`/conversations/${open}/messages?after=${after}&limit=100`)
        if (page.status !== 200) return failed(unreachable)
        saved.push(...page.data.messages)
        after = page.data.next_cursor
      }
      let names: string[] = []
      if (current.kind === "group" && saved.some(m => m.text.includes("@"))) {
        const roster = await request(`/conversations/${open}/members`)
        if (roster.status === 200) names = roster.data.members.map((p: any) => p.name)
      }
      messages = toMessages(saved.slice(0, 500), current, me, names, offset, now)
      if (current.unread_count > 0) {
        await request(`/conversations/${open}/read`, { sequence: saved[+(saved.length - 1)].sequence })
      }
    }
    const others: ReturnType<typeof toMessages> = []
    const known = held.split(" ")
    // Eight chats of twenty stay within what the phone keeps, so none is fetched twice.
    for (const c of summaries.slice(0, 8)) {
      if (c.id === open || !c.last_message || known.includes(c.last_message.id)) continue
      // A chat that cannot be read now is tried at the next sync.
      try {
        const page = await request(`/conversations/${c.id}/messages?limit=20`)
        if (page.status === 200) others.push(...toMessages(page.data.messages.slice(0, 20), c, me, [], offset, now))
      } catch {}
    }
    const waiting = summaries.filter(c =>
      c.id !== open && c.delivered < c.last_sequence && c.last_message?.sender_id !== me)
    for (const c of waiting.slice(0, 20)) {
      await request(`/conversations/${c.id}/delivered`, { sequence: c.last_sequence })
    }
    return {
      error: "", me, chats: summaries.map(c => toChat(c, me, open, offset, now)),
      chat: current ? open : "", messages, first, more: first > (current?.cleared ?? 0) + 1, others
    }
  } catch {
    return failed(unreachable)
  }
}

export async function openChat(me: string, email: string, offset: number, now: number) {
  return chatFrom(me, "/conversations/direct", { email }, offset, now)
}

// `id` is reused on a retry, so the server saves the message once.
// `quoted` is the message answered, or empty.
export async function sendMessage(chat: string, id: string, body: string, quoted: string) {
  try {
    const reply = await request(`/conversations/${chat}/messages`,
      { client_id: id, text: body, reply_to: quoted || undefined })
    const ok = reply.status === 200
    return { id, ok, status: ok ? reply.data.status : "failed" }
  } catch {
    return { id, ok: false, status: "failed" }
  }
}

// Sends an app file as it is. The server turns it upright and makes it smaller.
async function upload(path: string, kind: string): Promise<{ id: string, error: string }> {
  const token = await read("auth.token")
  if (!token) return { id: "", error: unreachable }
  const response = await fetch(api + "/media", {
    method: "POST",
    headers: { Authorization: "Bearer " + token, "Content-Type": kind },
    exactBodyFrom: path
  })
  if (response.status === 413) return { id: "", error: "Choose a photo under 15 MB." }
  if (response.status === 415) return { id: "", error: "That kind of photo is not supported." }
  if (response.status !== 200) return { id: "", error: unreachable }
  return { id: JSON.parse(new TextDecoder().decode(response.body)).id, error: "" }
}

export async function sendPhoto(chat: string, id: string, path: string, kind: string, quoted: string) {
  const failed = { id, ok: false, status: "failed" }
  try {
    const sent = await upload(path, kind)
    if (!sent.id) return failed
    const reply = await request(`/conversations/${chat}/messages`, { client_id: id, text: "", media_id: sent.id, reply_to: quoted || undefined })
    return reply.status === 200 ? { id, ok: true, status: reply.data.status } : failed
  } catch {
    return failed
  }
}

export async function uploadAvatar(path: string, kind: string) {
  try {
    const sent = await upload(path, kind)
    if (!sent.id) return { ...empty, error: sent.error }
    const reply = await request("/me", { avatar_key: "m-" + sent.id }, "PATCH")
    if (reply.status !== 200) return { ...empty, error: reply.data?.message ?? unreachable }
    return toAccount(reply.data)
  } catch {
    return { ...empty, error: unreachable }
  }
}

// A request that answers with a chat to show.
async function chatFrom(me: string, path: string, body: object, offset: number, now: number) {
  try {
    const reply = await request(path, body)
    if (reply.status !== 200) return { error: reply.data?.message ?? unreachable, chat: [] }
    return { error: "", chat: [toChat(reply.data, me, reply.data.id, offset, now)] }
  } catch {
    return { error: unreachable, chat: [] }
  }
}

export async function createGroup(me: string, name: string, ids: string[], offset: number, now: number) {
  return chatFrom(me, "/conversations/group", { name, member_ids: ids }, offset, now)
}

function toContact(p: any) {
  return { id: p.id, name: p.name, email: p.email ?? "", photo: photo(p.avatar_key, p.id) }
}

function toStory(s: any) {
  return {
    id: s.owner_id, name: s.name, short: s.name.split(" ")[0], photo: photo(s.avatar_key, s.owner_id),
    tone: s.tone ?? 1,
    // A photo story keeps its caption where a text story keeps its words.
    text: s.kind === "text" ? s.text ?? "" : "", caption: s.kind === "text" ? "" : s.text ?? "",
    picture: s.media ? mediaUrl(s.media.id) : s.picture_key ? picture(s.picture_key) : ""
  }
}

// Saved contacts, their stories and my own.
export async function syncPeople() {
  const failed = { ok: false, contacts: [], stories: [], mine: [] }
  try {
    const contacts = await request("/contacts")
    const stories = await request("/stories")
    const mine = await request("/me/story")
    if (contacts.status !== 200 || stories.status !== 200) return failed
    if (mine.status !== 200 && mine.status !== 404) return failed
    return {
      ok: true,
      contacts: contacts.data.contacts.slice(0, 256).map(toContact),
      stories: stories.data.stories.slice(0, 16).map(toStory),
      mine: mine.status === 200 ? [toStory(mine.data)] : []
    }
  } catch {
    return failed
  }
}

// A request whose reply only matters as success or a message to show.
async function done(path: string, method: string, body?: object) {
  try {
    const reply = await request(path, body, method)
    const ok = reply.status === 200 || reply.status === 204
    return { ok, error: ok ? "" : reply.data?.message ?? unreachable }
  } catch {
    return { ok: false, error: unreachable }
  }
}

export async function saveContact(me: string, name: string, email: string, offset: number, now: number) {
  const saved = await done("/contacts", "POST", { email, name })
  if (!saved.ok) return { error: saved.error, chat: [] }
  return chatFrom(me, "/conversations/direct", { email }, offset, now)
}

export async function removeContact(id: string) {
  return done("/contacts/" + id, "DELETE")
}

export async function groupMembers(chat: string, me: string) {
  try {
    const reply = await request(`/conversations/${chat}/members`)
    if (reply.status !== 200) return { chat, members: [] }
    return { chat, members: reply.data.members.filter((p: any) => p.id !== me).slice(0, 128).map(toContact) }
  } catch {
    return { chat, members: [] }
  }
}

// An empty argument leaves that setting as it is.
export async function editProfile(name: string, pictured: string, notify: string) {
  const change: { name?: string, avatar_key?: string, notifications_enabled?: boolean } = {}
  if (name) change.name = name
  if (pictured) change.avatar_key = pictured.slice(pictured.lastIndexOf("/") + 1, -4)
  if (notify) change.notifications_enabled = notify === "on"
  try {
    const reply = await request("/me", change, "PATCH")
    if (reply.status !== 200) return { ...empty, error: reply.data?.message ?? unreachable }
    return toAccount(reply.data)
  } catch {
    return { ...empty, error: unreachable }
  }
}

export async function publishStory(path: string, kind: string, caption: string) {
  try {
    const sent = await upload(path, kind)
    if (!sent.id) return { ok: false, error: sent.error }
    return done("/me/story", "PUT", { kind: "photo", media_id: sent.id, caption })
  } catch {
    return { ok: false, error: unreachable }
  }
}

export async function removeStory() {
  return done("/me/story", "DELETE")
}

function toPeer(p: any, id: string, order: number) {
  return { id, name: p.name, email: "", photo: photo(p.avatar_key, id), order: Math.min(order, 2) }
}

// Opening also renews the 30-second lease.
export async function connectOpen() {
  const failed = { ok: false, nearby: [], requests: [] }
  try {
    const reply = await request("/connect/open", {})
    if (reply.status !== 200) return failed
    return {
      ok: true,
      nearby: reply.data.nearby.slice(0, 8).map((p: any, i: number) => toPeer(p, p.id, i)),
      requests: reply.data.requests.slice(0, 8).map((r: any) => (
        { id: r.request_id, incoming: r.incoming, peer: toPeer(r, r.user_id, 0) }))
    }
  } catch {
    return failed
  }
}

export async function connectClose(): Promise<boolean> {
  return (await done("/connect/open", "DELETE")).ok
}

export async function connectBump(): Promise<boolean> {
  try {
    return (await request("/connect/bump", {})).status === 202
  } catch {
    return false
  }
}

export async function connectAsk(user: string) {
  try {
    const reply = await request("/connect/requests", { user_id: user })
    const ok = reply.status === 200
    return {
      ok, id: ok ? reply.data.request_id : "", pending: reply.status === 409,
      error: ok ? "" : reply.data?.message ?? unreachable
    }
  } catch {
    return { ok: false, id: "", pending: false, error: unreachable }
  }
}

export async function connectAccept(id: string) {
  try {
    const reply = await request(`/connect/requests/${id}/accept`, {})
    const ok = reply.status === 200
    return { ok, chat: ok ? reply.data.conversation_id : "", error: ok ? "" : reply.data?.message ?? unreachable }
  } catch {
    return { ok: false, chat: "", error: unreachable }
  }
}

export async function connectDrop(id: string): Promise<boolean> {
  return (await done("/connect/requests/" + id, "DELETE")).ok
}

// An empty emoji takes my reaction back.
export async function react(chat: string, message: string, emoji: string) {
  return done(`/conversations/${chat}/messages/${message}/reaction`, emoji ? "PUT" : "DELETE", emoji ? { emoji } : undefined)
}

export async function editMessage(chat: string, message: string, text: string) {
  return done(`/conversations/${chat}/messages/${message}`, "PATCH", { text })
}

export async function deleteMessage(chat: string, message: string) {
  return done(`/conversations/${chat}/messages/${message}`, "DELETE")
}

// Clears a chat for me alone; with `remove`, also takes it off my list.
export async function forgetChat(chat: string, remove: boolean) {
  return remove ? done(`/conversations/${chat}`, "DELETE") : done(`/conversations/${chat}/clear`, "POST")
}

// Where the server alerts this phone, for as long as this sign-in lasts.
export async function savePush(token: string) {
  return done("/me/push", "PUT", { token })
}

// The name I know a saved contact by.
export async function renameContact(email: string, name: string) {
  return done("/contacts", "POST", { email, name })
}
