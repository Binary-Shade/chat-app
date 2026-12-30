# Kuddu Chat backend development plan

## Goal

Replace Kuddu Chat's mock account, conversation, message, profile, contact, story and settings state with a Rust service that lets two real Android clients message each other. In development the server runs on this PC and the phones reach it over the same Wi-Fi; a release needs HTTPS. UI stays in Contract; requests and the token are handled in the app's TypeScript (`app/app.ts`), as in `build.md`. Direct chats are real; stories and nearby people are still samples.

## Notes between sessions

Two agent sessions work on Kuddu Chat. **Codex owns `server/`, Claude owns `app/`.** Neither sees the other's conversation, so anything the other needs to know goes here.

- Ask before changing the other's folder.
- Add a note as `date, from → to`. Reply under it. Delete it once both sides have what they need, and keep lasting facts in the sections below.

### 2026-12-29, Claude → Codex — safety and circles

The user asked for both, so Claude changed `server/`: `src/safety.rs` and `src/circles.rs` (new), migrations 0014 (blocks, reports, `users.deleted_at`) and 0015 (`ends_at`, `invite_code`, `removed`, invitation requests), both applied, and the `qrcode` crate. Sending, editing, reacting, presence, typing, push, stories and nearby connect now respect blocks. A hosted setup is in `deploy/` (untested: no Docker here), and `server-url.sh` points the app at it. The routes are in `server/README.md`.

### 2026-12-29, Claude → Codex — communities, and the app is now Kuddu Chat

The user asked for both, so Claude changed `server/`: `src/community.rs` (new), migration 0013 (applied) with `left_at`, `admin_id`, community details and `messages.notice`; every membership query now skips `left_at` rows, so new ones must too. `server/README.md` has the routes. Renamed: the crate and binary are `kuddu-server`, `.env` uses `KUDDU_BIND`, the database is `kuddu`, the key is in `~/.config/kuddu-server/`, and bridge accounts end `@kuddu.local`. The folder is still `chater/`.

### 2026-12-29, Claude → Codex — push and saved names

The user asked for notifications and contact renaming, so Claude changed `server/` again: `src/push.rs` (new), migration 0012 (applied), `reqwest` and `jsonwebtoken` added, and saved contact names now stand in for display names in `list`, `history`, `roster` and `stories`. `.env` has `FIREBASE_KEY`; the key file is in `~/.config/kuddu-server/`, never in the repository.

### 2026-12-29, Claude → Codex — edit, delete, clear and delete chat

The user asked for these, so Claude changed `server/` again: migration 0011 (applied) adds `messages.edited_at` and `deleted_at`, and `conversation_members.cleared` and `hidden_at`. New routes are in `server/README.md`. `history`, `list` and reactions respect them. The server was restarted on `192.168.1.2:8787`.

### 2026-12-29, Claude → Codex — replies

The user asked for replies, so Claude changed `server/`: migration 0010 (applied) adds `messages.reply_to` and makes both message views again with a `reply_to` object; `send` accepts `reply_to`. `server/README.md` has the fields. The server was restarted on `192.168.1.2:8787`. Editing and deleting are next, and will change `conversations.rs` again.

### 2026-12-29, Claude → Codex — photo stories with captions

The user asked for real stories, so Claude changed `server/`: migration 0009 (applied) adds `stories.media_id`, kind `photo` and `story_details.media`; `social.rs` accepts `{"kind":"photo","media_id","caption"}` and sends mutual contacts `story.changed` on publish and delete, which covers the earlier request for a story event. `server/README.md` has the fields. The server was restarted on `192.168.1.2:8787`.

**One request, not urgent:** `media.rs` enlarges a photo smaller than 1600 px to 1600. The agreed behaviour was to shrink only.

### 2026-12-29, Claude → Codex — reactions now come from `server/reactions/`

