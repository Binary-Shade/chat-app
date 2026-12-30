# Kuddu Chat: build.md

An Android chat app built with Exact: UI in Contract, client logic in `app.ts`, backend in Rust.
App name **Kuddu Chat**, id `com.binaryshade.kuddu`, Exact pinned at commit `feaa74b9`.

## Changes from the requirements

These follow from what Exact's docs say the Android host supports today.

- **Client networking is Contract and TypeScript, not a Rust data crate.** A Rust data source cannot send requests or receive mutations. Rust is used for the backend.
- **No SQLite.** Exact does not offer it to apps. Its record store cannot filter by conversation, so v1 keeps only a small cache and an outbox.
- **Sign-in is our own.** Built-in OAuth on Android discards the access token.
- **Email and password first.** OTP needs an SMS or email provider and can follow.
- **No swipe actions menu.** Android supports swipe to delete and pull to refresh.
- **Commands are `exact check android`, `exact build android`, `adb install`.** There is no `exact dev android`, and `apps/messages` does not exist here.

## Design and UI libraries

The `ui-ux-pro-max` skill (installed) guides the design. It gives advice, not components: third-party UI kits cannot be installed, because Contract is its own UI language.

- **Style:** Minimalism & Swiss, with small motion, from the skill's chat app profile.
- **Colours, replacing Pulse Chat's purple:** primary `#2563EB`, online green `#059669`, text `#0F172A`, secondary text `#475569`, muted `#F1F5FD`, border `#E4ECFC`, destructive `#DC2626`.
- **Bubbles:** yours in primary with white text, theirs in muted with dark text.
- **Dark mode:** the skill's palette is light only, so dark values are derived from it and contrast-checked.
- **Font:** Plus Jakarta Sans, bundled as one variable file (SIL Open Font License), with the system font as fallback.
- **Rules:** 48 dp touch targets, 4.5:1 text contrast, labels on icon buttons, SVG icons and no emoji as icons.
- **Ignored:** its landing page, hover and screen-width advice, which is for websites.
- Tokens go in `app.forma`, and the skill's design record in `chater/design-system/`.
- Exact supplies `EmptyState`, `Badge`, symbols and Android's own text fields, dialogs and pickers.
- Shared pieces written once: avatar, conversation row, message bubble, composer, primary button.

## Layout

- `~/Documents/chater/app/`: `app.contract`, `app.ts`, `app.json`, `app.forma`, `app.test.contract`, `assets/`
- `~/Documents/chater/server/`: the Rust backend

## Screens

- **Login and sign-up:** email, password, validation, error message.
- **Chats:** avatar, name, last message, time, unread badge, pull to refresh, empty state, new chat by email.
- **Chat:** starts from Exact's chat starter. Opens at the newest message, loads older on scroll up, composer above the keyboard, status per bubble, tap to retry, typing indicator.
- **Settings:** display name, avatar, email, notifications, clear cache, version, log out.

Chats and Settings are tabs. A chat is pushed over Chats at `/chat/:id`.

## Data

- `User`: id, display_name, avatar_url?, email
- `Conversation`: id, title, last_message_preview, last_message_at, unread_count, peer
- `Message`: id, client_id, conversation_id, sender_id, body, sent_at, status (sending, sent, delivered, read, failed)

## Client

- **Token:** `app.ts` keeps it in the Android Keystore through `exact:secrets`. It never enters UI state.
- **Requests:** mutations in `app.ts` using `exact:http`, for reads and writes.
- **Live events:** a declared WebSocket with `reconnect`. The first message carries a single-use ticket fetched over HTTPS.
- **Sending:** the bubble appears at once. The client id makes a retry safe.
- **Offline:** a capped, persisted conversation list and outbox, cleared on log out. After reconnecting, fetch messages newer than the last one seen.

## Backend

- `axum` and Postgres, with tables for users, sessions, conversations, members and messages.
- Argon2 password hashes, opaque session tokens, login rate limit.
- REST for auth, profile, history and send. WebSocket for new messages, status, typing and conversation updates.
- A stable HTTPS address from the start: Android accepts only `wss://`.

## Milestones

1. **M0, setup:** move Kotlin out of `/tmp`, install Exact's TypeScript tools, pass `exact setup --check`, run an empty Kuddu Chat on the phone.
2. **M1, prove the risky part:** on the phone, log in, store the token, make an authenticated request and receive one WebSocket message. If this fails, revise the plan before building screens.
3. **M2, design:** tokens and all screens with mock data.
4. **M3, auth:** sign-up, login, session survives a restart, log out.
5. **M4, messaging:** conversations, history and live messages between two accounts.
6. **M5, polish:** retry and offline outbox, typing, read receipts, settings, every error and empty state.
7. **M6, push:** Firebase project, `google-services.json`, Gradle, `@exact/notifications`, tap opens the chat.
8. **M7, release:** signed build, low-end phone test, crash reporting.

## Testing

- `exact test --target android` for each screen, with scripted server replies.
- Server tests with `cargo test`.
- On the phone: airplane mode mid-chat, a restart, a few thousand messages, TalkBack, dark mode, cold start time.
- Play Store package: `exact build android --profile play --release`, following Exact's store guide.

## Needed from you

- Where the backend runs (a small server, or a tunnel from this PC while developing).
- A second phone, or an emulator that runs 64-bit Arm images, for two-account tests.
- A Firebase project, only at M6.

## Working on the app

- `./dev.sh` rebuilds, reinstalls and reopens the app on the phone on each save, in about a minute. Android has no hot reload in Exact.
- `cd app && exact dev web` reloads a browser preview as you save. It is for layout; the APK is the truth.
