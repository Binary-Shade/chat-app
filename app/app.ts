import { fetch } from "exact:http"
import { read, write, remove } from "exact:secrets"

export const grants = `net.fetch http://192.168.1.2:8787
secret.keep auth.token
fs.read app:/tmp/picked`

// A release build cannot keep a client between calls, so every call reads the token again.
const api = "http://192.168.1.2:8787/v1"
const empty = { id: "", name: "", email: "", error: "", photo: "", notify: true }
const unreachable = "Could not reach Kuddu Chat. Try again."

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
  // Set for a line about the community, with whom it is about.
  notice?: string | null, about_id?: string | null, about_name?: string | null
}
type Summary = {
  id: string, kind: string, title: string, peer_id: string | null, last_sequence: number,
  last_message: Saved | null, delivered: number, unread_count: number,
  peer_email?: string | null, avatar_key?: string | null, member_count: number, online?: boolean
  // The last sequence I cleared from this chat.
  cleared?: number
  // A community's own.
  about?: string, admin_id?: string | null, creator_id?: string | null, creator_name?: string | null, created_at?: number
  // Of a direct chat: their account was deleted, or I blocked them.
  gone?: boolean, blocked?: boolean
  // A community's end, and whether it has passed.
  ends_at?: number | null, ended?: boolean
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

// What happened in a community, in words. `text` holds the new name when that changed.
function noticeLine(m: Saved, me: string): string {
  const who = m.sender_id === me ? "You" : m.sender_name
  const whom = m.about_id === me ? "you" : m.about_name ?? "someone"
  switch (m.notice) {
    case "created": return who + " created the community"
    case "added": return who + " added " + whom
    case "removed": return who + " removed " + whom
    case "left": return who + " left"
    case "joined": return who + " joined"
    case "ends": return who + " changed the end date"
    case "closed": return who + " closed the community"
    case "admin": return m.about_id === me ? "You are now the admin" : (m.about_name ?? "Someone") + " is now the admin"
    case "name": return who + " named the community “" + m.text + "”"
    case "about": return who + " changed the description"
    case "photo": return who + " changed the picture"
    default: return ""
  }
}

function founded(c: Summary, me: string, offset: number): string {
  if (c.kind !== "group" || !c.created_at) return ""
  const by = c.creator_id === me ? "you" : c.creator_name
  return (by ? "Created by " + by + " · " : "Created ") + date(dayOf(c.created_at, offset))
}

const KEPT_DAYS = 7

function ending(c: Summary, offset: number, now: number): string {
  if (!c.ends_at) return ""
  if (c.ended) return "This community has ended"
  const day = dayOf(c.ends_at, offset)
  const today = dayOf(now, offset)
  const when = day <= today ? "today" : day === today + 1 ? "tomorrow" : date(day)
  return "Ends " + when + " at " + clock(c.ends_at, offset)
}

function toChat(c: Summary, me: string, open: string, offset: number, now: number) {
  const last = c.last_message
  const group = c.kind === "group"
  const from = last && group && !last.notice && last.sender_id !== me ? last.sender_name + ": " : ""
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
    preview: last ? (from + (last.notice ? noticeLine(last, me) : last.deleted ? "Message deleted" : last.text || (last.media ? "📷 Photo" : ""))).slice(0, 120) : "No messages yet", time,
    unread: c.id === open ? 0 : c.unread_count, online: c.online === true, typing: false, group,
    peer: c.peer_id ?? "", email: c.peer_email ?? "", members: c.member_count,
    status: last && !last.notice && last.sender_id === me ? last.status : "",
    about: c.about ?? "", admin: c.admin_id ?? "", founded: founded(c, me, offset),
    gone: c.gone === true, blocked: c.blocked === true,
    ends: ending(c, offset, now), ended: c.ended === true,
    // The server deletes an ended community after `KEPT_DAYS`.
    deletes: c.ends_at ? date(dayOf(c.ends_at + KEPT_DAYS * DAY, offset)) : "",
    seq: c.last_sequence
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
    const notice = m.notice ? noticeLine(m, me) : ""
    const body = notice ? "" : ask ? m.text.slice(0, ask.index) : m.text
    return {
      // My own messages keep the ID made on this phone, so a sent one does not jump.
      id: mine && !notice ? m.client_id : m.id, chat: chat.id, body, mine, notice,
      ask: ask?.[1] ?? "", verdict: ask ? verdicts.get(ask[1]) ?? "" : "",
      sender: chat.kind === "group" && !mine ? m.sender_name : "",
      time: clock(m.sent_at, offset), day: dayLabel(day, today), newDay, status: mine && !notice ? m.status : "",
      parts: tagged(body, names), server: notice ? "" : m.id, tallies: tally(m.reactions, me),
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

export async function createGroup(me: string, name: string, ids: string[], hours: number, offset: number, now: number) {
  return chatFrom(me, "/conversations/group", { name, member_ids: ids, lasts_hours: hours }, offset, now)
}

export async function setCommunityEnd(chat: string, hours: number) {
  return done(`/conversations/${chat}`, "PATCH", { lasts_hours: hours })
}

// The code that opens a community, and its link as a QR picture. `renew` replaces the code.
export async function inviteCode(chat: string, renew: boolean) {
  const failed = (error: string) => ({ chat, code: "", link: "", qr: "", error })
  try {
    const reply = renew
      ? await request(`/conversations/${chat}/invite/reset`, {})
      : await request(`/conversations/${chat}/invite`)
    if (reply.status !== 200) return failed(reply.data?.message ?? unreachable)
    const { code, link, qr } = reply.data
    return { chat, code, link, qr, error: "" }
  } catch {
    return failed(unreachable)
  }
}

export async function joinCommunity(code: string) {
  try {
    const reply = await request("/join", { code })
    const ok = reply.status === 200
    return { ok, chat: ok ? reply.data.conversation_id : "", error: ok ? "" : reply.data?.message ?? unreachable }
  } catch {
    return { ok: false, chat: "", error: unreachable }
  }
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

export async function setBlocked(person: string, blocked: boolean) {
  return done("/blocks/" + person, blocked ? "PUT" : "DELETE")
}

// About one message when it is named, otherwise about the person.
export async function report(person: string, message: string, reason: string) {
  return done("/reports", "POST", message ? { message_id: message, reason } : { user_id: person, reason })
}

export async function deleteAccount(password: string) {
  const result = await done("/me", "DELETE", { password })
  if (result.ok) await remove("auth.token")
  return result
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

export async function editCommunity(chat: string, name: string, about: string) {
  return done(`/conversations/${chat}`, "PATCH", { name, about })
}

export async function setCommunityPicture(chat: string, path: string, kind: string) {
  try {
    const sent = await upload(path, kind)
    if (!sent.id) return { ok: false, error: sent.error }
    return done(`/conversations/${chat}`, "PATCH", { photo_id: sent.id })
  } catch {
    return { ok: false, error: unreachable }
  }
}

export async function addMembers(chat: string, ids: string[]) {
  return done(`/conversations/${chat}/members`, "POST", { member_ids: ids })
}

// Removing myself is leaving.
export async function removeMember(chat: string, user: string) {
  return done(`/conversations/${chat}/members/${user}`, "DELETE")
}

export async function makeAdmin(chat: string, user: string) {
  return done(`/conversations/${chat}/admin`, "PUT", { user_id: user })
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
// An admin adding people names the community, and whoever taps them is invited into it.
export async function connectOpen(circle: string) {
  const failed = { ok: false, nearby: [], requests: [] }
  try {
    const reply = await request("/connect/open" + (circle ? "?circle=" + circle : ""), {})
    if (reply.status !== 200) return failed
    return {
      ok: true,
      nearby: reply.data.nearby.slice(0, 8).map((p: any, i: number) => toPeer(p, p.id, i)),
      requests: reply.data.requests.slice(0, 8).map((r: any) => (
        { id: r.request_id, incoming: r.incoming, peer: toPeer(r, r.user_id, 0),
          circle: r.circle ?? "", community: r.circle_id ?? "" }))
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
      ok, id: ok ? reply.data.request_id : "", pending: reply.status === 409 && reply.data?.error !== "member",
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

// The photo wall: the pictures newest first, and the same ones laid out as a mosaic under each
// day, for everyone and for each person who added some. Places are in twelfths of the width.
type Shot = {
  id: string, url: string, by: string, byId: string, face: string, when: string, index: number,
  x: number, y: number, w: number, h: number
}
type Block = { key: string, by: string, kind: string, day: string, order: number, tall: number, shots: Shot[] }
type Giver = { id: string, name: string, photo: string, count: number }

// Each picture's left, top, width and height.
const patterns = new Map<string, number[][]>([
  ["solo", [[0, 0, 12, 9]]],
  ["duo", [[0, 0, 6, 7], [6, 0, 6, 7]]],
  ["feature", [[0, 0, 8, 8], [8, 0, 4, 4], [8, 4, 4, 4]]],
  ["trio", [[0, 0, 4, 5], [4, 0, 4, 5], [8, 0, 4, 5]]],
  ["mirrored", [[0, 0, 4, 4], [0, 4, 4, 4], [4, 0, 8, 8]]]
])
const turns = ["feature", "trio", "mirrored", "duo"]

function arrange(shots: Shot[], days: string[], by: string, blocks: Block[]) {
  let turn = 0
  let order = 0
  let start = 0
  while (start < shots.length) {
    const day = days[+shots[+start].index]
    let end = start
    while (end < shots.length && days[+shots[+end].index] === day) end++
    blocks.push({ key: by + "-" + day, by, kind: "day", day, order, tall: 0, shots: [] })
    let at = start
    while (at < end) {
      const left = end - at
      // No photo is left alone under a row of others when two rows of two would do.
      let kind = left === 1 ? "solo" : left === 2 || left === 4 ? "duo" : turns[+(turn % turns.length)]
      if (kind === "duo" && left === 3) kind = "feature"
      const places = patterns.get(kind) ?? []
      blocks.push({
        key: by + "-" + shots[+at].id, by, kind, day: "", order: order++,
        tall: Math.max(...places.map(p => p[1] + p[3])),
        shots: places.map((p, i) => ({ ...shots[+(at + i)], x: p[0], y: p[1], w: p[2], h: p[3] }))
      })
      at += places.length
      turn++
    }
    start = end
  }
}

export async function circlePhotos(chat: string, me: string, offset: number, now: number, saved: boolean) {
  const failed = { chat, ok: false, count: 0, shots: [] as Shot[], blocks: [] as Block[], people: [] as Giver[] }
  try {
    const reply = await request(saved ? `/memories/${chat}` : `/conversations/${chat}/photos`)
    if (reply.status !== 200) return failed
    const listed: any[] = saved ? reply.data.shots.filter((p: any) => p.media) : reply.data.photos
    const today = dayOf(now, offset)
    const days: string[] = []
    const people: Giver[] = []
    const shots: Shot[] = listed.slice(0, 500).map((p: any, index: number) => {
      const label = dayLabel(dayOf(p.sent_at, offset), today)
      const by = p.sender_id === me ? "You" : p.sender_name
      const face = photo(p.sender_avatar, p.sender_id)
      days.push(label)
      const giver = people.find(x => x.id === p.sender_id)
      if (giver) giver.count++
      else people.push({ id: p.sender_id, name: by.split(" ")[0], photo: face, count: 1 })
      return {
        id: p.id, url: mediaUrl(p.media.id), by, byId: p.sender_id, face,
        when: label + " · " + clock(p.sent_at, offset), index, x: 0, y: 0, w: 0, h: 0
      }
    })
    const blocks: Block[] = []
    arrange(shots, days, "", blocks)
    if (people.length > 1) {
      for (const giver of people.slice(0, 32)) arrange(shots.filter(s => s.byId === giver.id), days, giver.id, blocks)
    }
    return { chat, ok: true, count: shots.length, shots, blocks: blocks.slice(0, 900), people: people.slice(0, 32) }
  } catch {
    return failed
  }
}

// The recap is one scrapbook for any kind of event, so its cards are made from what happened:
// short events get day tickets, longer ones a calendar, and a card with nothing to show is left out.
type Snap = { id: string, url: string, slot: number }
type Ticket = { key: string, title: string, date: string, count: number, shots: Snap[] }
type Cell = { key: string, num: string, url: string, count: number, inside: boolean, week: number }
type Star = { headline: string, line: string, faces: { id: string, name: string, photo: string }[], shots: (Snap & { by: string })[] }
type Memory = { id: string, title: string, range: string, colour: number, covers: Snap[], photos: number, deletes: string }
type Comment = { id: string, name: string, face: string, text: string, likes: number, slot: number }
type Member = { id: string, name: string, short: string, email: string, photo: string, saved: boolean, slot: number }

// Monday is 0. Day 0 was a Thursday.
const weekdayOf = (day: number) => (day + 3) % 7

// Where the board pins each face, by how many there are, so a few still fill it.
const lookOf = (id: string) => {
  let sum = 0
  for (let i = 0; i < id.length; i++) sum += id.charCodeAt(i)
  return sum % 4
}

const boards = [[], [4], [0, 1], [0, 2, 5], [0, 2, 3, 1], [0, 2, 3, 1, 4], [0, 2, 3, 1, 6, 7], [0, 2, 3, 1, 4, 6, 7], [0, 2, 3, 1, 4, 5, 6, 7]]

const noStory = (chat: string) => ({
  chat, ok: false, saved: false, days: 0, members: 0, messages: 0, photos: 0, people: [] as Member[], range: "", look: 0,
    cards: [] as string[], prints: [] as Snap[], mode: "", tickets: [] as Ticket[], cells: [] as Cell[],
    crew: [] as Member[], star: [] as Star[], quip: "",
    likes: 0, line: "", comments: [] as Comment[]
})

// `r` is the community in numbers, `album` its photos newest first and `said` its messages. A
// memory keeps no messages and only some of the pictures, so a photo there may have none.
function tell(chat: string, r: any, album: any[], said: Saved[], me: string, mine: string, offset: number, saved: boolean) {
  const people: Member[] = r.people.slice(0, 128).map((p: any, slot: number) => ({
    id: p.id, name: p.name, short: p.name.split(" ")[0], email: p.email, photo: photo(p.avatar_key, p.id),
    saved: p.saved, slot
  }))

  // Oldest first.
  const all: any[] = album.slice().reverse()
  const from = dayOf(r.from, offset)
  const to = Math.max(from, dayOf(r.to, offset))
  const byDay = new Map<number, any[]>()
  const givers: { id: string, name: string, photo: string, count: number }[] = []
  for (const p of all) {
    const day = dayOf(p.sent_at, offset)
    const list = byDay.get(day)
    if (list) list.push(p)
    else byDay.set(day, [p])
    const giver = givers.find(g => g.id === p.sender_id)
    if (giver) giver.count++
    else givers.push({ id: p.sender_id, name: p.sender_id === me ? "You" : p.sender_name, photo: photo(p.sender_avatar, p.sender_id), count: 1 })
  }
  givers.sort((x, y) => y.count - x.count)

  // Up to nine pictures spread across the whole event, not just its end.
  const pictured = all.filter(p => p.media)
  const step = Math.max(1, pictured.length / 9)
  const prints: Snap[] = []
  for (let i = 0; i < pictured.length && prints.length < 9; i += step) {
    const p = pictured[+Math.floor(i)]
    prints.push({ id: p.id, url: mediaUrl(p.media.id), slot: prints.length })
  }

  const withPhotos = Array.from(byDay.keys()).sort((x, y) => x - y)
  // A calendar holds five weeks. Shorter than four days, or longer than that, is told in tickets.
  const monday = from - weekdayOf(from)
  const weeks = Math.ceil((to - monday + 1) / 7)
  const calendar = to - from >= 3 && weeks <= 5
  const tickets: Ticket[] = []
  const cells: Cell[] = []
  if (calendar) {
    for (let day = monday; day < monday + weeks * 7; day++) {
      const list = byDay.get(day) ?? []
      const shown = list.find(p => p.media)
      cells.push({
        key: "d" + day, num: date(day).split(" ")[0], url: shown ? mediaUrl(shown.media.id) : "",
        count: list.length, inside: day >= from && day <= to, week: Math.floor((day - monday) / 7)
      })
    }
  } else {
    // The busiest three days, in the order they happened.
    const chosen = withPhotos.slice().sort((x, y) => (byDay.get(y)?.length ?? 0) - (byDay.get(x)?.length ?? 0)).slice(0, 3).sort((x, y) => x - y)
    for (const day of chosen) {
      const list = byDay.get(day) ?? []
      tickets.push({
        key: "t" + day, title: to === from ? "THE DAY" : "DAY " + (day - from + 1), date: date(day), count: list.length,
        shots: list.filter(p => p.media).slice(0, 3).map((p: any, slot: number) => ({ id: p.id, url: mediaUrl(p.media.id), slot }))
      })
    }
  }

  // I was there too, so I lead the board.
  const there = [{ id: me, name: "You", short: "You", email: "", photo: mine, saved: true, slot: 0 }, ...people].slice(0, 8)
  const places = boards[+there.length] ?? []
  const crew: Member[] = there.map((p, i) => ({ ...p, slot: places[+i] ?? 0 }))

  // Whoever added the most has a card of their own, with their pictures. A tie shares it.
  const best = givers.length ? givers[0].count : 0
  const winners = givers.filter(g => g.count === best)
  const star: Star[] = []
  if (best > 0) {
    const theirs = winners.slice(0, 2).map(w => pictured.filter(p => p.sender_id === w.id))
    const shots: (Snap & { by: string })[] = []
    // In a tie, each name goes under its face and on its pictures.
    const tagged = (who: { name: string }) => winners.length > 1 ? who.name.split(" ")[0] : ""
    for (let turn = 0; shots.length < 3 && theirs.some(list => turn < list.length); turn++) {
      for (const list of theirs) {
        if (turn < list.length && shots.length < 3) {
          const p = list[+turn]
          shots.push({ id: p.id, url: mediaUrl(p.media.id), slot: shots.length, by: tagged(winners.find(w => w.id === p.sender_id)!) })
        }
      }
    }
    const one = winners.length === 1
    star.push({
      headline: one ? (winners[0].id === me ? "That was you" : winners[0].name) : winners.length === 2 ? "It's a tie!" : "A shared win",
      line: !one ? (winners.length === 2 ? best + (best === 1 ? " photo each" : " photos each") : winners.length + " people took " + best + " each")
        : (winners[0].id === me ? "You took " : "took ") + (all.length === 1 ? "the only photo" : best + " of " + all.length + " photos"),
      faces: winners.slice(0, 3).map(w => ({ id: w.id, name: tagged(w), photo: w.photo })), shots
    })
  }

  // One line about how it went, from whichever number says the most.
  const days = to - from + 1
  const aDay = (n: number) => Math.round(n / days)
  const quip = all.length === 0 ? (r.messages === 0 ? "Quiet, but you were there" : "All talk, no photos. We'll allow it")
    : r.messages === 0 ? "Not a word. The photos said it all"
    : all.length >= days * 24 ? "A photo every hour, at least"
    : r.members <= 4 && r.messages >= r.members * 10 ? "Small group, big chat"
    : aDay(r.messages) >= 3 ? "About " + aDay(r.messages) + " messages a day"
    : all.length > r.messages ? "More photos than words"
    : "Short and sweet"

  const talk = said.filter(m => !m.notice && !m.deleted)
  const likes = talk.reduce((n, m) => n + (m.reactions?.length ?? 0), 0)
  const who = new Map<string, Member>(there.map(p => [p.id, p as Member]))
  // The lines people reacted to most, then the latest, in the order they were said.
  const comments: Comment[] = talk.filter(m => m.text)
    .sort((x, y) => (y.reactions?.length ?? 0) - (x.reactions?.length ?? 0) || y.sequence - x.sequence)
    .slice(0, 3).sort((x, y) => x.sequence - y.sequence)
    .map((m, slot) => ({
      id: m.id, name: who.get(m.sender_id)?.short ?? m.sender_name, face: who.get(m.sender_id)?.photo ?? photo(null, m.sender_id),
      text: m.text, likes: m.reactions?.length ?? 0, slot
    }))
  const names = there.map(p => p.short)
  const line = r.members <= 1 ? "You were there"
    : r.members <= 3 ? names.slice(0, -1).join(", ") + " and " + names[+(names.length - 1)] + " were there"
    : names.slice(0, 2).join(", ") + " and " + (r.members - 2) + " others were there"

  const cards = ["cover"]
  if (all.length > 0) cards.push("days")
  if (people.length > 0) cards.push("crew")
  if (star.length > 0) cards.push("star")
  cards.push("post")
  if (people.some(p => !p.saved)) cards.push("keep")
  cards.push("poster")

  return {
    // Days on the calendar, so the count agrees with the dates beside it.
    chat, ok: true, saved, days, members: r.members, messages: r.messages, photos: r.photos, people,
    range: from === to ? date(from) : date(from) + " – " + date(to), look: lookOf(chat),
    cards, prints, mode: calendar ? "calendar" : "tickets", tickets, cells,
    crew, star, quip, likes, line, comments
  }
}

export async function circleRecap(chat: string, me: string, mine: string, offset: number) {
  try {
    const reply = await request(`/conversations/${chat}/recap`)
    const album = await request(`/conversations/${chat}/photos`)
    if (reply.status !== 200 || album.status !== 200) return noStory(chat)
    // What was said, up to the last five hundred messages.
    const said: Saved[] = []
    let before = ""
    for (let page = 0; page < 5; page++) {
      const got = await request(`/conversations/${chat}/messages?limit=100${before}`)
      if (got.status !== 200) return noStory(chat)
      said.splice(0, 0, ...got.data.messages)
      if (got.data.next_cursor == null) break
      before = `&before=${got.data.next_cursor}`
    }
    return tell(chat, reply.data, album.data.photos, said, me, mine, offset, false)
  } catch {
    return noStory(chat)
  }
}

// A folder of the profile: one ended community.
export async function memoryShelf(offset: number) {
  try {
    const reply = await request("/memories")
    if (reply.status !== 200) return { ok: false, items: [] as Memory[] }
    return {
      ok: true,
      items: reply.data.memories.slice(0, 200).map((m: any): Memory => {
        const from = dayOf(m.from, offset)
        const to = Math.max(from, dayOf(m.to, offset))
        return {
          id: m.id, title: m.title, range: from === to ? date(from) : date(from) + " – " + date(to),
          colour: m.colour, photos: m.photos,
          // Two pictures show over the lip of the folder.
          covers: m.cover.slice(0, 2).map((id: string, slot: number) => ({ id, url: mediaUrl(id), slot })),
          deletes: m.open ? date(dayOf(m.to + KEPT_DAYS * DAY, offset)) : ""
        }
      })
    }
  } catch {
    return { ok: false, items: [] as Memory[] }
  }
}

export async function memoryRecap(id: string, me: string, mine: string, offset: number) {
  try {
    const reply = await request(`/memories/${id}`)
    if (reply.status !== 200) return noStory(id)
    const m = reply.data
    return tell(id, { ...m, photos: m.shots.length }, m.shots, [], me, mine, offset, true)
  } catch {
    return noStory(id)
  }
}

// An empty name goes back to the community's own.
export async function renameMemory(id: string, name: string) {
  return done(`/memories/${id}`, "PATCH", { name })
}

export async function colourMemory(id: string, colour: number) {
  return done(`/memories/${id}`, "PATCH", { colour })
}

export async function removeMemory(id: string) {
  return done(`/memories/${id}`, "DELETE")
}

export async function closeCircle(chat: string) {
  return done(`/conversations/${chat}/close`, "POST", {})
}

// Saves the chosen members as contacts. `chosen` is their IDs, comma-separated.
export async function keepPeople(chat: string, chosen: string, saved: boolean) {
  const ids = chosen.split(",").filter(Boolean)
  try {
    const reply = await request(saved ? `/memories/${chat}` : `/conversations/${chat}/recap`)
    if (reply.status !== 200) return { ok: false, count: 0, error: unreachable }
    let count = 0
    for (const p of reply.data.people) {
      if (!ids.includes(p.id) || p.saved) continue
      const saved = await done("/contacts", "POST", { email: p.email, name: p.name })
      if (!saved.ok) return { ok: false, count, error: saved.error }
      count += 1
    }
    return { ok: true, count, error: "" }
  } catch {
    return { ok: false, count: 0, error: unreachable }
  }
}
