"""A Claude Code channel: your messages to "Asha" reach an open Claude session on this PC.

Claude Code starts this as an MCP server (stdio, one JSON-RPC message per line). It
relays your direct chat with Asha into the session, sends Claude's replies back, and
asks you in the chat before Claude does anything that needs permission.

It does nothing unless its session was started with `server:kuddu` as a channel,
which `bridge/kuddu-claude` does.
"""
import json, os, random, re, sys, threading, time
import urllib.error
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import claude_bridge as bridge

VERDICT = re.compile(r"^\s*(y|yes|n|no)\s+([a-km-z]{5})\s*$", re.IGNORECASE)
PREVIEW = 3000  # characters of a tool call shown on the phone

INSTRUCTIONS = bridge.PERSONA + (
    ' Messages they type in the Kuddu Chat app on their phone arrive as <channel source="kuddu" ...>. They '
    "cannot see this terminal, so talk to them only through the tools. Answer with reply, and use react "
    "with the message_id when a message really calls for it (funny, sweet, big news), not on every one; "
    "a reaction alone is fine for a bare 'ok' or 'haha'. Before a long task, say what you are about to "
    "do, and reply again when it is done. Permission prompts reach the phone by themselves."
)
REPLY_TOOL = {
    "name": "reply",
    "description": "Send a message to the user's phone.",
    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
}
GREETINGS = (
    "I'm baaack 😎 Did you miss me? (Say yes.)",
    "Heyy, I'm online. What are we breaking today? 😄",
    "Okay I'm here. Coffee for you, electricity for me ⚡",
)


def react_tool(emoji):
    return {
        "name": "react",
        "description": "React to one of the user's messages with an emoji.",
        "inputSchema": {
            "type": "object",
            "properties": {"message_id": {"type": "string"}, "emoji": {"type": "string", "enum": emoji}},
            "required": ["message_id", "emoji"],
        },
    }


out_lock = threading.Lock()


def emit(message):
    with out_lock:
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        sys.stdout.flush()


def log(*words):
    print("kuddu channel:", *words, file=sys.stderr, flush=True)


def wanted_as_channel():
    """Whether the session that started this server asked for it as a channel."""
    pid = os.getppid()
    for _ in range(3):
        try:
            if b"server:kuddu" in Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0"):
                return True
            pid = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            return False
    return False


class Chat:
    """The one chat this channel serves."""

    def __init__(self):
        self.config = json.loads(bridge.CONFIG.read_text())
        self.token = None
        self.pending = set()  # permission request ids not yet answered from the phone
        self.lock = threading.RLock()
        self.typing = None
        self.counter = 0

    def call(self, path, body=None):
        with self.lock:
            for attempt in (1, 2):
                self.token = self.token or bridge.login(self.config)
                try:
                    return bridge.call(path, body, self.token)
                except urllib.error.HTTPError as error:
                    if error.code != 401 or attempt == 2:
                        raise
                    self.token = None

    def say(self, text):
        with self.lock:
            self.call(f"/conversations/{self.config['chat']}/read", {"sequence": self.config["answered"]})
            self.counter += 1
            bridge.send(self.config, self.token, f"channel-{self.counter}", text)

    def react(self, message, emoji):
        if not re.fullmatch(r"[0-9a-f-]{36}", message):
            raise ValueError("that is not a message_id")
        offered = self.emoji()
        # Matched without the variation selector, which models often leave out.
        chosen = next((e for e in offered if e.rstrip("\ufe0f") == emoji.rstrip("\ufe0f")), None)
        if chosen is None:
            raise ValueError(f"use one of {' '.join(offered)}")
        with self.lock:
            self.token = self.token or bridge.login(self.config)
            path = f"/conversations/{self.config['chat']}/messages/{message}/reaction"
            bridge.call(path, {"emoji": chosen}, self.token, "PUT")

    def emoji(self):
        """The reactions the app offers, from the server's catalog."""
        try:
            return [r["emoji"] for r in self.call("/reactions")["reactions"] if r.get("offered", True)]
        except (urllib.error.URLError, OSError, KeyError):
            return ["❤️", "😂", "🔥", "👀", "👍"]

    def busy(self, on):
        """Shows or ends "typing…" on the phone."""
        with self.lock:
            if self.typing:
                self.typing.__exit__()
                self.typing = None
            if on and self.token:
                self.typing = bridge.Typing(self.config, self.token)
                self.typing.__enter__()

    def ask_permission(self, params):
        request, tool = params["request_id"], params["tool_name"]
        preview = params.get("input_preview") or ""
        try:
            fields = json.loads(preview)
            preview = "\n".join(f"{k}: {v}" if k != "command" else str(v) for k, v in fields.items())
        except (ValueError, AttributeError):
            pass
        if len(preview) > PREVIEW:
            preview = (preview[:PREVIEW] + f"\n… {len(preview) - PREVIEW} more characters. "
                       "Check them on the PC before allowing.")
        with self.lock:
            self.pending.add(request)
            self.busy(False)
            parts = [f"Can I? 👉👈 I want to use {tool}", params.get("description") or "", preview,
                     f"Reply yes {request} or no {request}"]
            self.say("\n\n".join(p for p in parts if p))

    def receive(self, message):
        text = message["text"].strip()
        verdict = VERDICT.match(text)
        if verdict:
            request = verdict[2].lower()
            if request in self.pending:
                self.pending.discard(request)
                allow = verdict[1].lower().startswith("y")
                emit({"method": "notifications/claude/channel/permission",
                      "params": {"request_id": request, "behavior": "allow" if allow else "deny"}})
                self.busy(True)
            else:
                self.say("Hmm, that one isn't waiting for an answer anymore 🤷")
            return
        if not text:
            self.say("I can only read text here for now, my eyes are still loading 🙈")
            return
        quoted = message.get("reply_to")
        if quoted and quoted.get("text"):
            text = f"(replying to: {quoted['text']})\n{text}"
        emit({"method": "notifications/claude/channel",
              "params": {"content": text, "meta": {"message_id": message["id"]}}})
        self.busy(True)

    def poll(self):
        greeted = False
        while True:
            try:
                if not greeted:
                    # An instruction sent while nobody was listening must not run now.
                    newest = self.call(f"/conversations/{self.config['chat']}/messages?limit=1")["messages"]
                    if newest:
                        self.config["answered"] = max(self.config["answered"], newest[-1]["sequence"])
                        bridge.save(self.config)
                    self.say(f"{random.choice(GREETINGS)}\n\n(Working in {Path.cwd().name}. "
                             "Anything you sent while I was away, send again.)")
                    greeted = True
                page = self.call(f"/conversations/{self.config['chat']}/messages"
                                 f"?after={self.config['answered']}&limit=20")
                for message in page["messages"]:
                    # Recorded first: a message is never delivered twice.
                    self.config["answered"] = message["sequence"]
                    bridge.save(self.config)
                    if message["sender_id"] == self.config["owner"] and not message.get("deleted"):
                        self.call(f"/conversations/{self.config['chat']}/read", {"sequence": message["sequence"]})
                        self.receive(message)
                time.sleep(1.5)
            except (urllib.error.URLError, OSError) as error:
                log("server unreachable:", error)
                time.sleep(5)


