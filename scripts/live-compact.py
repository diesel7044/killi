"""One live compaction: fill a session by reading source files, /compact, ask what is remembered.

Usage: /usr/bin/python3 -I scripts/live-compact.py [MODEL]
Runs tmp/target/debug/killi in a terminal of its own from tmp/live, an empty repository, so that
undo has nothing to copy before the first request, with the present
~/.killi/config.toml, and prints sizes only: tokens before and after, the summary's length,
how much stayed word for word, and the answer to the last question.
"""
import fcntl
import json
import os
import pathlib
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
MODEL = sys.argv[1] if len(sys.argv) > 1 else "opencode-go/hy4-flash"
NAMES = [
    "agent/turn.rs", "agent/request.rs", "agent/compact.rs", "agent/lifecycle.rs",
    "config.rs", "config/resolve.rs", "config/keys.rs", "delegation.rs", "tools/bash.rs",
    "session/load.rs", "session/list.rs", "agent/history.rs",
]
FILES = [str(ROOT / "src" / n) for n in NAMES]
LIVE = ROOT / "tmp/live"
SESSIONS = pathlib.Path.home() / ".killi/sessions"
started = time.time()
if not (LIVE / ".git").exists():
    subprocess.run(["git", "init", "-q", str(LIVE)], check=True)

pid, fd = pty.fork()
if pid == 0:
    os.chdir(LIVE)
    os.environ["TERM"] = "xterm-256color"
    os.environ["KILLI_NO_UPDATE_CHECK"] = "1"
    os.execv(str(ROOT / "tmp/target/debug/killi"), ["killi", "-m", MODEL])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 140, 0, 0))
screen = b""


def pump(seconds):
    global screen
    until = time.time() + seconds
    while time.time() < until:
        ready, _, _ = select.select([fd], [], [], 0.2)
        if ready:
            try:
                screen = (screen + os.read(fd, 65536))[-20000:]
            except OSError:
                return


def log_path():
    logs = [p for p in SESSIONS.rglob("*.jsonl") if p.stat().st_mtime >= started - 1]
    for path in sorted(logs, key=lambda p: -p.stat().st_mtime):
        if "MAGNOLIA" in path.read_text(encoding="utf-8", errors="replace"):
            return path
    return None


def entries():
    path = log_path()
    if not path:
        return []
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    out = []
    for line in lines:
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


def wait(test, limit):
    until = time.time() + limit
    while time.time() < until:
        pump(2)
        found = test(entries())
        if found:
            return found
    return None


def send(text):
    os.write(fd, b"\x1b[200~" + text.encode() + b"\x1b[201~")
    pump(1)
    os.write(fd, b"\r")


def answered(after):
    """The first reply without tool calls after `after` log entries."""
    def test(log):
        for entry in log[after:]:
            m = entry.get("message", {})
            if entry.get("type") == "message" and m.get("role") == "assistant":
                if not m.get("tool_calls") and str(m.get("content") or "").strip():
                    return m["content"]
        return None
    return test


def finish(code):
    os.write(fd, b"\x03")
    pump(1)
    os.write(fd, b"\x03")
    pump(2)
    try:
        os.kill(pid, 15)
    except OSError:
        pass
    os._exit(code)


pump(4)
send(
    "The code word for later is MAGNOLIA-42. Read these files whole with the read tool, one "
    "call per step, no commentary between them, then answer with the single word DONE: "
    + ", ".join(FILES)
)
done = wait(answered(0), 420)
if not done:
    print("no answer to the first prompt")
    print(re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", screen)[-1500:].decode("utf-8", "replace"))
    finish(1)
log = entries()
bills = [e["prompt"] for e in log if e.get("type") == "usage"]
print("steps", len(bills), "context", bills[-1])
at = len(log)
clock = time.time()
send("/compact")
entry = wait(
    lambda es: next((e for e in es[at:] if e.get("type") == "compaction"), None), 420
)
if not entry:
    print("no compaction")
    print(re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", screen)[-1500:].decode("utf-8", "replace"))
    finish(1)
cause = entry["cause"]
messages = entry["messages"]
print("compaction", json.dumps(cause), "in", round(time.time() - clock), "s")
tail = [i for i, m in enumerate(messages) if m["role"] == "assistant"]
kept = messages[tail[0]:] if tail else []
print("messages", len(messages), "kept word for word", len(kept), "chars", len(json.dumps(kept)))
print("summary chars", len(messages[1]["content"]), "own block chars", len(messages[2]["content"]))
print("own block:", messages[2]["content"][:700])
at = len(entries())
send("Without any tool: what was the code word, and which file did you read first?")
print("answer:", wait(answered(at), 180))
bills = [e["prompt"] for e in entries() if e.get("type") == "usage"]
print("context after, billed", bills[-1])
finish(0)
