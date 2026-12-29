# Chater server

Run these commands from `chater/server`. The API reads `.env` in this directory. Exported variables take precedence. Set `DATABASE_URL` for PostgreSQL. `CHATER_BIND` defaults to `127.0.0.1:8787` and also accepts the Chater development address on the wired network.

## Start development

This PC has a private PostgreSQL 16 cluster in `.pgdata`. Start it after a reboot with the first command below. Skip that command if the cluster is already running.

```sh
/usr/lib/postgresql/16/bin/pg_ctl -D .pgdata -l .pgdata/server.log start
cargo run --locked -- migrate
CHATER_BIND=192.168.1.2:8787 cargo run --locked
```

Run the migration command after adding migrations and before deploying each new binary. The compiled binary accepts `chater-server migrate`. Serving requests never changes the schema.

`GET /health` returns 200 while the process serves HTTP. `GET /ready` runs a database query with a two-second deadline and returns 503 on failure. Readiness recovers automatically. Each request logs its method, route template, status and elapsed milliseconds as JSON.

Stop the API with Ctrl+C. Stop the private database with `/usr/lib/postgresql/16/bin/pg_ctl -D .pgdata stop`.

## Set up a fresh database

For a new local PostgreSQL 16 installation, run this once in a fresh server directory. The cluster accepts only the local OS account over its private Unix socket by default through peer authentication.

```sh
/usr/lib/postgresql/16/bin/initdb -D .pgdata --auth-local=peer --auth-host=reject --encoding=UTF8 --locale=C
echo "listen_addresses = ''
unix_socket_directories = '$PWD/.pgdata'" >> .pgdata/postgresql.conf
/usr/lib/postgresql/16/bin/pg_ctl -D .pgdata -l .pgdata/server.log start
createdb -h "$PWD/.pgdata" chater
echo "DATABASE_URL=postgres:///chater?host=$PWD/.pgdata" > .env
```

On machines with Docker, use `docker compose up -d --wait` and copy `.env.example` to `.env` for the Compose connection. Both setups require the migration command above.

## Android development

Use test credentials only. The development build sends HTTP and WebSocket traffic in clear text over the LAN. Run `./dev.sh --once` from the Chater directory with the phone connected over ADB. Omit `--once` to watch for edits. The development build rewrites the declared WSS origin to WS on the same host and port. Use TLS for deployment.

## Account API

Send JSON to `POST /v1/auth/signup` with `name`, `email` and `password`. Login at `POST /v1/auth/login` takes email and password. Each returns `{user, token}`. The opaque bearer token expires in 30 days. Login and signup share a limit of ten attempts per email and forty per peer address per minute.

Use the bearer header for `GET /v1/me`, `POST /v1/auth/logout` and `POST /v1/ws-ticket`. Logout revokes this session. The ticket response contains `ticket` and `expires_at` in Unix milliseconds.

Open `/v1/ws` and send `{"ticket":"..."}` within ten seconds. A ticket expires in 30 seconds or when its session ends. Request a new one on each connection. Successful authentication sends a `presence` event for the current user. Debug builds accept `{"kind":"probe"}` on that connection to repeat the event. Active sockets check session validity every five seconds.

## Direct messages

The D2 routes require migration 0003 and the same bearer header as the profile endpoint.

| Request | Body or query | Result |
|---|---|---|
| POST /v1/conversations/direct | `{"email":"peer@example.com"}` | Create or reopen the same chat for this pair. |
| GET /v1/conversations | | `conversations` ordered by latest activity, including unread counts and each last message. |
| POST /v1/conversations/{id}/messages | `{"client_id":"device-7-42","text":"Hello"}` or `{"client_id":"device-7-43","text":"","media_id":"<uuid>"}` | Saved message with a server ID, sequence, status and Unix milliseconds in `sent_at`. Message objects include `media: {id,width,height}` or null. |
| GET /v1/conversations/{id}/messages | Optional `before` or `after` sequence and `limit` from 1 to 100 | `messages` in increasing sequence order and `next_cursor`. |
| POST /v1/conversations/{id}/delivered | `{"sequence":42}` | Current `delivered` and `last_read` positions. |
| POST /v1/conversations/{id}/read | `{"sequence":42}` | Advances both positions. Older acknowledgements leave both positions intact. |

Generate a unique client ID for each outgoing message across all the sender's conversations. Reuse it on retries with identical text, media and conversation. A changed payload returns 409. Text is limited to 4,000 characters and the client ID to 128. A photo must belong to the sender; `text` may be empty when `media_id` is set.

### Photos

- `POST /v1/media` requires authentication and a raw JPEG, PNG or WebP body, up to 15,000,000 bytes. It applies EXIF orientation, removes metadata, scales the longest side to at most 1600 pixels and stores a JPEG. It returns `{id,width,height}`. Oversized input returns 413 `too_large`; unsupported or invalid image data returns 415 `unsupported_image`.
- `GET /v1/media/{id}` returns the JPEG without authentication. The UUID is the access key; use it only for photos that should be visible to anyone who has the link.
- `PATCH /v1/me` accepts `avatar_key: "m-<media uuid>"` for an image uploaded by that account. Existing bundled avatar keys remain valid.

A send may name `reply_to`, the ID of a message in the same chat; another ID returns 400 `invalid_reply`. Every message has `reply_to`: `{id,sender_id,sender_name,text,photo}` or null, with `text` cut to 200 characters.

