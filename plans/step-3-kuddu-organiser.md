# Step 3: Kuddu organiser, tested with your local Codex

**Yes, this works for local testing.** It needs no app or server changes, only a new script in `bridge/`.

## How you use it
- Add **Kuddu** to a community from **Add people → Contacts**. Remove her to turn it off.
- Anyone there writes **@Kuddu …**, and she replies in the community.
- **Plans:** "@Kuddu plan Saturday" uses what people have said in the chat.
- **Catch up:** "@Kuddu what did I miss?" covers messages since your last one.
- **Reminders:** "@Kuddu remind us at 5 to leave" posts at that time.

## What I'd build
- `organiser.py`, using Kuddu's account and `gpt-6-luna` at medium effort.
- It sends Codex only your request and that community's recent messages.
- Reminders are saved on the PC, so they survive a restart.
- Her private chat with you stays as it is, and both can run together.

## Safety, because other people can talk to her
- Today's Kuddu can read any file on your PC, so she must not be the one in groups.
- The organiser gets no commands, files, web, apps or plug-ins.
- **First check:** ask her to read a file. If she can, I stop there.
- She answers only in communities where you are the admin, with an hourly limit.

## Limits of testing this way
- The PC, server and script must all be running, and phones must be on your Wi-Fi.
- Messages go to OpenAI and use your ChatGPT plan, so tell members first.
- A public release still needs a paid AI API.

## Order
1. Lock Codex down and prove it cannot read files.
2. Replies and catch up, tried with the test accounts.
3. Plans and reminders, then your real community.
