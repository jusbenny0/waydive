#!/usr/bin/env python3
"""Waydive Voice: a bar at the top of the screen you talk to; Claude Haiku
drives the KDE desktop through the waydive MCP server, shows its own cursor
flying to each click, answers aloud, and steps back while you use the mouse.

    waydive-voice            show the bar and listen
    waydive-voice --toggle   for a KDE shortcut: listen / finish listening /
                             stop the running task
    waydive-voice --stop     stop listening and the running task
    waydive-voice --quit
    waydive-voice --say "open Downloads"   send a typed command (tests, scripts)
    waydive-voice --wav file.wav           transcribe a recording instead of the mic

Speech: PipeWire (`pw-record`) -> faster-whisper on this machine (nothing
leaves the computer). The transcript goes to `claude -p` with the model
claude-haiku-5-5, the user's own Claude login, only the waydive tools
(`--tools ""`, `--strict-mcp-config`), a restricted terminal tool
(shell_mcp.py) and a short English system prompt. Before every input waydive
tells the bar (WAYDIVE_PRESENCE_SOCK): its cursor flies there first, and
while the user moves the mouse or types, the action (or terminal command) waits (Cancel/Continue).
Answers are spoken with piper (local); the speaker button mutes.
Env: WAYDIVE_BIN, WAYDIVE_STT_MODEL (base.en; large-v3-turbo for more accuracy), WAYDIVE_STT_DEVICE
(cpu), WAYDIVE_VOICE_MODEL, WAYDIVE_DRY_RUN=1 (tools see but change nothing),
WAYDIVE_CURSOR=off (no cursor animation; actions still wait while you have the mouse),
WAYDIVE_VOICE_MUTE=1, WAYDIVE_SCREEN, WAYDIVE_MIC, WAYDIVE_SPEAKER, WAYDIVE_CURSOR_STYLE=v1.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

from PyQt6.QtCore import QObject, QProcess, QProcessEnvironment, QTimer, Qt, pyqtSignal
from PyQt6.QtGui import QColor, QFont, QKeySequence, QShortcut, QTextCharFormat
from PyQt6.QtNetwork import QLocalServer, QLocalSocket
from PyQt6.QtWidgets import (QApplication, QHBoxLayout, QLabel, QLineEdit, QPlainTextEdit,
                             QProgressBar, QPushButton, QVBoxLayout, QWidget)

sys.path.insert(0, str(Path(__file__).resolve().parent))
import voice_core as vc  # noqa: E402
import layer_shell  # noqa: E402
import skin  # noqa: E402
from input_watch import InputWatch  # noqa: E402
from tts import Speaker  # noqa: E402

os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
ROOT = Path(__file__).resolve().parent.parent
APP_ID = "waydive-voice"
SOCKET = f"waydive-voice-{os.getuid()}"
STATE = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "waydive-voice"
MIC = os.environ.get("WAYDIVE_MIC", "")
WAYDIVE_BIN = os.environ.get("WAYDIVE_BIN") or str(ROOT / "rust/target/release/waydive")
# base.en: 0.44 s for 5.5 s of speech, ~145 MB; large-v3-turbo (3.5 s, ~2 GB) stays optional
STT_MODEL = os.environ.get("WAYDIVE_STT_MODEL", "base.en")
STT_DEVICE = os.environ.get("WAYDIVE_STT_DEVICE", "cpu")
# English; empty = detect the language (measured 21. 12.: ~3 s slower per command)
STT_LANG = os.environ.get("WAYDIVE_STT_LANG", "en") or None
DRY = os.environ.get("WAYDIVE_DRY_RUN") == "1"
RESUME_WITHIN_S = 300      # a new command within 5 min continues the conversation
UNLOAD_AFTER_S = 600       # free the speech model's ~2 GB RAM after 10 idle minutes
HIDE_AFTER_S = 8           # the bar hides when nothing happens (the shortcut brings it back)
CURSOR = os.environ.get("WAYDIVE_CURSOR", "on") != "off"
PRESENCE_SOCK = STATE / "presence.sock"


def claude_bin() -> str:
    """From a KDE shortcut PATH may lack ~/.local/bin."""
    return shutil.which("claude") or next((str(p) for p in (Path.home() / ".local/bin/claude",) if p.exists()), "claude")


def log_file(line: str) -> None:
    STATE.mkdir(parents=True, exist_ok=True)
    with open(STATE / "log.txt", "a", encoding="utf-8") as f:
        f.write(time.strftime("%Y-%m-%d %H:%M:%S ") + line + "\n")


# ------------------------------------------------------------------ windows
def active_window() -> tuple[str, str]:
    """(KWin window id, class) of the active window, via kdotool."""
    # two calls: chained, kdotool prints only the class (checked 21. 12.)
    try:
        wid = subprocess.run(["kdotool", "getactivewindow"], capture_output=True, text=True, timeout=2).stdout.strip()
        if not wid:
            return "", ""
        cls = subprocess.run(["kdotool", "getwindowclassname", wid], capture_output=True, text=True, timeout=2).stdout.strip()
        return wid, cls
    except (OSError, subprocess.TimeoutExpired):
        return "", ""


def activate(wid: str) -> None:
    subprocess.run(["kdotool", "windowactivate", wid], capture_output=True, timeout=2)


UI_SCREEN = os.environ.get("WAYDIVE_SCREEN", "")   # e.g. eDP-1: bar and agent cursor only on that output


def ui_screens():
    """Outputs the bar and the agent cursor may use (all, or the one in WAYDIVE_SCREEN)."""
    all_ = QApplication.screens()
    if UI_SCREEN:
        named = [s for s in all_ if s.name() == UI_SCREEN]
        if named:
            return named
    return [QApplication.primaryScreen()] if not all_ else all_


def pointer_position() -> tuple[int, int] | None:
    """Global pointer position via kdotool ('x:643 y:575 screen:1 …')."""
    try:
        out = subprocess.run(["kdotool", "getmouselocation"], capture_output=True, text=True, timeout=2).stdout
        f = dict(kv.split(":", 1) for kv in out.split() if ":" in kv)
        return int(f["x"]), int(f["y"])
    except (OSError, subprocess.TimeoutExpired, KeyError, ValueError):
        return None


# ------------------------------------------------------------------- audio
class Recorder(QObject):
    """pw-record raw s16 16 kHz mono -> chunks -> Endpointer; emits the level
    and, at the end, the audio as float32 numpy array (or None)."""
    level = pyqtSignal(float)
    state = pyqtSignal(str)
    finished = pyqtSignal(object)

    def __init__(self):
        super().__init__()
        self.proc: subprocess.Popen | None = None
        self._stop = threading.Event()

    def start(self):
        self._stop.clear()
        threading.Thread(target=self._run, daemon=True).start()

    def stop(self):
        """Finish now and transcribe what was said so far."""
        self._stop.set()

    def cancel(self):
        self._cancel = True
        self._stop.set()

    def _run(self):
        import numpy as np
        self._cancel = False
        try:
            # WAYDIVE_MIC: a PipeWire source name, or "<sink>.monitor" to hear what a sink plays; else the default mic
            if MIC.endswith(".monitor"):
                target = ["--target", MIC.removesuffix(".monitor"), "-P", "{ stream.capture.sink = true }"]
            else:
                target = ["--target", MIC] if MIC else []
            self.proc = subprocess.Popen(["pw-record", *target, "--raw", "--rate", str(vc.RATE), "--channels", "1",
                                          "--format", "s16", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError as e:
            self.state.emit(f"error:pw-record: {e}")
            self.finished.emit(None)
            return
        ep = vc.Endpointer()
        buf = bytearray()
        status = "calibrating"
        try:
            while not self._stop.is_set():
                chunk = self.proc.stdout.read(vc.CHUNK_BYTES)
                if not chunk:
                    break
                buf += chunk
                db = vc.rms_db(chunk)
                self.level.emit(db)
                status = ep.feed(db)
                if status != "calibrating":
                    self.state.emit(status)
                if status in ("done", "no_speech"):
                    break
        finally:
            self.proc.terminate()
            try:
                self.proc.wait(2)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        if self._cancel or (status == "no_speech") or not (ep.started or self._stop.is_set()):
            self.finished.emit(None)
            return
        audio = np.frombuffer(bytes(buf), np.int16).astype(np.float32) / 32768.0
        self.finished.emit(audio)


class Transcriber(QObject):
    """faster-whisper, loaded on first use and unloaded when idle."""
    done = pyqtSignal(str, float, int)
    failed = pyqtSignal(str)
    loading = pyqtSignal()

    def __init__(self):
        super().__init__()
        self.model = None
        self.lock = threading.Lock()
        self.last_use = time.time()

    def preload(self):
        threading.Thread(target=self._load, daemon=True).start()

    def _load(self):
        with self.lock:
            if self.model is None:
                from faster_whisper import WhisperModel
                compute = "int8" if STT_DEVICE == "cpu" else "float16"
                kw = dict(device=STT_DEVICE, compute_type=compute, cpu_threads=min(8, os.cpu_count() or 4))
                try:  # no network once the model is in the cache
                    self.model = WhisperModel(STT_MODEL, local_files_only=True, **kw)
                except Exception:
                    self.model = WhisperModel(STT_MODEL, **kw)  # first run: download
            self.last_use = time.time()

    def unload_if_idle(self):
        with self.lock:
            if self.model is not None and time.time() - self.last_use > UNLOAD_AFTER_S:
                self.model = None

    def transcribe(self, audio, gen: int = 0):
        threading.Thread(target=self._run, args=(audio, gen), daemon=True).start()

    def _run(self, audio, gen):
        try:
            if self.model is None:
                self.loading.emit()
            self._load()
            t = time.time()
            with self.lock:
                segs, info = self.model.transcribe(audio, language=STT_LANG, beam_size=1, vad_filter=True,
                                                   condition_on_previous_text=False)
                text = " ".join(s.text.strip() for s in segs).strip()
                self.last_use = time.time()
            self.done.emit(text, time.time() - t, gen)
        except Exception as e:  # report, do not crash the window
            self.failed.emit(f"{type(e).__name__}: {e}")


# ------------------------------------------------------------------ window
class VoiceWindow(QWidget):
    tts_state = pyqtSignal(str)
    user_active = pyqtSignal()

    def __init__(self):
        super().__init__()
        self.setWindowTitle("Waydive Voice")  # the log panel; the bar is the main UI
        self.setWindowFlags(Qt.WindowType.Window | Qt.WindowType.WindowStaysOnTopHint)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.resize(460, 320)

        self.status = QLabel("Ready")
        self.status.setFont(QFont(self.font().family(), 11, QFont.Weight.Bold))
        self.meter = QProgressBar()
        self.meter.setRange(0, 60)
        self.meter.setTextVisible(False)
        self.meter.setMaximumHeight(6)
        self.heard = QLabel("")
        self.heard.setWordWrap(True)
        self.heard.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        self.log = QPlainTextEdit()
        self.log.setReadOnly(True)
        self.log.setMaximumBlockCount(500)
        self.entry = QLineEdit()
        self.entry.setPlaceholderText("or type a command and press Enter")
        self.talk = QPushButton("Talk")
        self.stop_btn = QPushButton("Stop")
        self.stop_btn.setEnabled(False)

        top = QHBoxLayout()
        top.addWidget(self.status, 1)
        row = QHBoxLayout()
        row.addWidget(self.entry, 1)
        row.addWidget(self.talk)
        row.addWidget(self.stop_btn)
        lay = QVBoxLayout(self)
        lay.addLayout(top)
        lay.addWidget(self.meter)
        lay.addWidget(self.heard)
        lay.addWidget(self.log, 1)
        lay.addLayout(row)

        self.talk.clicked.connect(self.listen)
        self.stop_btn.clicked.connect(self.stop_all)
        self.entry.returnPressed.connect(lambda: self.run_agent(self.entry.text().strip()))
        QShortcut(QKeySequence("Escape"), self, activated=self.stop_all)

        self.rec = Recorder()
        self.rec.level.connect(self.on_level)
        self.rec.state.connect(self.on_rec_state)
        self.rec.finished.connect(self.on_audio)
        self.stt = Transcriber()
        self.stt.done.connect(self.on_text)
        self.stt.failed.connect(lambda e: self.fail("Transcription failed: " + e))
        self.stt.loading.connect(lambda: self.set_status("Loading the speech model…"))

        self.proc: QProcess | None = None
        self.out_buf = b""
        self.session: str | None = None
        self.last_done = 0.0
        self.listening = False
        self.transcribing = False
        self.gen = 0                    # bumped by Stop: late results of an old run are dropped
        self.stopped = False
        self.saw_auth_problem = False
        self.last_foreign = ""          # KWin id of the last window that was not ours
        self.t0 = 0.0

        STATE.mkdir(parents=True, exist_ok=True)
        self.mcp_file = STATE / "mcp.json"
        shell = [sys.executable, str(Path(__file__).resolve().parent / "shell_mcp.py")]
        self.mcp_file.write_text(json.dumps(vc.mcp_config(WAYDIVE_BIN, DRY, str(PRESENCE_SOCK), shell)),
                                 encoding="utf-8")
        self.answer = ""
        self.steps = 0
        self.t_task = time.time()
        self.paused = False
        self.pending: list[QLocalSocket] = []   # waydive actions waiting for "go"
        self.muted = os.environ.get("WAYDIVE_VOICE_MUTE") == "1"
        self.setup_bar()
        self.setup_cursor()
        self.speaker = Speaker(on_state=lambda st: self.tts_state.emit(st))
        self.tts_state.connect(self.on_tts_state)
        self.user_active.connect(self.on_user_active)
        self.watch = InputWatch(on_active=lambda: self.user_active.emit())
        self.hide_timer = QTimer(self, singleShot=True, interval=HIDE_AFTER_S * 1000, timeout=self.maybe_hide_bar)
        self.ring_timer = QTimer(self, interval=33, timeout=self.ring_tick)

        self.poll = QTimer(self, interval=700, timeout=self.track_foreign)
        self.poll.start()
        QTimer(self, interval=60_000, timeout=self.stt.unload_if_idle).start()
        self.stt.preload()
        problems = []
        if not Path(WAYDIVE_BIN).exists():
            problems.append(f"missing {WAYDIVE_BIN} (run voice/install.sh)")
        if not Path(claude_bin()).exists() and not shutil.which("claude"):
            problems.append("missing the claude command (Claude Code CLI)")
        for p in problems:
            self.add("error", p)
        if DRY:
            self.add("info", "Dry run: the tools see the desktop but change nothing.")
        if self.watch.error:
            self.add("info", f"Input devices: {self.watch.error} (no pause when you move the mouse)")

    # ------------------------------------------------------------ bar
    def setup_bar(self):
        self.bar = skin.TopBar()
        self.bar.setWindowTitle("Waydive bar")
        self.bar.muted = self.muted
        self.bar_layer = layer_shell.make_layer(self.bar, layer=layer_shell.LAYER_TOP, anchors=layer_shell.ANCHOR_TOP,
                                                keyboard=layer_shell.KEYBOARD_NONE, margins=(0, 12 - skin.TopBar.ST, 0, 0),
                                                screen=ui_screens()[0] if UI_SCREEN else None)
        if not self.bar_layer:  # X11/offscreen: an ordinary frameless always-on-top window
            self.bar.setWindowFlags(Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint
                                    | Qt.WindowType.Tool)
            self.bar.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
            scr = ui_screens()[0].geometry()
            self.bar.move(scr.x() + (scr.width() - self.bar.width()) // 2, scr.y() + 10)
        self.bar.mic.connect(self.on_mic)
        self.bar.mute.connect(self.on_mute)
        self.bar.stop.connect(self.stop_all)
        self.bar.cancel.connect(self.stop_all)
        self.bar.resume.connect(self.resume)
        self.bar.panel.connect(lambda: self.hide() if self.isVisible() else self.show())

    def bar_state(self, state: str, text: str | None = None, suffix: str = ""):
        self.bar.set_state(state, text, suffix)
        if not self.bar.isVisible():
            self.bar.show()
        self.hide_timer.stop()
        if state in ("idle", "done"):   # an error stays until the user sees it (click or next command)
            self.hide_timer.start()

    def step_suffix(self) -> str:
        return f"Step {self.steps}" if self.steps else ""

    def maybe_hide_bar(self):
        if self.proc is None and not self.listening and not self.transcribing and not self.isVisible():
            self.bar.hide()

    def on_mic(self):
        if self.listening:
            self.rec.stop()
        elif self.proc is None and not self.transcribing:
            self.listen()

    def on_mute(self):
        self.muted = not self.muted
        self.bar.muted = self.muted
        self.bar.update()
        if self.muted:
            self.speaker.stop()

    def ring_tick(self):
        """Speaker ring follows the loudness of the answer being read (attack fast, release slow)."""
        v = self.speaker.level()
        k = 0.55 if v > self.bar.level else 0.18
        self.bar.level += (v - self.bar.level) * k
        self.bar.update()

    def on_tts_state(self, st: str):
        if st == "speaking":
            self.ring_timer.start()
        else:
            self.ring_timer.stop()
            self.bar.level = 0.0
        if st == "speaking" and self.proc is None:
            self.bar_state("speaking", self.answer)
        elif st == "done" and self.proc is None and not self.listening:
            self.bar_state("done", self.answer)

    # --------------------------------------------------------- cursor
    def setup_cursor(self):
        self.driver = skin.CursorDriver()
        self.driver.idle.connect(self.maybe_hide_overlays)
        self.overlays = []
        if CURSOR:
            for scr in ui_screens():
                g = scr.geometry()
                o = skin.CursorOverlay(self.driver, (g.x(), g.y()))
                if not layer_shell.make_layer(o, layer=layer_shell.LAYER_OVERLAY, anchors=15, zone=-1, screen=scr):
                    o.setGeometry(g)
                self.overlays.append(o)
        self.presence = QLocalServer(self)
        QLocalServer.removeServer(str(PRESENCE_SOCK))
        # always: without the cursor too, every action and command waits while the user has the mouse
        if not self.presence.listen(str(PRESENCE_SOCK)):
            self.add("error", f"presence socket: {self.presence.errorString()}")
        self.presence.newConnection.connect(self.on_presence_conn)

    def show_overlays(self):
        for o in self.overlays:
            if not o.isVisible():
                o.show()

    def maybe_hide_overlays(self):
        if self.proc is None:
            for o in self.overlays:
                o.hide()

    def on_presence_conn(self):
        while (c := self.presence.nextPendingConnection()) is not None:
            c.readyRead.connect(lambda c=c: self.on_presence_line(c))

    def on_presence_line(self, c: QLocalSocket):
        if not c.canReadLine():
            return
        try:
            req = json.loads(bytes(c.readLine()).decode())
        except (json.JSONDecodeError, UnicodeDecodeError):
            self.reply(c, "cancel unreadable request")
            return
        if self.proc is None or self.stopped:  # stopped meanwhile
            self.reply(c, "cancel the user stopped the task")
            return
        kind, x, y = req.get("kind", ""), req.get("x"), req.get("y")
        if req.get("desc"):
            self.bar_state("paused" if self.paused else "working", str(req["desc"]), self.step_suffix())
        if x is None or y is None or not self.overlays:
            self.go_when_free(c)
            return
        self.show_overlays()
        if not self.driver.placed:
            p = pointer_position()
            self.driver.place(*(p or (x, y)))
        if kind == "click":
            # the click waits for the cursor to land (0.3–1.2 s): you see where it clicks
            self.driver.fly(x, y, click=True, on_arrive=lambda: self.go_when_free(c))
        else:
            # typing, keys, scrolling: the cursor goes there, the action does not wait
            self.driver.fly(x, y, click=False)
            self.go_when_free(c)

    def go_when_free(self, c: QLocalSocket):
        if self.proc is None or self.stopped:
            self.reply(c, "cancel the user stopped the task")
        elif self.paused:
            self.pending.append(c)
        else:
            self.reply(c, "go")

    @staticmethod
    def reply(c: QLocalSocket, answer: str):
        log_file(f"presence: {answer[:60]}")
        if c.state() == QLocalSocket.LocalSocketState.ConnectedState:
            c.write((answer + "\n").encode())
            c.flush()
            c.disconnectFromServer()

    def release_pending(self, answer: str):
        pend, self.pending = self.pending, []
        for c in pend:
            self.reply(c, answer)

    # ---------------------------------------------------- user priority
    def on_user_active(self):
        if self.proc is None or self.paused:
            return
        self.paused = True
        self.add("info", "Paused: you took the mouse or keyboard.")
        self.watch.armed = False
        self.driver.set_paused(True)
        self.bar_state("paused", "")

    def resume(self):
        if not self.paused:
            return
        self.paused = False
        self.add("info", "Continuing.")
        self.driver.set_paused(False)
        self.watch.quiet(1.2)  # the click on Continue itself is not "taking the mouse"
        self.watch.armed = self.proc is not None
        self.bar_state("working", "Continuing…", self.step_suffix())
        # the user had the desktop meanwhile: an action prepared before may now
        # hit another window or place. Not done; the model looks again.
        self.release_pending("cancel paused while the user used the computer; the screen may have changed: "
                             "observe again, then do the step again")

    # ---------------------------------------------------------------- ui
    def set_status(self, s: str):
        self.status.setText(s)

    def add(self, kind: str, text: str):
        colors = {"tool": "#5b8def", "result": "#888888", "error": "#e05252", "say": None,
                  "done": "#3aa55d", "info": "#888888", "you": None}
        fmt = QTextCharFormat()
        if colors.get(kind):
            fmt.setForeground(QColor(colors[kind]))
        if kind in ("say", "you"):
            fmt.setFontWeight(QFont.Weight.Bold)
        cur = self.log.textCursor()
        cur.movePosition(cur.MoveOperation.End)
        if not self.log.document().isEmpty():
            cur.insertBlock()
        cur.insertText(text, fmt)
        self.log.setTextCursor(cur)
        self.log.ensureCursorVisible()
        log_file(f"{kind}: {text}")

    def fail(self, msg: str):
        self.add("error", msg)
        self.set_status("Ready")
        self.bar_state("error", msg)
        self.busy(False)

    def busy(self, on: bool):
        self.stop_btn.setEnabled(on)
        self.talk.setEnabled(not on)
        self.entry.setEnabled(not on)

    def track_foreign(self):
        wid, cls = active_window()
        if wid and cls and cls != APP_ID and "waydive" not in cls.lower():
            self.last_foreign = wid

    # ------------------------------------------------------------ listen
    def listen(self):
        if self.listening or self.proc is not None:
            return
        self.listening = True
        self.busy(True)
        self.heard.setText("")
        self.set_status("Listening… (speak; a pause ends it)")
        self.speaker.stop()
        self.bar_state("listening", "")
        self.rec.start()

    def on_level(self, db: float):
        self.meter.setValue(int(max(0, db + 60)))
        self.bar.level = max(0.0, min(1.0, (db + 55) / 40))
        self.bar.update()

    def on_rec_state(self, s: str):
        if s != getattr(self, "_rec_last", ""):
            self._rec_last = s
            log_file(f"listen: {s}")
        if s == "speaking":
            self.set_status("Listening… you are speaking")
        elif s.startswith("error:"):
            self.add("error", s[6:])

    def on_audio(self, audio):
        self.listening = False
        self.meter.setValue(0)
        if self.proc is not None:   # a typed command took over while the mic was open
            return
        if audio is None:
            log_file("listen: nothing heard")
            if not self.status.text().startswith("Stopped"):
                self.set_status("Nothing heard")
                self.bar_state("idle", "Nothing heard. What should I do?")
            self.busy(False)
            return
        self.set_status("Transcribing…")
        self.bar_state("transcribing", "")
        self.transcribing = True
        self.stt.transcribe(audio, self.gen)

    def on_text(self, text: str, secs: float, gen: int):
        self.transcribing = False
        if gen != self.gen:      # Stop was pressed while transcribing
            self.busy(False)
            return
        if not text:
            self.fail("Nothing was understood.")
            return
        self.add("info", f"transcribed in {secs:.1f} s")
        self.run_agent(text)

    # ------------------------------------------------------------- agent
    def run_agent(self, text: str):
        if not text:
            return
        if self.proc is not None or self.transcribing:
            # one task at a time; say so instead of dropping the command silently
            self.add("error", f"Busy with the last task, not started: {text}")
            if not self.paused:   # paused: keep Cancel / Continue on the bar
                self.bar_state("working" if self.proc is not None else "transcribing",
                               "Still on the last task. Press Stop first.", self.step_suffix())
            return
        if self.listening:          # a typed command wins over the open microphone
            self.listening = False
            self.rec.cancel()
        self.entry.clear()
        self.heard.setText("“" + text + "”")
        self.add("you", text)
        self.answer = ""
        self.paused = False
        self.driver.placed = False
        self.steps = 0
        self.t_task = time.time()
        self.bar_state("transcribing", "")   # "Thinking…" until the first step
        # the tools act on the active window: give the focus back to the
        # window the user was in if ours took it (button click, typing)
        _, cls = active_window()
        if cls == APP_ID and self.last_foreign:
            activate(self.last_foreign)
            time.sleep(0.3)
        resume = self.session if self.session and time.time() - self.last_done < RESUME_WITHIN_S else None
        p = QProcess(self)
        env = QProcessEnvironment()
        for k, v in vc.child_env(dict(os.environ)).items():
            env.insert(k, v)
        p.setProcessEnvironment(env)
        p.setWorkingDirectory(str(STATE))
        p.readyReadStandardOutput.connect(self.on_stdout)
        p.readyReadStandardError.connect(lambda: log_file("stderr: " + bytes(p.readAllStandardError()).decode(errors="replace").strip()))
        p.finished.connect(self.on_finished)
        p.errorOccurred.connect(self.on_proc_error)
        self.proc = p
        self.out_buf = b""
        self.saw_auth_problem = False
        self.stopped = False
        self.t0 = time.time()
        self.busy(True)
        self.set_status("Working…" + (" (continuing the conversation)" if resume else ""))
        self.watch.quiet(0.8)
        self.watch.armed = True
        p.start(claude_bin(), vc.claude_args(text, str(self.mcp_file), resume))
        p.closeWriteChannel()

    def on_stdout(self):
        self.out_buf += bytes(self.proc.readAllStandardOutput())
        *lines, self.out_buf = self.out_buf.split(b"\n")
        for raw in lines:
            if not raw.strip():
                continue
            try:
                o = json.loads(raw)
            except json.JSONDecodeError:
                continue
            if o.get("session_id"):
                self.session = o["session_id"]
            if vc.auth_problem(o):
                self.saw_auth_problem = True
            for line in vc.describe_event(o):
                if self.stopped and line.kind in ("error", "result"):
                    continue   # the tool cut off by Stop reports "Connection closed": not news
                if line.kind == "say":
                    self.set_status(line.text[:80])
                    self.answer = line.text
                elif line.kind == "tool" and not self.paused:
                    self.steps += 1
                    self.bar_state("working", line.text.removeprefix("→ "), self.step_suffix())
                self.add(line.kind, line.text)

    def on_proc_error(self, err):
        # FailedToStart gives no finished signal: without this the window stays busy
        if err == QProcess.ProcessError.FailedToStart:
            self.proc = None
            self.fail(f"cannot start claude ({claude_bin()}): is Claude Code CLI installed?")

    def on_finished(self, code, _status):
        self.proc = None
        self.last_done = time.time()
        self.watch.armed = False
        self.paused = False
        self.driver.set_paused(False)
        self.release_pending("cancel the task ended")
        if not self.driver.busy():
            self.maybe_hide_overlays()
        if self.saw_auth_problem:
            self.add("error", vc.AUTH_HINT)
            self.session = None
        elif self.stopped:
            self.session = None  # after Stop the next command starts afresh
        elif code not in (0, None):
            self.add("error", f"claude ended with code {code} (details in {STATE / 'log.txt'})")
        if self.status.text().startswith("Working"):
            self.set_status("Ready")
        if self.saw_auth_problem:
            self.bar_state("error", vc.AUTH_HINT)
        elif self.stopped:
            self.bar_state("idle", "Stopped. What should I do?")
        elif code not in (0, None):
            self.bar_state("error", "Something went wrong. Click the bar for details.")
        else:
            self.bar_state("done", self.answer or "Done", f"{time.time() - self.t_task:.1f} s")
            if self.answer and not self.muted:
                self.speaker.say(self.answer)
        self.busy(False)

    # -------------------------------------------------------------- stop
    def stop_all(self):
        self.gen += 1
        self.speaker.stop()
        self.watch.armed = False
        self.paused = False
        self.driver.set_paused(False)
        self.release_pending("cancel the user stopped the task")
        if self.listening:
            self.rec.cancel()
        if self.transcribing:
            self.transcribing = False
            self.add("error", "Stopped.")
            self.busy(False)
        if self.proc is not None:
            self.stopped = True
            self.add("error", "Stopped.")
            self.proc.terminate()
            QTimer.singleShot(2000, lambda p=self.proc: p and p.state() != QProcess.ProcessState.NotRunning and p.kill())
        self.set_status("Stopped")
        self.bar_state("idle", "Stopped. What should I do?")

    def toggle(self):
        """KDE shortcut: listen; while listening finish now; while working stop."""
        if self.proc is not None or self.transcribing:
            self.stop_all()
        elif self.listening:
            self.rec.stop()
        else:
            self.listen()

    def command(self, cmd: str):
        if cmd == "toggle":
            self.toggle()
        elif cmd == "stop":
            self.stop_all()
        elif cmd == "quit":
            self.stop_all()
            QApplication.quit()
        elif cmd == "show":
            self.listen()
        elif cmd == "panel":
            self.show()
        elif cmd == "pause":
            self.on_user_active()
        elif cmd == "resume":
            self.resume()
        elif cmd.startswith("say:"):
            self.run_agent(cmd[4:].strip())
        elif cmd.startswith("wav:"):
            try:
                audio = load_wav(cmd[4:].strip())
            except Exception as e:
                self.fail(f"WAV: {e}")
                return
            self.busy(True)
            self.on_audio(audio)


def load_wav(path: str):
    """16-bit PCM WAV -> float32 mono 16 kHz."""
    import wave
    import numpy as np
    with wave.open(path) as w:
        if w.getsampwidth() != 2:
            raise ValueError("only 16-bit PCM WAV")
        a = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768.0
        if w.getnchannels() > 1:
            a = a.reshape(-1, w.getnchannels()).mean(axis=1)
        rate = w.getframerate()
    if rate != vc.RATE:
        a = np.interp(np.arange(0, len(a), rate / vc.RATE), np.arange(len(a)), a).astype(np.float32)
    return a


def send(cmd: str) -> bool:
    s = QLocalSocket()
    s.connectToServer(SOCKET)
    if not s.waitForConnected(500):
        return False
    s.write(cmd.encode())
    s.flush()
    s.waitForBytesWritten(500)
    s.disconnectFromServer()
    return True


def main():
    args = sys.argv[1:]
    known = {"--toggle", "--stop", "--quit", "--panel", "--pause", "--resume", "--say", "--wav"}
    if args and (args[0] in ("-h", "--help") or args[0] not in known):
        print(__doc__.split("\n\n")[0] if args[0] in ("-h", "--help") else f"unknown option {args[0]}", file=sys.stderr)
        print("usage: waydive-voice [--toggle|--stop|--quit|--panel|--pause|--resume|--say TEXT|--wav FILE]",
              file=sys.stderr)
        sys.exit(0 if args[0] in ("-h", "--help") else 2)
    cmd = {"--toggle": "toggle", "--stop": "stop", "--quit": "quit", "--panel": "panel",
           "--pause": "pause", "--resume": "resume"}.get(args[0] if args else "", "show")
    if args[:1] == ["--say"] and len(args) > 1:
        cmd = "say:" + " ".join(args[1:])
    elif args[:1] == ["--wav"] and len(args) > 1:
        cmd = "wav:" + str(Path(args[1]).resolve())
    app = QApplication(sys.argv)
    app.setApplicationName("Waydive Voice")
    app.setDesktopFileName(APP_ID)
    if send(cmd):  # already running
        return 0
    if cmd in ("stop", "quit"):
        return 0
    first = cmd if cmd.startswith(("say:", "wav:")) else None
    QLocalServer.removeServer(SOCKET)
    server = QLocalServer()
    server.listen(SOCKET)
    # Apps only join the accessibility tree if it is on when they start (GTK) or
    # while they run (Qt); waydive reads windows through it. Keep it on while the
    # voice bar runs and give it back as it was.
    os.environ.pop("NO_AT_BRIDGE", None)
    a11y_before = vc.a11y_enabled()
    if a11y_before is False and vc.set_a11y(True):
        log_file("accessibility: switched on for this session (was off)")
        app.aboutToQuit.connect(lambda: vc.set_a11y(False))
    # Ctrl+C, `kill` or logout: quit through Qt so aboutToQuit runs (a11y back, socket closed)
    import signal
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, lambda *_: app.quit())
    tick = QTimer()          # lets Python see the signal while Qt's loop runs
    tick.timeout.connect(lambda: None)
    tick.start(250)
    w = VoiceWindow()
    if "--panel" in args:
        w.show()

    def on_conn():
        c = server.nextPendingConnection()
        c.waitForReadyRead(500)
        w.command(bytes(c.readAll()).decode().strip())
        c.disconnectFromServer()

    server.newConnection.connect(on_conn)
    w.bar_state("idle", "")
    if first:
        QTimer.singleShot(300, lambda: w.command(first))
    elif cmd == "toggle" or os.environ.get("WAYDIVE_VOICE_NO_LISTEN") != "1":
        QTimer.singleShot(300, w.listen)
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
