# Claude in Chater, as "Asha"

A script on this PC answers your messages to the "Asha" account with the Claude CLI, read-only.

With the server running:

```sh
cd ~/Documents/chater
python3 bridge/claude_bridge.py run
```

Message **Asha** on the phone (not "Asha (test)", a test account). `/new` starts a fresh conversation. Ctrl+C stops the bridge. Messages sent while it is stopped are answered when it starts again.

## Limits

- Only your account's messages in your direct chat with Asha are answered. Communities and other people are ignored.
- The CLI runs in restricted mode with `Read`, `Glob` and `Grep` only: no commands, edits, web access, settings, plugins or connected services.
- It reads a copy of this project in `~/.cache/chater-bridge/`, without `.env` files, the database, keys, logs or build output.
- Answers use your Claude plan.
- Chater uses plain `http` on the development network. Someone on the same Wi-Fi could take your sign-in token and ask questions as you. Stop the bridge on a network you do not trust.

To set it up again, delete `~/.config/chater-bridge/config.json` and run `python3 bridge/claude_bridge.py setup --owner you@example.com`.
