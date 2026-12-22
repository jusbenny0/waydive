"""Pure logic of the voice window (no Qt, no audio, no processes): unit tested.

- Endpointer: decides from 16 kHz s16 mono chunks when speech started and ended.
- claude_args / child_env: how Haiku is started with only the waydive tools.
- describe_event: one line per stream-json event of `claude -p` for the log.
"""
from __future__ import annotations

import json
import subprocess
import math
import os
from dataclasses import dataclass, field

RATE = 16000
CHUNK_MS = 100
CHUNK_BYTES = RATE * 2 * CHUNK_MS // 1000  # s16 mono

MODEL = os.environ.get("WAYDIVE_VOICE_MODEL", "claude-haiku-5-5")

SYSTEM_PROMPT = """\
You are a voice-controlled assistant for a KDE Plasma (Wayland) desktop. The user
speaks English; the request is a speech transcript and may contain recognition
errors: work out what they meant.
You control the desktop only with the waydive tools. Start with list_apps or
observe. Before clicking coordinates, prefer open_path, launch_app,
focus_window, click_text, find and app_action. After each action check the
result (observe or wait_for).
For system facts (disk space, memory, files, git, packages, logs) use
run_command instead of typing into a terminal window. Commands that change
anything ask the user; suggest them only when the user asks for it.
The Waydive bar at the top of the screen and the 'Waydive Voice' window are your
own controls: never click them. If the 'Waydive Voice' window is active, switch
with focus_window to the window the request is about.
Another window can come to the front in the middle of a task (a chat app, a
notification). When a tool says the active window changed, or observe shows a
window you were not working in, go back with focus_window to the window of the
task, observe again and carry on; never act in the other window.
Before you finish, close any menu or popup you opened (press_key escape, then
observe to check it is gone) unless the user asked to leave it open.
Confirmation dialogs are for the human: never click them, never work around
them, and never retry a step another way after the human denied it. If an
action comes back cancelled by the user, stop and do nothing more unless told
to "observe again". Never delete, send or pay without an explicit request.
Your answer is read aloud: when done, say in one short plain English sentence
(no formatting) what you did or why it was not possible. If the request makes
no sense, ask one short question and do nothing."""


def rms_db(chunk: bytes) -> float:
    """Level of s16 little-endian samples in dBFS (-100 for silence)."""
    n = len(chunk) // 2
    if n == 0:
        return -100.0
    import array

    a = array.array("h")
    a.frombytes(chunk[: n * 2])
    if os.sys.byteorder != "little":
        a.byteswap()
    s = sum(x * x for x in a) / n
    if s <= 0:
        return -100.0
    return 10 * math.log10(s / (32768.0 * 32768.0))


