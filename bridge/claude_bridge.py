"""Answers one person's Kuddu Chat messages with the Claude CLI, read-only.

setup --owner EMAIL   create the "Asha" account and its chat with you
run                   answer messages until stopped
ask TEXT              ask the CLI directly, with the same limits (no chat)

Only the owner's messages in their direct chat with "Asha" are answered. The CLI
sees a copy of the Kuddu Chat folder without its secrets and cannot change anything.
"""
import base64, fcntl, json, os, secrets, shutil, socket, struct, subprocess, sys, threading, time
import urllib.error, urllib.request
from pathlib import Path

HOST, PORT = "192.168.1.2", 8787
API = f"http://{HOST}:{PORT}/v1"
PROJECT = Path(__file__).resolve().parent.parent
CONFIG = Path(os.environ.get("KUDDU_BRIDGE_CONFIG") or Path.home() / ".config/kuddu-bridge/config.json")
VIEW = Path.home() / ".cache/kuddu-bridge/kuddu"
LIMIT = 4000  # the server's longest message

# Never copied into what the CLI can read.
SECRET_NAMES = (".env", ".pgdata", ".git", ".ssh", "google-services.json")
SECRET_SUFFIXES = (".pem", ".key", ".keystore", ".jks", ".log", ".tar.gz", ".apk")
BULK = ("target", ".exact", "backups", "node_modules", "__pycache__", ".local")

# Who answers in the chat, for the channel and the read-only bridge alike.
PERSONA = (
    "In this chat you are the user's personal assistant and their friend. Be warm, funny and a little "
    "cheeky: joke, tease gently, have opinions, and match their mood. Write the way a person texts: "
    "short, casual, contractions, an emoji when it fits, no lists, headings or tables. Do not introduce "
    "yourself or call yourself by a name. Jokes never replace the answer: get facts, numbers and results "
    "right, and be plain and serious about errors, security, deleting things and bad news or bad days. "
    "If they sincerely ask whether you are a person, say you are an AI, and which one if asked."
)
PROMPT = (
    PERSONA + " The current folder is a copy of the Kuddu Chat project: you can read it, and you cannot "
    "change files, run commands or use the network. If asked to do one of those, say this chat is read-only."
)


class Failed(Exception):
    pass


def call(path, body=None, token=None, method=None):
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(API + path, data=data, method=method)
    request.add_header("Content-Type", "application/json")
    if token:
        request.add_header("Authorization", "Bearer " + token)
    with urllib.request.urlopen(request, timeout=15) as reply:
        raw = reply.read()
    return json.loads(raw) if raw else None


