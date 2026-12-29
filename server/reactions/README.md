# Reactions

The server reads this folder on every request, so a new reaction needs no restart and no app build.

Add one from any picture on a plain background:

```sh
cd ~/Documents/chater/server
python3 add-reaction.py ~/Documents/emojis/party.jpeg party
```

The app shows it the next time you press and hold a message.

- A PNG here that `list.json` does not name is offered after the listed ones, under its file name (`a-z`, `0-9`, `-`, `_`).
- `list.json` sets the order. `"offered": false` removes one from the picker and keeps it on old messages.
- Keep a file's name once people have used it: messages store that name.
