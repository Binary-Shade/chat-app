"""Your messages to "Kuddu" reach Codex on this PC, and it asks before acting.

Runs `codex app-server` and relays your direct chat with that account: Codex's messages
come back to the chat, and so does each approval it needs. The chat itself (sign-in,
polling, typing, reactions) is the one the Claude channel uses.
"""
import json, os, queue, secrets, subprocess, sys, threading, urllib.error
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import claude_bridge as bridge
import channel

ASHA_CONFIG = bridge.CONFIG
CONFIG = Path(os.environ.get("CHATER_CODEX_CONFIG") or ASHA_CONFIG.with_name("codex.json"))
LETTERS = "abcdefghijkmnopqrstuvwxyz"
MODEL, EFFORT = "gpt-6-luna", "medium"
USUAL_HOME = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")

INSTRUCTIONS = bridge.PERSONA + (
    " The user is writing from the Chater app on their phone and sees only your messages, not the "
    "terminal. Before a long task, say what you are about to do, and say when it is done. Use the react "
    "tool when a message really calls for it (funny, sweet, big news), not on every one. Approval "
    "requests reach the phone by themselves."
)


def permission_text(what, detail, reason, request):
    if len(detail) > channel.PREVIEW:
        detail = (detail[:channel.PREVIEW] + f"\n… {len(detail) - channel.PREVIEW} more characters. "
                  "Check them on the PC before allowing.")
    parts = [f"Can I? 👉👈 I want to {what}", reason or "", detail, f"Reply yes {request} or no {request}"]
    return "\n\n".join(p for p in parts if p)


def own_home():
    """A Codex home for the phone alone, sharing only your sign-in.

    Your usual one holds rules that run commands without asking, and plug-ins: neither may
    be reachable from a chat."""
    home = CONFIG.parent / "codex-home"
    home.mkdir(parents=True, exist_ok=True, mode=0o700)
    sign_in = home / "auth.json"
    if not sign_in.exists():
        if not (USUAL_HOME / "auth.json").exists():
            sys.exit("sign in first: codex login")
        sign_in.unlink(missing_ok=True)
        sign_in.symlink_to(USUAL_HOME / "auth.json")
    return home