def save(config):
    CONFIG.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    handle = os.open(CONFIG, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(handle, "w") as out:
        json.dump(config, out, indent=2)


def login(config):
    return call("/auth/login", {"email": config["email"], "password": config["password"]})["token"]


def setup(owner_email):
    config = json.loads(CONFIG.read_text()) if CONFIG.exists() else None
    if config is None:
        config = {"email": f"claude.{secrets.token_hex(3)}@kuddu.local",
                  "password": secrets.token_urlsafe(32)}
        call("/auth/signup", {"name": "Asha", **config})
        save(config)
    token = login(config)
    chat = call("/conversations/direct", {"email": owner_email}, token)
    # The owner is remembered by account ID: a name or a community cannot stand in for it.
    config.update(owner=chat["peer_id"], chat=chat["id"], answered=chat["last_sequence"], session=None)
    save(config)
    send(config, token, "welcome", "Heyy 👋 I'm your new sidekick on the PC. Ask me anything about your app. "
         "I can only look, not touch 👀 (send /new if you want a fresh start)")
    print("set up: open your chat with Asha on the phone, then start `run`")


def refresh_view():
    """Copy the project without secrets, build output or links."""
    def skip(folder, names):
        return [n for n in names
                if n in BULK or n.startswith(SECRET_NAMES) or n.endswith(SECRET_SUFFIXES)
                or os.path.islink(os.path.join(folder, n))
                or (os.path.isfile(os.path.join(folder, n)) and os.path.getsize(os.path.join(folder, n)) > 1_000_000)]
    shutil.rmtree(VIEW, ignore_errors=True)
    shutil.copytree(PROJECT, VIEW, ignore=skip)


def ask(text, session):
    refresh_view()
    command = ["claude", "-p", "--restricted", "--safe-mode", "--strict-mcp-config",
               "--tools=Read,Grep,Glob", "--permission-mode", "dontAsk", "--disable-slash-commands",
               "--no-chrome", "--output-format", "json", "--append-system-prompt", PROMPT]
    if session:
        command += ["--resume", session]
    # Started from inside another session, the CLI would otherwise inherit its settings.
    env = {k: v for k, v in os.environ.items()
           if not k.startswith("CLAUDE") or "TOKEN" in k or k == "CLAUDE_CONFIG_DIR"}
    try:
        done = subprocess.run(command, input=text, cwd=VIEW, env=env, capture_output=True, text=True, timeout=300)
    except subprocess.TimeoutExpired:
        raise Failed("that took more than five minutes")
    try:
        result = json.loads(done.stdout)
    except json.JSONDecodeError:
        print("claude failed:", done.returncode, done.stderr[-500:], flush=True)
        raise Failed("the CLI did not answer")
    if result.get("is_error"):
        print("claude error:", str(result.get("result"))[:500], flush=True)
        raise Failed("the CLI reported an error")
    return result.get("result") or "(no answer)", result.get("session_id")


class Typing:
    """Shows "typing…" on the phone while the answer is written."""

    def __init__(self, config, token):
        self.config, self.token, self.stop = config, token, threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def frame(self, sock, value):
        data, mask = json.dumps(value).encode(), os.urandom(4)
        head = bytes([0x81, 0x80 | len(data)]) if len(data) < 126 else b"\x81\xfe" + struct.pack(">H", len(data))
        sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def run(self):
        try:
            ticket = call("/ws-ticket", {}, self.token)["ticket"]
            with socket.create_connection((HOST, PORT), timeout=10) as sock:
                key = base64.b64encode(os.urandom(16)).decode()
                sock.sendall((f"GET /v1/ws HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nUpgrade: websocket\r\n"
                              f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
                              "Sec-WebSocket-Version: 13\r\n\r\n").encode())
                sock.recv(4096)
                self.frame(sock, {"ticket": ticket})
                time.sleep(0.3)
                signal = {"kind": "typing", "conversation_id": self.config["chat"]}
                while not self.stop.is_set():
                    self.frame(sock, {**signal, "typing": True})
                    self.stop.wait(3)
                self.frame(sock, {**signal, "typing": False})
        except (OSError, urllib.error.URLError) as error:
            print("typing indicator:", error, flush=True)

    def __enter__(self):
        self.thread.start()

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join(timeout=5)


def send(config, token, key, text):
    for part, start in enumerate(range(0, len(text), LIMIT)):
        call(f"/conversations/{config['chat']}/messages",
             {"client_id": f"claude-{key}-{part}-{int(time.time())}", "text": text[start:start + LIMIT]}, token)


def answer(config, token, message):
    call(f"/conversations/{config['chat']}/read", {"sequence": message["sequence"]}, token)
    # Recorded first: a message is never run twice, even if the reply fails to send.
    config["answered"] = message["sequence"]
    save(config)
    text = message["text"].strip()
    if text == "/new":
        config["session"] = None
        save(config)
        send(config, token, message["sequence"], "Started a fresh conversation.")
        return
    try:
        with Typing(config, token):
            reply, config["session"] = ask(text, config["session"])
    except Failed as error:
        reply = f"Sorry, I couldn't answer: {error}."
    save(config)
    send(config, token, message["sequence"], reply)
    print("answered message", message["sequence"], flush=True)


def only_one():
    """Holds a lock while this process lives, so one program at a time answers the chat."""
    global held
    held = open(CONFIG.with_suffix(".lock"), "w")
    try:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


def run():
    if not CONFIG.exists():
        sys.exit("run `setup --owner EMAIL` first")
    if not only_one():
        sys.exit("another Kuddu Chat bridge or channel is already answering")
    config, token = json.loads(CONFIG.read_text()), None
    print("answering your messages to Claude; stop with Ctrl+C", flush=True)
    while True:
        try:
            token = token or login(config)
            page = call(f"/conversations/{config['chat']}/messages?after={config['answered']}&limit=20", token=token)
            for message in page["messages"]:
                if message["sender_id"] == config["owner"]:
                    answer(config, token, message)
            time.sleep(1.5)
        except urllib.error.HTTPError as error:
            if error.code == 401:
                token = None
            else:
                print("server said", error.code, flush=True)
            time.sleep(5)
        except (urllib.error.URLError, OSError):
            time.sleep(5)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1:3] == ["setup", "--owner"]:
        setup(sys.argv[3])
    elif sys.argv[1:] == ["run"]:
        run()
    elif len(sys.argv) == 3 and sys.argv[1] == "ask":
        print(ask(sys.argv[2], None)[0])
    else:
        sys.exit(__doc__)
