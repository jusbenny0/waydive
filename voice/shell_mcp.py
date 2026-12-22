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
    except OSError:
        return None
    return None if answer in ("go", "") else answer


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
    real = [os.path.realpath(cwd)] + [os.path.realpath(os.path.join(cwd, os.path.expanduser(w)))
                                      for w in _words(command)[1:] if not w.startswith("-")]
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
    # English, unambiguous output for the model ("22. pro" would be misread); the user's locale is kept elsewhere
    env = {**os.environ, "LC_ALL": "C.UTF-8", "LANGUAGE": "en", "TIME_STYLE": "long-iso"}
    try:
        if d.argv is not None:
            p = subprocess.run(d.argv, cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT_S, stdin=subprocess.DEVNULL, env=env)
        else:
            p = subprocess.run(["bash", "-c", command], cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT_S,
                               stdin=subprocess.DEVNULL, env=env)
    except subprocess.TimeoutExpired:
        log({"command": command, "decision": d.action, "result": "timeout"})
        return f"killed after {TIMEOUT_S} s", True
    except OSError as e:
        return f"cannot run: {e}", True
    out = (p.stdout + (("\n[stderr]\n" + p.stderr) if p.stderr.strip() else "")).strip()
    if len(out) > MAX_OUT:
        out = out[:MAX_OUT] + f"\n… ({len(out) - MAX_OUT} more characters cut)"
    log({"command": command, "decision": d.action, "exit": p.returncode})
    return f"exit {p.returncode}\n{out}", p.returncode != 0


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