class Codex:
    """The app server: one JSON-RPC message per line."""

    def __init__(self):
        # `apps` are your ChatGPT connectors, whose calls no sandbox holds back.
        self.process = subprocess.Popen(["codex", "app-server", "--disable", "apps", "--disable", "plugins"],
                                        env={**os.environ, "CODEX_HOME": str(own_home())},
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
        self.write_lock = threading.Lock()
        self.replies, self.ids = {}, 0

    def send(self, message):
        with self.write_lock:
            self.process.stdin.write(json.dumps(message) + "\n")
            self.process.stdin.flush()

    def request(self, method, params):
        self.ids += 1
        ident, answer = self.ids, queue.Queue()
        self.replies[ident] = answer
        self.send({"id": ident, "method": method, "params": params})
        reply = answer.get(timeout=60)
        if "error" in reply:
            raise RuntimeError(f"{method}: {reply['error'].get('message')}")
        return reply["result"]


class CodexChat(channel.Chat):
    def __init__(self, codex, folder):
        super().__init__()
        self.codex, self.folder = codex, folder
        self.thread = self.turn = self.latest = None
        self.running = False
        self.waiting = []  # messages that arrived while Codex was working
        self.approvals = {}  # phone id -> (server request id, method, params)
        self.changes = {}  # file change item id -> its changes

    def start_thread(self):
        emoji = self.emoji()
        self.thread = self.codex.request("thread/start", {
            "cwd": self.folder,
            "model": MODEL,
            "config": {"model_reasoning_effort": EFFORT},
            "developerInstructions": INSTRUCTIONS,
            # Set here so that no project setting can loosen them: the sandbox blocks writes and the
            # network, and going beyond it has to be approved on the phone.
            "approvalPolicy": "on-request",
            "approvalsReviewer": "user",
            "sandbox": "read-only",
            "dynamicTools": [{
                "type": "function", "name": "react",
                "description": f"React to the user's last message with one of: {' '.join(emoji)}",
                "inputSchema": {"type": "object", "properties": {"emoji": {"type": "string", "enum": emoji}},
                                "required": ["emoji"]},
            }],
        })["thread"]["id"]

    def start_turn(self, text):
        self.running = True
        self.busy(True)
        # Not awaited: this may be called while the reader of replies is the caller.
        self.codex.ids += 1
        self.codex.send({"id": self.codex.ids, "method": "turn/start", "params": {
            "threadId": self.thread, "effort": EFFORT, "input": [{"type": "text", "text": text}]}})

    def receive(self, message):
        text = message["text"].strip()
        verdict = channel.VERDICT.match(text)
        with self.lock:
            if verdict:
                self.decide(verdict[2].lower(), verdict[1].lower().startswith("y"))
            elif text == "/stop":
                self.waiting.clear()
                if self.running and self.turn:
                    self.codex.ids += 1
                    self.codex.send({"id": self.codex.ids, "method": "turn/interrupt",
                                     "params": {"threadId": self.thread, "turnId": self.turn}})
                self.say("Okay okay, stopping ✋")
            elif not text:
                self.say("I can only read text here for now, my eyes are still loading 🙈")
            else:
                self.latest = message["id"]
                quoted = message.get("reply_to")
                if quoted and quoted.get("text"):
                    text = f"(replying to: {quoted['text']})\n{text}"
                if self.running:
                    self.waiting.append(text)
                else:
                    self.start_turn(text)

    def decide(self, phone, allow):
        if phone not in self.approvals:
            self.say("Hmm, that one isn't waiting for an answer anymore 🤷")
            return
        ident, method, params = self.approvals.pop(phone)
        if method == "item/permissions/requestApproval":
            result = {"permissions": params["permissions"] if allow else {}, "scope": "turn"}
        else:
            result = {"decision": "accept" if allow else "decline"}
        self.codex.send({"id": ident, "result": result})
        self.busy(True)

    def ask(self, ident, method, params):
        phone = "".join(secrets.choice(LETTERS) for _ in range(5))
        reason = params.get("reason")
        if method == "item/commandExecution/requestApproval":
            network = params.get("networkApprovalContext")
            what, detail = "run a command", params.get("command") or ""
            if network:
                what, detail = "use the network", f"{network['protocol']} {network['host']}\n\n{detail}"
            if params.get("additionalPermissions"):
                detail += "\n\nWith extra access: " + json.dumps(params["additionalPermissions"])
        elif method == "item/fileChange/requestApproval":
            what = "change files"
            detail = "\n\n".join(f"{c.get('path')}\n{c.get('diff', '')}"
                                 for c in self.changes.get(params["itemId"], []))
            if params.get("grantRoot"):
                detail = f"Write access under {params['grantRoot']}\n\n{detail}"
        else:
            what, detail = "get more access", json.dumps(params.get("permissions"))
        self.approvals[phone] = (ident, method, params)
        self.busy(False)
        self.say(permission_text(what, detail, reason, phone))

    def handle(self, message):
        """One message from the app server."""
        method, ident, params = message.get("method"), message.get("id"), message.get("params") or {}
        if method is None:
            if ident in self.codex.replies:
                self.codex.replies.pop(ident).put(message)
            elif "error" in message:
                self.finished(f"Oof, that didn't work: {message['error'].get('message')}")
            return
        item = params.get("item") or {}
        with self.lock:
            if method == "turn/started":
                self.turn = params["turn"]["id"]
            elif method == "item/started" and item.get("type") == "fileChange":
                self.changes[item["id"]] = item["changes"]
            elif method == "item/completed" and item.get("type") == "agentMessage" and item.get("text", "").strip():
                self.busy(False)
                self.say(item["text"].strip())
                self.busy(True)
            elif method == "turn/completed":
                turn = params["turn"]
                error = (turn.get("error") or {}).get("message") if turn.get("status") == "failed" else None
                self.finished(f"Oof, that didn't work: {error}" if error else None)
            elif ident is not None and method in ("item/commandExecution/requestApproval",
                                                  "item/fileChange/requestApproval",
                                                  "item/permissions/requestApproval"):
                self.ask(ident, method, params)
            elif ident is not None and method == "item/tool/call" and params.get("tool") == "react":
                try:
                    self.react(self.latest or "", str(params["arguments"].get("emoji")))
                    done, note = True, "reacted"
                except (ValueError, AttributeError, urllib.error.URLError, OSError) as error:
                    done, note = False, f"not reacted: {error}"
                    print("chater codex:", note, file=sys.stderr, flush=True)
                self.codex.send({"id": ident, "result": {
                    "success": done, "contentItems": [{"type": "inputText", "text": note}]}})
            elif ident is not None:
                # Anything else that asks is refused: there is no way to put it to you on the phone.
                self.codex.send({"id": ident, "error": {"code": -32601, "message": "not available in this chat"}})

    def finished(self, problem):
        with self.lock:
            self.running, self.turn = False, None
            self.approvals.clear()
            self.busy(False)
            if problem:
                self.say(problem)
            if self.waiting:
                text, self.waiting = "\n".join(self.waiting), []
                self.start_turn(text)


def setup():
    """Makes Kuddu's account and her chat with whoever owns the chat with Asha."""
    if not ASHA_CONFIG.exists():
        sys.exit("run `bridge/claude_bridge.py setup --owner EMAIL` first")
    asha = json.loads(ASHA_CONFIG.read_text())
    chats = bridge.call("/conversations", token=bridge.login(asha))["conversations"]
    email = next(c["peer_email"] for c in chats if c["id"] == asha["chat"])
    bridge.CONFIG = CONFIG
    account = {"email": f"codex.{secrets.token_hex(3)}@chater.local", "password": secrets.token_urlsafe(32)}
    bridge.call("/auth/signup", {"name": "Kuddu", **account})
    chat = bridge.call("/conversations/direct", {"email": email}, bridge.login(account))
    bridge.save({**account, "owner": chat["peer_id"], "chat": chat["id"], "answered": chat["last_sequence"]})


def main():
    folder = str(Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve())
    os.chdir(folder)
    if not CONFIG.exists():
        setup()
    bridge.CONFIG = CONFIG
    if not bridge.only_one():
        sys.exit("Kuddu is already answering in another window")
    codex = Codex()
    chat = CodexChat(codex, folder)
    channel.GREETINGS = (
        "Reporting for duty 🫡 What are we building?",
        "Heyy, I'm awake. Feed me bugs 🐛",
        "Online and dangerously caffeinated ☕ (don't worry, I still ask first)",
    )

    def start():
        codex.request("initialize", {"clientInfo": {"name": "chater", "version": "1"},
                                     "capabilities": {"experimentalApi": True}})
        codex.send({"method": "initialized"})
        chat.start_thread()
        print(f"Kuddu is answering your phone, working in {folder}. Ctrl+C stops it.", flush=True)
        chat.poll()

    def guarded():
        try:
            start()
        except BaseException as error:
            print("chater codex:", error, file=sys.stderr, flush=True)
            codex.process.terminate()

    threading.Thread(target=guarded, daemon=True).start()
    try:
        for line in codex.process.stdout:
            try:
                chat.handle(json.loads(line))
            except (ValueError, KeyError, urllib.error.URLError, OSError) as error:
                print("chater codex:", error, file=sys.stderr, flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        codex.process.terminate()


if __name__ == "__main__":
    main()