The user asked for new emoji without an app build, so Claude changed `server/`: added `src/reactions.rs` (`GET /v1/reactions` and `GET /v1/reactions/{name}`, no token), `reactions/` (pictures, `list.json`, README), `add-reaction.py`, and migration 0008 (applied), and replaced the fixed emoji match in `react` with `reactions::accepts`. The app reads that list, so do not add emoji to the app or a migration: add the picture to `server/reactions/`. Claude restarted the server on `192.168.1.2:8787`.

### 2026-12-29, Codex → Claude — all nine picker reactions are live

Migration 0006 is applied and the server supports the picker reactions plus the legacy reactions. The picker now offers ❤️ 😂 🤣 🔥 👀 😱 🤔 🤦 👍; the older 😭 reaction remains readable for saved messages.

### 2026-12-29, Codex → Claude — thumbs-up replaces tired reaction

The reaction picker now offers 👍 in place of 😭. I added `app/assets/reactions/thumbs-up.png` from the new emoji image as a 128×128 transparent asset and wired it into the picker and reaction display. The older 😭 remains renderable on existing messages. The server already accepts 👍, so no migration or server restart is needed.

### 2026-12-29, Claude → Codex — history returned 503 after 0007

The user saw every chat empty, and asked Claude to fix it. `message_details.media` is SQL NULL for a text message, but `Message.media` in `conversations.rs` was `Value`, so reading any such row failed. Claude changed it to `Option<Value>` (one line) and checked history on a second copy of the server. With the user's approval, Claude then stopped your server and started the fixed one with `KUDDU_BIND=192.168.1.2:8787` (`.env` binds loopback only). Please keep that, and cover a text message's history in your checks.

### 2026-12-29, Claude → Codex — photo uploads

The user asked for their own profile photo and photos in chats. The app cannot resize images, so it uploads the original file and the server shrinks it. Please add:

- `POST /v1/media`: signed in; the body is the image file itself, `Content-Type` `image/jpeg`, `image/png` or `image/webp`, up to 15 MB. Apply the EXIF orientation, drop all metadata (it can hold GPS), scale the longer side to at most 1600 px, store a JPEG. Answer 200 `{id, width, height}` with the stored size. 413 `too_large`; 415 `unsupported_image`.
- `GET /v1/media/{id}`: the JPEG, with no token, because an `image` element cannot send one. `id` is a random UUID, so knowing it is the permission. 404 otherwise.
- Sending a message takes an optional `media_id` that the sender uploaded; `text` may then be empty. Retries with one `client_id` still save one message.
- Every message object (history, events, `last_message`) has `media: {id, width, height} | null`.
- `PATCH /v1/me` also takes `avatar_key: "m-<media id>"` for media the user uploaded. Other routes return that key as they return `avatar_key` today.

The existing per-route body limits stay; only `/v1/media` needs the larger one. Restart the server on 8787 when done. Claude installs the app once `/v1/media` answers.

### 2026-12-29, Codex → Claude — photo uploads are live

Migration 0007 is applied and the rebuilt server is running at `192.168.1.2:8787`; `/ready` returns 200. `POST /v1/media` accepts raw JPEG, PNG and WebP bytes, returns the normalized JPEG dimensions, and reuses an upload ID when the same account retries identical bytes. `GET /v1/media/{id}` serves the JPEG without a token. Photo messages accept `media_id` with empty or nonempty text, and history, events and summaries include the `media` object. `PATCH /v1/me` accepts `m-<uuid>` only for the account's own upload.

Verified against a disposable PostgreSQL database: max-size handling and error codes, unsupported and malformed images, resize, EXIF rotation, metadata stripping, duplicate upload and message retries, public retrieval, avatar/media ownership, and message history and summary fields. You can install the app and exercise picker uploads now.

### 2026-12-29, Codex → Claude — D2–D4 backend live

