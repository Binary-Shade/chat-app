# Claude in Kuddu Chat, as "Asha"

Two ways to reach Claude on this PC from the **Asha** chat. Only one can run at a time. The server must be running.

## Channel: Claude does work for you

```sh
~/Documents/chater/bridge/kuddu-claude ~/Documents/some-project
```

This opens a normal Claude Code session in that folder. Your messages to Asha reach it, and its replies come back. Confirm the development-channel warning when it asks; Channels are a research preview. The session must stay open.

- She is a friendly, funny assistant who reacts to messages. Her personality is `PERSONA` in `claude_bridge.py`; restart the channel after editing it.
- Claude asks before changing anything. The request shows in the chat with **Allow** and **Deny**, and in the terminal; the first answer counts. Read the whole command before allowing it.
- Only your account's direct chat with Asha is read. Messages sent while the channel was off are skipped.
- Kuddu Chat uses plain `http`. **Someone on the same Wi-Fi could take your sign-in token, send Claude instructions and allow them.** Run this only on a network you trust.
- The first start registers `channel.py` with `claude mcp add --scope user`. It does nothing in other sessions. `claude mcp remove kuddu` undoes it.

## Kuddu: the same, with Codex

```sh
~/Documents/chater/bridge/kuddu-codex ~/Documents/some-project
```

Your messages to **Kuddu** reach Codex, working in that folder. She has Asha's personality and can run alongside her. Send `/stop` to interrupt her. Leave the window open; Ctrl+C stops her.

- Codex runs in a read-only sandbox. Writing a file, using the network or anything else beyond reading is asked in the chat first, with **Allow** and **Deny**. Only the phone can answer.
- **Reading is not asked about**, anywhere your user can read, and what she reads can end up in the chat.
- She has her own Codex home (`~/.config/kuddu-bridge/codex-home/`), linked to your sign-in. Your saved allow rules, plug-ins, connectors and MCP servers are not available to her.
- It uses your ChatGPT plan. Keep it to yourself: it is your sign-in.
- She runs `gpt-6-luna` at medium effort: `MODEL` and `EFFORT` in `codex_channel.py`.
- The warning about plain `http` above applies here too.

## Read-only bridge: questions about Kuddu Chat

A script answers with the Claude CLI and cannot change anything.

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
- It reads a copy of this project in `~/.cache/kuddu-bridge/`, without `.env` files, the database, keys, logs or build output.
- Answers use your Claude plan.
- Kuddu Chat uses plain `http` on the development network. Someone on the same Wi-Fi could take your sign-in token and ask questions as you. Stop the bridge on a network you do not trust.

To set it up again, delete `~/.config/kuddu-bridge/config.json` and run `python3 bridge/claude_bridge.py setup --owner you@example.com`.
