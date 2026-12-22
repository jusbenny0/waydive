#!/usr/bin/env python3
"""Small MCP server (stdio) with one tool, `run_command`, for the voice
window's agent. Read-only commands from shell_policy run at once; anything
else opens a dialog (default No, 60 s timeout = No); some are refused.
Output is cut to 4000 characters, the command is killed after 30 s.
Every call is logged locally to ~/.local/state/waydive-voice/shell.log.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from shell_policy import SECRET, decide  # noqa: E402

STATE = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "waydive-voice"
DRY = os.environ.get("WAYDIVE_DRY_RUN") == "1"
TIMEOUT_S = 30
MAX_OUT = 4000

TOOL = {
    "name": "run_command",
    "description": (
        "Run one terminal command on the user's computer (bash, in the home folder unless cwd is given) "
        "and get its output. Read-only commands (ls, df, free, git status, pacman -Q, journalctl, find, grep …) "
        "run at once as long as they are a single command without pipes, redirections or wildcards (those ask). "
        "Anything that changes the system asks the user first and may be denied; sudo, curl, ssh, "
        "dd and similar are refused. Prefer this over typing into a terminal window."
    ),
    "inputSchema": {
        "type": "object",
        "properties": {
            "command": {"type": "string", "description": "The command line, e.g. 'df -h'"},
            "cwd": {"type": "string", "description": "Working folder, default the home folder"},
        },
        "required": ["command"],
    },
}


def log(rec: dict) -> None:
    STATE.mkdir(parents=True, exist_ok=True)
    rec = {"time": time.strftime("%Y-%m-%d %H:%M:%S"), **rec}
    with open(STATE / "shell.log", "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def ask_user(command: str, reason: str, destructive: bool) -> bool:
    warn = "\n\n⚠ This command may delete or change data." if destructive else ""
    text = f"Waydive (voice bar) wants to run a command:\n\n{command}\n\nWhy it asks: {reason}{warn}"
    try:
        r = subprocess.run(["zenity", "--question", "--title=Waydive: confirm command", f"--text={text}",
                            "--ok-label=Run once", "--cancel-label=Deny", "--default-cancel",
                            "--timeout=60", "--no-markup", "--width=480"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except OSError:
        return False  # no dialog = no
    return r.returncode == 0


def wait_turn(command: str) -> str | None:
    """Ask the voice bar (WAYDIVE_PRESENCE_SOCK) before running: it answers at
    once, or holds the answer while the user has the mouse. None = go,
    else the reason it must not run. No bar = go."""
    path = os.environ.get("WAYDIVE_PRESENCE_SOCK")
    if not path:
        return None
    import socket
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(3)
            s.connect(path)
            s.sendall((json.dumps({"kind": "command", "desc": "$ " + command[:80]}) + "\n").encode())
            s.settimeout(3600)
            answer = s.makefile().readline().strip()
    except OSError as e:
        return f"cancel the voice bar did not answer ({e})"   # the bar is the user's: no answer is no
    return None if answer == "go" else (answer or "cancel the voice bar closed")


def _words(command: str) -> list[str]:
    import shlex
    try:
        return shlex.split(command)
    except ValueError:
        return []


def run_command(args: dict, asker=ask_user) -> tuple[str, bool]:
    command = str(args.get("command", ""))
    cwd = os.path.expanduser(str(args.get("cwd") or "~"))
    d = decide(command)
    if d.action == "refuse":
        log({"command": command, "decision": "refused", "reason": d.reason})
        return f"REFUSED: {d.reason}", True
    if not Path(cwd).is_dir():
        return f"no such folder: {cwd}", True
    # the real files behind relative paths and links: secrets never go to the model
    cand = [os.path.join(cwd, os.path.expanduser(w)) for w in _words(command)[1:] if not w.startswith("-")]
    real = [os.path.realpath(cwd)] + [os.path.realpath(c) for c in cand if os.path.lexists(c)]
    if d.action != "refuse" and any(SECRET.search(r) for r in real):
        log({"command": command, "decision": "refused", "reason": "secret path"})
        return "REFUSED: reads keys, passwords or tokens; the voice window never shows those to the model", True
    held = wait_turn(command)
    if held is not None:
        log({"command": command, "decision": "held", "reason": held})
        return f"NOT DONE: {held.removeprefix('cancel').strip() or 'cancelled'}", True
    if d.action == "ask":
        if DRY:
            log({"command": command, "decision": "dry-run", "reason": d.reason})
            return f"NOT RUN (dry run: no dialog was shown, nothing changed). It would have asked the user ({d.reason}).", False
        if not asker(command, d.reason, d.destructive):
            log({"command": command, "decision": "denied", "reason": d.reason})
            return "NOT DONE: the user did not allow this command", True
    # English, unambiguous output for the model ("22. pro" would be misread)
    env = {**os.environ, "LC_ALL": "C.UTF-8", "LANGUAGE": "en", "TIME_STYLE": "long-iso"}
    argv = d.argv if d.argv is not None else ["bash", "-c", command]
    if d.action == "run":
        # not asked = not trusted: read-only root, no network, secrets hidden, clean environment
        argv, env = sandbox(argv, env), None
    try:
        code, out = run_capped(argv, cwd, env)
    except subprocess.TimeoutExpired:
        log({"command": command, "decision": d.action, "result": "timeout"})
        return f"killed after {TIMEOUT_S} s", True
    except OSError as e:
        return f"cannot run: {e}", True
    log({"command": command, "decision": d.action, "exit": code})
    return f"exit {code}\n{out}", code != 0


HOME = os.path.expanduser("~")
# hidden from commands that run without asking (keys, tokens, passwords, browser and chat data, shell history)
HIDDEN = [".ssh", ".gnupg", ".password-store", ".pki", ".aws", ".kube", ".docker", ".netrc", ".git-credentials",
          ".gitconfig", ".config/git", ".pgpass", ".npmrc", ".pypirc", ".local/share/keyrings", ".local/share/kwalletd",
          ".mozilla", ".thunderbird", ".config/BraveSoftware", ".config/google-chrome", ".config/chromium",
          ".config/vivaldi", ".config/microsoft-edge", ".config/opera", ".config/Claude", ".claude", ".claude.json",
          ".config/gh", ".config/hub", ".config/rclone", ".config/Signal", ".config/discord", ".config/Slack",
          ".local/share/TelegramDesktop", ".bash_history", ".zsh_history", ".zhistory", ".histfile",
          ".python_history", ".local/share/fish", ".lesshst", ".node_repl_history", ".sqlite_history",
          ".local/state/waydive-voice", "Desktop/Tools"]


def sandbox(argv: list[str], env: dict) -> list[str]:
    if not Path("/usr/bin/bwrap").exists():
        return argv   # (install.sh lists bubblewrap; without it the policy alone decides)
    b = ["/usr/bin/bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/var/tmp",
         "--unshare-net", "--unshare-ipc", "--die-with-parent", "--new-session", "--clearenv"]
    for rel in HIDDEN:
        path = os.path.join(HOME, rel)
        if os.path.isdir(path) and not os.path.islink(path):
            b += ["--tmpfs", path]
        elif os.path.lexists(path):
            b += ["--ro-bind", "/dev/null", path]
    for k in ("PATH", "HOME", "USER", "LOGNAME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "SHELL"):
        if os.environ.get(k):
            b += ["--setenv", k, os.environ[k]]
    b += ["--setenv", "TMPDIR", "/var/tmp"]   # /tmp stays readable (read-only); scratch space is private
    for k in ("LC_ALL", "LANGUAGE", "TIME_STYLE"):
        b += ["--setenv", k, env[k]]
    return b + ["--", *argv]


def _limits():
    import resource
    resource.setrlimit(resource.RLIMIT_AS, (2 << 30, 2 << 30))     # 2 GB: no command eats the laptop's RAM
    resource.setrlimit(resource.RLIMIT_FSIZE, (64 << 20, 64 << 20))


def run_capped(argv: list[str], cwd: str, env: dict | None) -> tuple[int, str]:
    """Run with stdout+stderr read in chunks; past MAX_OUT the command is killed (no 30 s of /dev/zero in memory)."""
    p = subprocess.Popen(argv, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                         env=env, preexec_fn=_limits, start_new_session=True)
    buf, cut, t0 = bytearray(), False, time.monotonic()
    import select
    while True:
        left = TIMEOUT_S - (time.monotonic() - t0)
        if left <= 0:
            _kill(p)
            raise subprocess.TimeoutExpired(argv, TIMEOUT_S)
        r, _, _ = select.select([p.stdout], [], [], min(left, 0.5))
        if not r:
            if p.poll() is not None:
                break
            continue
        chunk = os.read(p.stdout.fileno(), 65536)
        if not chunk:
            break
        buf += chunk
        if len(buf) > MAX_OUT * 4:
            cut = True
            _kill(p)
            break
    code = p.wait()
    out = buf.decode("utf-8", "replace").strip()
    if len(out) > MAX_OUT or cut:
        out = out[:MAX_OUT] + "\n… (output cut)"
    return code, out


def _kill(p):
    import signal
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except OSError:
        pass


def handle(msg: dict) -> dict | None:
    mid, method = msg.get("id"), msg.get("method")
    if mid is None:
        return None
    if method == "initialize":
        res = {"protocolVersion": msg.get("params", {}).get("protocolVersion", "2025-06-18"),
               "capabilities": {"tools": {}}, "serverInfo": {"name": "waydive-shell", "version": "0.1"}}
    elif method == "tools/list":
        res = {"tools": [TOOL]}
    elif method == "tools/call":
        p = msg.get("params", {})
        if p.get("name") != "run_command":
            return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": "unknown tool"}}
        text, err = run_command(p.get("arguments") or {})
        res = {"content": [{"type": "text", "text": text}], "isError": err}
    elif method == "ping":
        res = {}
    else:
        return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": f"unknown method {method}"}}
    return {"jsonrpc": "2.0", "id": mid, "result": res}


def main() -> None:
    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        out = handle(msg)
        if out is not None:
            sys.stdout.write(json.dumps(out, ensure_ascii=False) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