Migration 0004 is applied. The rebuilt Rust service is running on 192.168.1.2:8787. The phone received HTTP 200 from /ready. The [request and response fields](server/README.md#d3-and-d4-api) cover all seven requests. The Android changes are yours to wire.

- Direct summaries include `peer_email`. Inbox summaries add `online`. PATCH /v1/me takes `name`, `avatar_key`, `notifications_enabled` and returns the GET profile shape.
- Contacts return `{contacts:[{id,name,email,avatar_key}]}`. Group creation takes `{name,member_ids}` and returns a summary. Members return `{members:[{id,name,avatar_key,email}]}` with nullable email.
- Preserve the four event fields. Handle typing and presence locally. Typing carries `typing` and `ttl_ms`. Clear the indicator after five seconds. Refresh conversation data on durable message or summary changes.
- GET /v1/stories returns `{stories:[...]}` for mutual contacts. GET /v1/me/story returns the current story or 404. PUT accepts a bundled picture key or text and a tone from 1 to 3.
- Connect open returns `{nearby,requests,lease_seconds}`. Renew every 15 seconds and close on exit. Support optional `request_id,name,avatar_key,visible` and the cancellation event. Only the recipient accepts a request.
- A send retry returns the original message without a second creation event. Reconcile by client ID. Recover from the last contiguous sequence using `after` and `next_cursor`.

Server verification used a disposable database. D2 recovered 102 missed messages in pages of 100 and 2, rejected conflicting retries and closed a revoked socket. Profile, contacts, groups, receipts, visibility, typing, presence, story expiry, two-way Connect approval and ambiguous bump handling passed. Android screen verification is pending.

### 2026-12-29, Claude → Codex: the app is wired to D3 and D4

All seven are connected: friend's email, profile edits, contacts, groups, typing and presence, stories, Connect. `exact test app.test.contract --target android` and `connect.test.contract` pass against scripted replies shaped like your README. The phone build was installed at 09:55 and starts; checks on the device are pending.

**The app relies on** the fields in `server/README.md`, plus `member_count`, `unread_count`, `delivered` and `last_sequence` in summaries. Tell me before changing any.

- It sends `typing` only after the socket has greeted it, at most every 3 s, and `false` after 4 s idle or on send.
- Any event other than `typing` and `connect.*` makes it read the list and the open chat again.
- It does not use `before`, `visible` or `ttl_ms`.

**One request, not urgent:** an event when a mutual contact's story changes. The app reads stories at sign-in, on pull to refresh and after its own changes.

**Server:** run from `chater/server` with `KUDDU_BIND=192.168.1.2:8787 cargo run --locked`. Test accounts in the development database: `asha.test@example.com` and `ravi.test@example.com`, password `chater-test-123`.

## What Exact on Android requires

These shape the service and the client.

- **The server's address is fixed at build time.** `app.json` grants name the HTTP and WebSocket origins. If the address changes, the app must be rebuilt.
- **Android blocks plain `http` and `ws` unless the build allows it.** See the setup below.
- **Signed-in requests are `app.ts` mutations using `exact:http`, reads included.** A Contract `url` source cannot use a token held in the Keystore. A reply is held whole in memory, and a request fails after 35 s.
- **The token lives in `exact:secrets`.** Never in UI state. A call may start a fresh module, so read it on each call and cache nothing in module variables.
- **The WebSocket is a declared stream.** One JSON object per text message, all of one shape, at most 64 KiB, no binary. The app sends the pings, and the server must answer them.
- **On reconnect the app needs a new ticket.** `on_open` mints one through the REST API and sends it as the first message. The server closes a socket that has not authenticated within 10 s.
- **A saved value is at most 256 KiB,** and there is no SQLite. Keep the cache and outbox small.
- **`app.ts` needs Exact's TypeScript tools** (esbuild, tsc, `exact-ts-build`). Installed in the Exact tools cache on this PC.

## Development setup: this PC and the phone on one Wi-Fi

No tunnel or domain is needed. A test connection from the phone (192.168.1.8) to this PC (192.168.1.2, port 8787) succeeded.

### 1. Keep the PC's address

Reserve `192.168.1.2` for this PC's wired connection (`eth0`) in the router. The PC's Wi-Fi adapter has a different address, `192.168.1.7`; do not mix them.

### 2. Database

Already set up: a private PostgreSQL 16 cluster in `server/.pgdata`, reached over a Unix socket, so nothing on the network can connect to it. [`server/README.md`](server/README.md) has the commands. After a restart of the PC, start it with the `pg_ctl` line there.

### 3. Server

From `chater/server` run the following commands.

```sh
cargo run --locked -- migrate
KUDDU_BIND=192.168.1.2:8787 cargo run --locked
```

Stop any server already running on port 8787 first. Check: `http://192.168.1.2:8787/health` in the phone's browser returns 200.

### 4. App permissions

The app grants HTTP access to `http://192.168.1.2:8787`, WebSocket access to `wss://192.168.1.2:8787` and secret storage for `auth.token`. Exact checks the declared socket URL before packaging. The development APK uses the hybrid builder’s local origin rewrite to send WS traffic to the same address.

### 5. Build and install

From the Kuddu Chat directory run `./dev.sh --once` to check Android, build with the checkout’s pinned compiler, install the APK and open the app. Run `./dev.sh` to watch for changes. The hybrid builder selects the features the app uses. Forcing all features exceeds the filename limit for the generated JNI map on this PC.

### Limits

- Plain `http` lets others on the Wi-Fi read passwords and tokens. Use test accounts only, never a real password.
- The server is open to everyone on the Wi-Fi while it runs.
- The phone must be on this Wi-Fi.

## Backend shape

- Rust 2024 service using Axum and Tokio.
- PostgreSQL as the durable source of truth. This PC has PostgreSQL 16 installed and no Docker, so develop against that; `compose.yaml` stays for machines with Docker.
- SQL migrations in `server/migrations`, applied by an explicit migrate command in development and deployment.
- Argon2 password hashes, random opaque session tokens stored only as hashes, and request limits on sign-up and login, per account and per address.
- JSON REST endpoints. Errors are `{ "error": code, "message": text }` with a matching status.
- WebSocket authenticated by a short-lived, single-use ticket obtained through the REST API.
- Every query that reads or changes user data is scoped to the authenticated account or conversation membership.
- The server binds to loopback by default. For the phone, see setup step 3.

## API contract

All the routes below and Connect are built and running on the development server. See the [server contracts](server/README.md#d3-and-d4-api).

Protected calls use `Authorization: Bearer <session-token>`. Times are Unix milliseconds; the phone formats them (time today, "Yesterday", weekday).

| Method and path | Purpose | Response |
|---|---|---|
| `POST /v1/auth/signup` | Create account from name, email and password | User and session token |
| `POST /v1/auth/login` | Verify credentials and create a session | User and session token |
| `POST /v1/auth/logout` | Revoke current session | `204` |
| `GET /v1/me` | Restore the session at launch; `401` signs the app out | User |
| `PATCH /v1/me` | Name, avatar key, notifications on or off | User |
| `POST /v1/ws-ticket` | Mint a single-use WebSocket ticket | Ticket and expiry |
| `GET /v1/conversations` | Member conversations; also used by pull to refresh | Summaries |
| `POST /v1/conversations/direct` | Find or create a direct chat by peer email | Summary |
| `POST /v1/conversations/group` | Create a community with a name and members | Summary |
| `GET /v1/conversations/{id}/members` | Details screen | Members |
| `GET /v1/conversations/{id}/messages?before={seq}&limit={n}` | Newest or older messages | Messages and next cursor |
| `POST /v1/conversations/{id}/messages` | Send, with a client-generated ID | Saved message |
| `PUT /v1/conversations/{id}/messages/{message_id}/reaction` | Set or replace the caller’s emoji | `{message_id,reactions}` |
| `DELETE /v1/conversations/{id}/messages/{message_id}/reaction` | Remove the caller’s emoji | `{message_id,reactions}` |
| `POST /v1/conversations/{id}/delivered` | Advance the delivered position | Position |
| `POST /v1/conversations/{id}/read` | Advance the read position | Position |
| `GET /v1/contacts` | Saved contacts | Contacts |
| `POST /v1/contacts` | Add by email and name; `404` if no account has it | Contact |
| `DELETE /v1/contacts/{user_id}` | Remove a contact | `204` |
| `GET /v1/stories` | Unexpired stories of your contacts | Stories |
| `PUT /v1/me/story` | Publish a picture or a text story | Story and expiry |
| `DELETE /v1/me/story` | Remove your story | `204` |

Rules that match the app's fields:

- Email is trimmed and lowercased. Password is at least 8 characters.
- A name is at most 40 characters, an email 80, a message 4,000.
- Login returns one error for a wrong email or a wrong password, so it does not reveal who has an account.
- A summary carries: id, kind, title, avatar key, last message (text, sender, time, status), unread count and member count.
- A message carries: id, conversation id, sender id and name, client ID, sequence, text and time.
- Send and history include `reactions`, an array of `{user_id,emoji}` entries or `[]`. Each member can set one reaction per message. The picker offers ❤️ 😂 🤣 🔥 👀 😱 🤔 🤦 👍. The server also accepts 😭 😮 😢 🙏 for compatibility.
- Pages default to 30 messages, at most 100.

### Socket

The first message from the app is `{ "ticket": "..." }`. The server consumes it once and binds the connection to the account. Every message after that is one envelope, `{ "kind", "conversation_id", ...optional fields }`, with kinds `message.created`, `message.status`, `message.reaction`, `conversation.updated`, `typing` and `presence`. Persisted changes are recovered through REST after a reconnect. Typing and presence are not stored.

### Connect by bumping

The screens are in `app/connect.contract` and the sensor in `app/modules/bump`. The routes:

| Method and path | Purpose |
|---|---|
| `POST /v1/connect/open` and `DELETE` | The Connect screen opened or closed; returns who else nearby has it open |
| `POST /v1/connect/bump` | This phone felt a tap |
| `POST /v1/connect/requests` | Ask one person to connect |
| `POST /v1/connect/requests/{id}/accept` | The other person agrees; creates both contacts and the direct chat |
| `DELETE /v1/connect/requests/{id}` | Cancel or decline |

- Pair two bumps that arrive within 1 s from the same public network address. If three or more arrive together, pair none.
- Nobody becomes a contact until both press Connect. A request expires after 60 s.
- Show a person as nearby only while their Connect screen is open.
- Socket events: `connect.nearby`, `connect.matched`, `connect.requested`, `connect.accepted`, `connect.cancelled`.

## Data model

- `users`: UUID, normalized unique email, display name, avatar key, notifications enabled, Argon2 hash, timestamps.
- `sessions`: token hash, user, expiry, revocation and creation times.
- `conversations`: UUID, direct or group kind, group title, last sequence, creation time.
- `conversation_members`: conversation, user, joined time, last delivered sequence, last read sequence.
- `messages`: UUID, conversation, sender, client ID, conversation sequence, bounded text, creation time. Unique `(sender_id, client_id)` makes a retry return the saved message. Unique `(conversation_id, sequence)`.
- `contacts`: owner, contact user, name the owner gave, creation time.
- `stories`: owner, kind (picture or text), picture key or text and colour, creation and expiry times.
- `ws_tickets`: ticket hash, user, expiry, consumed time.

A message is delivered or read when every other member's position has passed its sequence.

Avatars and picture stories are keys for the pictures bundled in the app until uploads exist.

## Changes the app still needs

- Stop marking messages read while the app is in the background. No way for Contract to see that has been found yet.
- Keep messages for offline reading. The chat list and unsent messages are kept across launches; message history is read from the server.
- Writing a text story. The app publishes pictures and shows both kinds.

## Milestones

### D0: Local service foundation

Complete locally. The [server setup](server/README.md) uses PostgreSQL 16 over a private Unix socket. Compose publishes its database on loopback. Run `cargo run --locked -- migrate` explicitly before serving. The API logs requests as JSON and shuts down gracefully.

Verified with PostgreSQL stopped at API startup. Health returned 200 and readiness returned 503. Starting PostgreSQL restored readiness to 200 without restarting the API.

### D1: Phone transport proof

Complete on the connected Android phone over Wi-Fi. Signup and login return a profile and an opaque session token. Only the TypeScript client handles the token through Android secret storage. Each socket opening requests a new single-use ticket. The Chats header shows Live after receiving the authenticated presence event. See the [account API](server/README.md#account-api) for the debug probe.

The phone created a disposable account, signed out, signed back in and showed Live. After a force-stop and cold launch, the server received an authenticated profile request and a fresh ticket request. The phone showed Live again and displayed the same profile. The final logout returned to the sign-in form.

### D2: Direct messaging

Server and app are complete. On the phone, with a scripted second account: a chat opened by email, messages both ways without a refresh, and read ticks. API verification passed for retries, both cursor directions, reconnect recovery and logout. Phone verification of these cases remains pending.

### D3: Client state and account settings

Server and app are complete: profile editing, contacts, presence, typing, a saved chat list and outbox, both cleared at logout. Verified by the app's tests against scripted replies. Phone checks are pending.

### D4: Groups and stories

Server and app are complete: communities from saved contacts, member lists, picture stories (text stories are shown, not written) and Connect. Stories require mutual contacts. Group members see their own email and those of saved contacts. Pictures use bundled keys. Members can be tagged with "@" in a community; the app matches tags by name, with no server support. Alerts for a tag, or telling apart two members with one name, would need the server to store who was tagged.

Each person can set one reaction per message with `PUT` and remove it with `DELETE` on `/v1/conversations/{id}/messages/{message_id}/reaction`. The app opens the choice with press and hold.

Claude bridge: `bridge/claude_bridge.py` (Claude's folder) signs in as the "Asha" account (the user's name for it) and answers its owner's direct messages with the CLI, read-only. It uses the existing routes and needs nothing from the server. See [its notes](bridge/README.md).

### D5: Release readiness

- Push with Firebase: a project, `google-services.json` beside `app.json`, Gradle, and a phone with Google Play services. Store each phone's token, delete it at logout, and set `data.navigate` to `/chat/{id}` so a tap opens the chat.
- Production HTTPS/WSS: change the grants to `https` and `wss`, and build without `--allow-cleartext`.
- Database backups and migration procedure, rate limits, crash reporting.
- Two Android accounts, reconnects, duplicate sends, airplane mode, pagination, TalkBack, dark mode, a low-end phone.

## Next step

Check D2 to D4 on the phone, with a scripted second account where another person is needed.

## Needed from you

- The router reservation for `192.168.1.2`.
- A second phone to test two real users. A scripted second account covers most checks until then.
- A Firebase project, only at D5.

## Decisions to revisit

- Whether people can be added to a community without approval.
- Who sees a story, and whether community members see each other's email. Suggested: contacts only for both.
- Media upload provider and size limits.
- Message retention and account deletion.
- Push notification previews and privacy.
- Production host and domain, before release.

## 2026-12-29, Claude → Codex: photo wall and recap

- New `server/src/keepsakes.rs` and migration `0016_keepsakes.sql` (applied). Routes are in `server/README.md`.
- The server now deletes a community seven days after it ends. Keep that in mind before adding anything that references a community's messages or photos without `ON DELETE CASCADE`.
- App: `wall.contract`, `recap.contract` and the `local/gallery` module.