@dataclass
class Endpointer:
    """Speech start/end from levels: the first chunks set the noise floor,
    speech is `margin_db` above it (at least `min_speech_db`), the utterance
    ends after `end_silence_ms` below it, or at `max_s`. If nobody speaks
    within `no_speech_s`, it ends with no speech."""

    margin_db: float = 12.0
    min_speech_db: float = -45.0
    calibrate_ms: int = 300
    start_ms: int = 200
    end_silence_ms: int = 1200
    max_s: float = 30.0
    no_speech_s: float = 8.0
    floor_db: float = -60.0
    elapsed_ms: int = 0
    speech_ms: int = 0
    silence_ms: int = 0
    started: bool = False
    _cal: list = field(default_factory=list)

    @property
    def threshold(self) -> float:
        return max(self.floor_db + self.margin_db, self.min_speech_db)

    def feed(self, level_db: float, ms: int = CHUNK_MS) -> str:
        """Returns 'calibrating', 'waiting', 'speaking', 'done' or 'no_speech'."""
        self.elapsed_ms += ms
        if self.elapsed_ms <= self.calibrate_ms:
            self._cal.append(level_db)
            self.floor_db = sorted(self._cal)[len(self._cal) // 2]
            return "calibrating"
        loud = level_db >= self.threshold
        if not self.started:
            self.speech_ms = self.speech_ms + ms if loud else 0
            if self.speech_ms >= self.start_ms:
                self.started = True
                self.silence_ms = 0
                return "speaking"
            if self.elapsed_ms >= self.no_speech_s * 1000:
                return "no_speech"
            return "waiting"
        self.silence_ms = 0 if loud else self.silence_ms + ms
        if self.silence_ms >= self.end_silence_ms or self.elapsed_ms >= self.max_s * 1000:
            return "done"
        return "speaking"


def mcp_config(waydive_bin: str, dry_run: bool = False, presence_sock: str | None = None,
               shell: list[str] | None = None) -> dict:
    """waydive (and optionally the restricted terminal server `shell`, a
    command line). `presence_sock`: where waydive tells the window about each
    input before it happens (cursor animation, pause while the user has the mouse)."""
    env = {"WAYDIVE_DRY_RUN": "1"} if dry_run else {}
    wenv = dict(env, WAYDIVE_PRESENCE_SOCK=presence_sock) if presence_sock else env
    servers = {"waydive": {"command": waydive_bin, "args": ["mcp"], "env": wenv}}
    if shell:
        servers["waydive-shell"] = {"command": shell[0], "args": shell[1:], "env": wenv}
    return {"mcpServers": servers}


def claude_args(text: str, mcp_file: str, resume: str | None = None, model: str = MODEL) -> list[str]:
    """`claude -p` with only the waydive tools: no built-in tools (no shell,
    no file edits), no other MCP servers, waydive tools allowed without a
    prompt (waydive asks the human itself for risky actions)."""
    a = ["-p", text, "--model", model,
         "--mcp-config", mcp_file, "--strict-mcp-config",
         "--tools", "", "--allowedTools", "mcp__waydive,mcp__waydive-shell",
         "--output-format", "stream-json", "--verbose",
         "--append-system-prompt", SYSTEM_PROMPT]
    if resume:
        a += ["--resume", resume]
    return a


# Variables a parent Claude Code session sets; inherited by a child `claude`
# they make it use the parent's host auth (seen 21. 12.: "OAuth session expired").
_DROP_PREFIXES = ("CLAUDE_CODE_", "CLAUDE_AGENT_SDK", "CLAUDE_DESKTOP_", "CLAUDE_PREVIEW_")
_DROP = {"CLAUDECODE", "ANTHROPIC_BASE_URL", "CLAUDE_PID", "CLAUDE_EFFORT",
         # set in Claude sessions: GTK apps that waydive launches would then never join the a11y bus
         "NO_AT_BRIDGE"}


def child_env(env: dict[str, str]) -> dict[str, str]:
    return {k: v for k, v in env.items() if k not in _DROP and not k.startswith(_DROP_PREFIXES)}


def a11y_enabled() -> bool | None:
    """org.a11y.Status IsEnabled of this session (None if the bus cannot be asked)."""
    try:
        out = subprocess.run(["busctl", "--user", "get-property", "org.a11y.Bus", "/org/a11y/bus",
                              "org.a11y.Status", "IsEnabled"], capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if out.returncode != 0:
        return None
    return out.stdout.strip().endswith("true")


def set_a11y(on: bool) -> bool:
    try:
        return subprocess.run(["busctl", "--user", "set-property", "org.a11y.Bus", "/org/a11y/bus",
                               "org.a11y.Status", "IsEnabled", "b", "true" if on else "false"],
                              capture_output=True, timeout=5).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def _short(v, n: int = 60) -> str:
    s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
    s = " ".join(s.split())
    return s if len(s) <= n else s[: n - 1] + "…"


def describe_tool(name: str, inp: dict) -> str:
    name = name.removeprefix("mcp__waydive__")
    if name == "mcp__waydive-shell__run_command":
        return f"$ {_short(inp.get('command', ''), 60)}"
    if name in ("click", "click_in_screenshot"):
        if inp.get("element") is not None:
            what = f"[{inp['element']}]"
        else:
            what = f"({inp.get('x')}, {inp.get('y')})"
        btn = inp.get("button")
        return f"{name} {what}" + (f" {btn}" if btn and btn != "left" else "")
    if name == "type_text":
        return f"type_text “{_short(inp.get('text', ''), 40)}”" + (" + Enter" if inp.get("submit") else "")
    if name == "press_key":
        return f"press_key {inp.get('combo', '')}"
    for key in ("text", "path", "desktop_id", "pattern", "query", "name", "app"):
        if inp.get(key):
            return f"{name} {_short(inp[key], 40)}"
    return name


@dataclass
class Line:
    kind: str  # 'tool', 'result', 'error', 'say', 'done', 'info'
    text: str


def describe_event(o: dict) -> list[Line]:
    """Lines for the log from one stream-json object of `claude -p --verbose`."""
    t = o.get("type")
    out: list[Line] = []
    if t == "system" and o.get("subtype") == "init":
        bad = [s.get("name") for s in o.get("mcp_servers", []) if s.get("status") != "connected"]
        if bad:
            out.append(Line("error", "MCP server not connected: " + ", ".join(bad)))
    elif t == "assistant":
        for c in o.get("message", {}).get("content", []):
            if c.get("type") == "tool_use":
                out.append(Line("tool", "→ " + describe_tool(c.get("name", ""), c.get("input") or {})))
            elif c.get("type") == "text" and c.get("text", "").strip():
                out.append(Line("say", c["text"].strip()))
    elif t == "user":
        for c in o.get("message", {}).get("content", []):
            if c.get("type") != "tool_result":
                continue
            content = c.get("content")
            if isinstance(content, list):
                content = " ".join(x.get("text", "[image]" if x.get("type") == "image" else "") for x in content)
            lines = [x.strip() for x in (content or "").splitlines() if x.strip()]
            first = " | ".join(lines[:2])
            out.append(Line("error" if c.get("is_error") else "result", "  " + _short(first, 90)))
    elif t == "result":
        secs = (o.get("duration_ms") or 0) / 1000
        if o.get("is_error") or o.get("subtype") != "success":
            out.append(Line("error", f"Error: {_short(o.get('result') or o.get('subtype'), 120)}"))
        else:
            out.append(Line("done", f"Done in {secs:.1f} s"))
    return out


AUTH_HINT = "Claude CLI is not logged in: run `claude auth login` in a terminal."


def auth_problem(o: dict) -> bool:
    text = ""
    if o.get("type") == "result":
        text = str(o.get("result", ""))
    elif o.get("type") == "assistant":
        text = " ".join(c.get("text", "") for c in o.get("message", {}).get("content", []))
    t = text.lower()
    # the CLI's own wording only ("Please run /login"), not any answer that mentions /login
    return "failed to authenticate" in t or "not logged in" in t or "please run /login" in t
