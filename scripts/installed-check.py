#!/usr/bin/env python3
"""Check an installed killi: version, one real answer, and removing a route.

    installed-check.py VERSION WORK [KILLI]

Copy next to fake_llm.py onto a Mac or a Debian server. WORK is a new folder that
becomes killi's HOME for the check; the machine's own settings and keys are neither
read nor changed, and nothing is deleted. KILLI defaults to `killi` on PATH.

Environment: KILLI_CHECK_PORT (default: a free port), KILLI_CHECK_WAIT (seconds
between key presses, default 0.35), KILLI_CHECK_TIMEOUT (seconds to wait for a
screen or process, default 15).
"""

import fcntl
import json
import os
import platform
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path

ANSI = re.compile(r"\x1b(?:\][^\x07\x1b]*(?:\x07|\x1b\\)|\[[0-?]*[ -/]*[@-~]|[@-~])")
QUERY = re.compile(rb"\x1b\[6n|\x1b\[c|\x1b\]1[01];\?(?:\x1b\\|\x07)|\x1b\[\?u")
IDLE = ("ask, / for commands and skills, @ for files", "fills it")
CONFIG = """\
[providers.check]
type = "openai"
base_url = "http://127.0.0.1:{port}/v1"
api_key = "none"

[models."check/fake"]
provider = "check"
model = "fake"

default_model = "check/fake"

[routes.checkroute]
purpose = "a route for the installed check"
models = ["check/fake"]
"""


class CheckError(Exception):
    pass


def number(name, default, integer=False):
    raw = os.environ.get(name, "")
    try:
        value = int(raw) if integer else float(raw)
        return value if value > 0 else default
    except ValueError:
        return default


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def child_env(home):
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith("KILLI_") and k not in ("XDG_CONFIG_HOME", "TERM_PROGRAM")
    }
    env.update(
        HOME=str(home),
        TERM="xterm-256color",
        TERM_PROGRAM="kil",
        KILLI_NO_UPDATE_CHECK="1",
    )
    return env


def read_version(killi, env, timeout):
    try:
        result = subprocess.run(
            [killi, "--version"],
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise CheckError(f"--version failed: {exc}") from exc
    if result.returncode != 0:
        raise CheckError(f"--version exited {result.returncode}: {result.stderr.strip()}")
    return result.stdout.strip()


def read_answer(killi, env, cwd, timeout):
    try:
        result = subprocess.run(
            [killi, "-p", "hello", "--json"],
            env=env,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise CheckError(f"-p hello --json failed: {exc}") from exc
    if result.returncode != 0:
        raise CheckError(f"-p hello --json exited {result.returncode}: {result.stderr.strip()}")
    try:
        data = json.loads(result.stdout.strip())
    except ValueError as exc:
        raise CheckError(f"-p hello --json produced no JSON: {result.stdout.strip()[:200]}") from exc
    if data.get("stop_reason") != "completed" or data.get("error"):
        raise CheckError(f"answer did not complete: stop_reason={data.get('stop_reason')}, error={data.get('error')}")
    if not data.get("final_text"):
        raise CheckError("answer completed with empty final_text")


class Terminal:
    def __init__(self, killi, env, cwd, wait, timeout):
        self.wait = wait
        self.timeout = timeout
        self.text = ""
        self.pending = b""
        self.dead = False
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 100, 0, 0))
                os.chdir(cwd)
                os.execve(killi, [killi], env)
            except BaseException:
                os._exit(127)
        os.set_blocking(self.fd, False)

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            left = end - time.monotonic()
            ready, _, _ = select.select([self.fd], [], [], min(left, 0.05))
            if not ready:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                self.dead = True
                return
            if not data:
                self.dead = True
                return
            self.pending = (self.pending + data)[-256:]
            self.text += ANSI.sub("", data.decode("utf-8", "replace"))
            while match := QUERY.search(self.pending):
                query = match.group(0)
                if query == b"\x1b[6n":
                    reply = b"\x1b[1;1R"
                elif query == b"\x1b[c":
                    reply = b"\x1b[?62;c"
                elif query.startswith(b"\x1b]10"):
                    reply = b"\x1b]10;rgb:dddd/dddd/dddd\x1b\\"
                elif query.startswith(b"\x1b]11"):
                    reply = b"\x1b]11;rgb:1111/1313/1616\x1b\\"
                else:
                    reply = b""
                self.pending = self.pending[:match.start()] + self.pending[match.end():]
                if reply:
                    try:
                        os.write(self.fd, reply)
                    except OSError:
                        self.dead = True
                        return

    def send(self, keys):
        if self.dead:
            raise CheckError("killi exited before the route check finished")
        self.text = ""
        try:
            os.write(self.fd, keys.encode())
        except OSError as exc:
            raise CheckError(f"could not send keys: {exc}") from exc
        self.pump(self.wait)

    def wait_for(self, needle):
        deadline = time.monotonic() + self.timeout
        while time.monotonic() < deadline:
            if self.dead:
                raise CheckError(f"killi exited while waiting for {needle!r}")
            if needle in self.text:
                return
            self.pump(0.1)
        raise CheckError(f"timed out waiting for {needle!r}; screen: {self.text[-300:].strip()!r}")

    def wait_idle(self):
        deadline = time.monotonic() + self.timeout
        while time.monotonic() < deadline:
            if self.dead:
                raise CheckError("killi exited before reaching the idle prompt")
            if any(mark in self.text for mark in IDLE) and "Esc to interrupt" not in self.text:
                return
            self.pump(0.1)
        raise CheckError(f"no idle prompt; screen: {self.text[-300:].strip()!r}")

    def close(self):
        try:
            os.close(self.fd)
        except OSError:
            pass
        try:
            pid, _ = os.waitpid(self.pid, os.WNOHANG)
            if pid == 0:
                os.kill(self.pid, signal.SIGTERM)
                os.waitpid(self.pid, 0)
        except (ChildProcessError, OSError):
            pass


