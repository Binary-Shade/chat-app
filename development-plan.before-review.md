# Kuddu Chat backend development plan

## Goal

Replace Kuddu Chat's mock account, conversation, message, profile, and settings state with a Rust service that supports two real Android clients messaging through a stable HTTPS endpoint. Keep Exact UI declarations in Contract and request orchestration in the app's TypeScript, as described in `build.md`.

## Backend shape

- Rust 2024 service using Axum and Tokio.
- PostgreSQL as the durable source of truth.
- SQL migrations kept in `server/migrations` and applied explicitly during development and deployment.
- Argon2 password hashes, random opaque session tokens stored only as hashes, and per-account request limits on sign-up and login.
- JSON REST endpoints for account, profile, conversation, and message operations.
- WebSocket endpoint authenticated by a short-lived, single-use ticket obtained over HTTPS.
- Every database query that reads or changes user data is scoped to the authenticated account or conversation membership.
- Local development can bind to loopback. Android device testing uses a stable HTTPS/WSS tunnel or deployed endpoint.

## Initial API contract

All protected REST calls use `Authorization: Bearer <session-token>`.

| Method and path | Purpose | Initial response |
|---|---|---|
| `POST /v1/auth/signup` | Create account from display name, email, and password | User profile and session token |
| `POST /v1/auth/login` | Verify credentials and create session | User profile and session token |
| `POST /v1/auth/logout` | Revoke current session | `204 No Content` |
| `GET /v1/me` | Restore signed-in profile | User profile |
| `PATCH /v1/me` | Update display name and avatar reference | Updated profile |
| `POST /v1/ws-ticket` | Mint a short-lived, single-use WebSocket ticket | Ticket and expiry |
| `GET /v1/conversations` | List member conversations and unread counts | Conversation summaries |
| `POST /v1/conversations/direct` | Find or create a direct conversation by peer email | Conversation summary |
| `POST /v1/conversations/group` | Create a group and add selected members | Conversation summary |
| `GET /v1/conversations/{id}/messages?before={cursor}&limit={n}` | Load newest or older messages | Messages and next cursor |
| `POST /v1/conversations/{id}/messages` | Send a message with a client-generated idempotency ID | Canonical saved message |
| `POST /v1/conversations/{id}/read` | Advance the member's read position | Read position |
| `GET /v1/contacts` | List saved contacts | Contact list |
| `PUT /v1/contacts/{user_id}` | Save or update a contact | Contact |
| `DELETE /v1/contacts/{user_id}` | Remove a contact | `204 No Content` |
| `PUT /v1/me/story` | Publish or replace a story reference | Story and expiry |
| `DELETE /v1/me/story` | Remove the current story | `204 No Content` |

The WebSocket first frame presents the ticket. The server consumes it once, binds the connection to its account, and then sends ordered conversation events. Initial event kinds are `message.created`, `message.status`, `conversation.updated`, `typing`, and `presence`. Persisted events can be recovered through REST history after reconnect. Typing and presence are ephemeral.

## Data model

- `users`: UUID, normalized unique email, display name, optional avatar reference, Argon2 hash, created and updated timestamps.
- `sessions`: token hash, user UUID, expiry, revocation timestamp, creation timestamp.
- `conversations`: UUID, direct or group kind, title where applicable, creation timestamp, last sequence.
- `conversation_members`: conversation UUID, user UUID, joined timestamp, last read sequence, notification settings.
- `messages`: UUID, conversation UUID, sender UUID, per-sender client ID, monotonic conversation sequence, bounded text body, creation timestamp. Unique `(sender_id, client_id)` makes retry idempotent.
- `contacts`: owner UUID, contact user UUID, optional local label, created timestamp.
- `stories`: owner UUID, media reference, created timestamp, expiry timestamp.
- `ws_tickets`: hashed ticket, user UUID, expiry, consumed timestamp.

Message delivery and read status are derived from member read positions and delivery acknowledgements. A retry with the same client ID returns the already committed message.

## Milestones

### D0: Local service foundation

- Add documented environment configuration and local PostgreSQL setup.
- Add health and readiness endpoints, structured request logging, graceful shutdown, and migration runner command.
- Confirm the service starts and health/readiness responses work locally.

### D1: Phone transport proof

- Add schema and migrations for users, sessions, and WebSocket tickets.
- Implement sign-up, login, logout, authenticated `GET /v1/me`, and single-use WebSocket ticket redemption.
- Implement the first authenticated WebSocket event and a development-only way to trigger it.
- Connect the smallest Android login/profile flow and receive the event on device through HTTPS/WSS.

### D2: Direct messaging

- Add conversations, membership, messages, and read positions.
- Implement direct chat creation, conversation list, bounded newest/older history pages, and idempotent send.
- Broadcast message and conversation events to connected members.
- Connect two accounts and verify a send retry plus reconnect recovery.

### D3: Client state and account settings

- Replace mock account, chat, message, profile, and settings data with API-backed TypeScript actions.
- Add bounded local cache and persisted outbox. Clear account-scoped data at logout.
- Add receipts, typing indicators, contact management, and profile editing.

### D4: Groups and stories

- Add group membership operations and story publish/remove operations.
- Decide and implement media upload/storage before replacing bundled image references.
- Add authorization and lifecycle checks for membership changes and expired stories.

### D5: Release readiness

- Add push delivery with Firebase and route notification taps to the relevant conversation.
- Configure production HTTPS/WSS, database backup and migration procedure, rate limits, and crash reporting.
- Exercise two Android accounts, reconnects, duplicate sends, airplane mode, pagination, TalkBack, dark mode, and a low-end device.

## First implementation slice

Start with D0 in `server`: define environment variables, provide a local PostgreSQL compose file and schema migration command, and make health/readiness distinguish process availability from database availability. Do not connect the mock UI to incomplete account endpoints. D1 is the first app-integrated slice.

## Decisions to revisit

- Group membership policy and whether users can add people without approval.
- Media upload provider and maximum story/image sizes.
- Message retention and account deletion behavior.
- Push notification privacy and preview settings.
- Production host and domain before device transport work.