def serve():
    chat = None
    if wanted_as_channel():
        if not bridge.CONFIG.exists():
            log("run `bridge/claude_bridge.py setup --owner EMAIL` first")
        elif not bridge.only_one():
            log("another Kuddu Chat bridge or channel is already answering")
        else:
            chat = Chat()

    def guarded(work, *args):
        try:
            work(*args)
        except (urllib.error.URLError, OSError, KeyError) as error:
            log(error)

    for line in sys.stdin:
        try:
            request = json.loads(line)
        except ValueError:
            continue
        method, ident, params = request.get("method"), request.get("id"), request.get("params") or {}
        if method == "initialize":
            capabilities = {}
            if chat:
                capabilities = {"tools": {}, "experimental": {"claude/channel": {}, "claude/channel/permission": {}}}
            result = {"protocolVersion": "2025-06-18", "capabilities": capabilities,
                      "serverInfo": {"name": "kuddu", "version": "1"}}
            if chat:
                result["instructions"] = INSTRUCTIONS
            emit({"id": ident, "result": result})
        elif method == "notifications/initialized":
            if chat:
                threading.Thread(target=chat.poll, daemon=True).start()
        elif method == "notifications/claude/channel/permission_request":
            if chat:
                guarded(chat.ask_permission, params)
        elif method == "ping":
            emit({"id": ident, "result": {}})
        elif method == "tools/list":
            emit({"id": ident, "result": {"tools": [REPLY_TOOL, react_tool(chat.emoji())] if chat else []}})
        elif method == "tools/call" and chat and params.get("name") == "reply":
            text = str((params.get("arguments") or {}).get("text") or "").strip()
            try:
                if not text:
                    raise ValueError("the reply is empty")
                chat.busy(False)
                chat.say(text)
                content, failed = "sent", False
            except (ValueError, urllib.error.URLError, OSError) as error:
                content, failed = f"not sent: {error}", True
            emit({"id": ident, "result": {"content": [{"type": "text", "text": content}], "isError": failed}})
        elif method == "tools/call" and chat and params.get("name") == "react":
            arguments = params.get("arguments") or {}
            try:
                chat.react(str(arguments.get("message_id")), str(arguments.get("emoji")))
                chat.busy(False)
                content, failed = "reacted", False
            except (ValueError, urllib.error.URLError, OSError) as error:
                content, failed = f"not reacted: {error}", True
            emit({"id": ident, "result": {"content": [{"type": "text", "text": content}], "isError": failed}})
        elif ident is not None and method:
            emit({"id": ident, "error": {"code": -32601, "message": "method not found"}})


if __name__ == "__main__":
    serve()