The sender may change a text message with `PATCH /v1/conversations/{id}/messages/{message_id}` `{text}`, or delete any of their messages with `DELETE` on the same path; both return 204. Messages carry `edited` and `deleted`. A deleted message keeps its place with empty `text`, no media and no reactions, and its photo is removed unless something else shows it.

`POST /v1/conversations/{id}/clear` hides the history so far from the caller alone. `DELETE /v1/conversations/{id}` also takes the chat off their list until a new message arrives or they open it again. Summaries carry `cleared`, the last hidden sequence.

`PUT /v1/me/push` `{token}` keeps this phone's Firebase token for the current session, and `DELETE` forgets it; both return 204. A new message alerts the other members who have notifications on. Set `FIREBASE_KEY` in `.env` to a service account key file outside this folder; without it nothing is sent. An approval request's alert does not include its text.

A name saved in my contacts replaces that person's own name in my chat list, history, rosters, stories and alerts.

History starts with the latest 30 messages. For older pages, pass the returned cursor as `before`. On reconnect, subscribe first, refresh the inbox and request `after` the last contiguous sequence saved for each chat. Keep passing the next cursor as `after` until it is null. Both bounds are exclusive. Merge by message ID and use sequence for order.

Run one API process for live delivery. Each connected member receives `message.created` with the saved message, `message.status` with the acknowledging user's positions, and `conversation.updated` to refresh summaries. Only presence events describe online state. A slow consumer that falls behind the event buffer reconnects and recovers through history.

## D3 and D4 API

These routes require migration 0004. Authenticate each request with the current bearer token. Times are Unix milliseconds.

### Profile, contacts and communities

- `PATCH /v1/me` accepts any combination of `name`, `avatar_key` and `notifications_enabled`, returning the same user shape as `GET /v1/me`. Names have a 40-character limit. Bundled image keys are `luffy`, `saitama`, `uzumaki`, `oggy` and `baiju`.
- Direct summaries include `peer_email`. Inbox summaries also include `online` for the direct peer. Group summaries have null peer fields.
- `POST /v1/contacts` takes `{email,name}` and saves or updates a private contact label. It returns `{id,name,email,avatar_key}`. An unknown email returns 404. `GET /v1/contacts` returns `{contacts:[...]}`. `DELETE /v1/contacts/{id}` removes only the caller's entry and returns 204.
- `POST /v1/conversations/group` takes `{name,member_ids}` and returns a conversation summary. Supply 1–128 distinct saved contact UUIDs. The creator joins automatically. The current policy adds selected contacts immediately.
- `GET /v1/conversations/{id}/members` returns `{members:[{id,name,avatar_key,email}]}` to members. Email is null for other people outside the caller's contacts. Use the existing message and position endpoints for groups. All recipients must acknowledge a message for its overall status to advance.

### Presence and typing

Keep the existing event envelope. A first socket opening and a last socket closing notify shared conversation members via `presence`. The client can also refresh the inbox for a snapshot. For typing, send `{"kind":"typing","conversation_id":"<uuid>","typing":true}` on an authenticated socket. Send false on stop and refresh before five seconds while typing. Other members receive the same fields plus `user_id`, `online` and `ttl_ms:5000`. Clear stale indicators locally. A nonmember cannot send to the conversation.

### Stories

`PUT /v1/me/story` replaces the current story with either `{"kind":"picture","picture_key":"oggy"}` or `{"kind":"text","text":"Hello","tone":2}`, or a photo, `{"kind":"photo","media_id":"…","caption":"At the beach"}`, with media this account uploaded and an optional caption of up to 200 characters. Use the bundled keys above or 1–1,000 characters and a tone from 1 to 3. The response contains `owner_id,name,avatar_key,kind,picture_key,text,tone,created_at,expires_at,media`; a photo story has `media` as `{id,width,height}` and its caption in `text`. Unused story fields are null. Stories expire after 24 hours. Publishing or deleting sends mutual contacts a `story.changed` event. An expired or deleted story leaves its photo stored. `GET /v1/me/story` returns the current story or 404. `DELETE /v1/me/story` returns 204. `GET /v1/stories` returns `{stories:[...]}` for mutual contacts, newest first.

### Connect

1. Call `POST /v1/connect/open` on entry and every 15 seconds. It returns `{nearby,requests,lease_seconds:30}`. Nearby entries contain `id,name,avatar_key`. Pending requests contain `request_id,user_id,name,avatar_key,incoming,expires_at`. Call `DELETE /v1/connect/open` on exit. A disconnect of the last socket, logout or lease expiry also removes visibility.
2. `POST /v1/connect/bump` returns 202. Two distinct accounts with open screens tapping within one second receive `connect.matched` after a quiet second. A third participant cancels matching. Matching uses the TCP peer address. Debug builds group the development LAN 192.168.1.0/24 because traffic reaches the PC before NAT. Run directly on the LAN for this review. A shared reverse proxy address would combine unrelated users.
3. `POST /v1/connect/requests` takes `{user_id}` for a nearby person and returns `{request_id,expires_at}`. The recipient has 60 seconds to call `POST /v1/connect/requests/{id}/accept`. This atomically saves both contacts and opens or reuses the direct conversation, returning `{conversation_id,request_id}`. Either party can cancel or decline with `DELETE /v1/connect/requests/{id}` for 204.
4. Watch `connect.nearby` with `visible`, `connect.matched`, `connect.requested`, `connect.accepted` and `connect.cancelled`. The envelope's `user_id` identifies the actor. Name and avatar accompany discovery and matching. Request events carry `request_id`. Acceptance includes the conversation ID. Refresh open state after reconnect.