def remove_route(term, config_path):
    term.wait_idle()
    term.send("/route\r")
    term.wait_for("checkroute")
    term.send("\r")
    term.wait_for("Route checkroute")
    term.wait_for("Remove")
    term.send("\x1b[B" * 5)
    term.send("\r")
    term.wait_for("Remove route `checkroute`?")
    term.send("\r")
    term.wait_for("Route `checkroute` removed.")
    deadline = time.monotonic() + term.timeout
    while time.monotonic() < deadline:
        content = config_path.read_text()
        if not re.search(r"^\s*\[routes\.checkroute\]", content, re.M):
            break
        time.sleep(0.1)
    else:
        raise CheckError("[routes.checkroute] is still in the config")
    term.send("\x1b")
    term.wait_idle()
    term.send("/exit\r")
    deadline = time.monotonic() + term.timeout
    while time.monotonic() < deadline:
        pid, _ = os.waitpid(term.pid, os.WNOHANG)
        if pid:
            return
        term.pump(0.1)
    raise CheckError("killi did not quit on /exit")


def main():
    host = f"{socket.gethostname()} {platform.machine()}"
    if len(sys.argv) not in (3, 4):
        print(f"FAIL {host}: usage: installed-check.py VERSION WORK [KILLI]")
        return 1
    version, work_arg = sys.argv[1], sys.argv[2]
    killi = sys.argv[3] if len(sys.argv) == 4 else "killi"
    resolved = shutil.which(killi)
    if resolved is None:
        print(f"FAIL {host}: killi not found: {killi}")
        return 1
    killi = resolved
    work = Path(work_arg).expanduser().resolve()
    fake = Path(__file__).with_name("fake_llm.py")
    port = number("KILLI_CHECK_PORT", 0, integer=True) or free_port()
    wait = number("KILLI_CHECK_WAIT", 0.35)
    timeout = number("KILLI_CHECK_TIMEOUT", 15.0)

    server = term = None
    try:
        if not fake.is_file():
            raise CheckError(f"fake_llm.py not found next to this script: {fake}")
        config_path = work / ".killi" / "config.toml"
        if config_path.exists():
            raise CheckError(f"{config_path} already exists")
        project = work / "project"
        config_path.parent.mkdir(parents=True, exist_ok=True)
        project.mkdir(parents=True, exist_ok=True)
        config_path.write_text(CONFIG.format(port=port))
        (config_path.parent / "command-guide.json").write_text('{"command": "killi"}\n')

        env = child_env(work)
        shown = read_version(killi, env, timeout)
        if shown not in (f"killi {version}", f"killi {version.replace('+', '.')}"):
            raise CheckError(f"--version printed {shown!r}, expected killi {version}")

        server = subprocess.Popen(
            [sys.executable, str(fake), str(port)],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if server.poll() is not None:
                raise CheckError(f"fake_llm.py exited {server.returncode}")
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                    break
            except OSError:
                time.sleep(0.05)
        else:
            raise CheckError(f"fake_llm.py did not listen on port {port}")

        read_answer(killi, env, project, timeout)
        term = Terminal(killi, env, project, wait, timeout)
        remove_route(term, config_path)
        print(f"OK {host} killi {version}: answers, route removed")
        return 0
    except CheckError as exc:
        print(f"FAIL {host}: {exc}")
        return 1
    except Exception as exc:
        print(f"FAIL {host}: {type(exc).__name__}: {exc}")
        return 1
    finally:
        if term is not None:
            term.close()
        if server is not None:
            server.terminate()
            try:
                server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == "__main__":
    sys.exit(main())
