#!/usr/bin/env python3
"""Waydive hlas: a small window you talk to; Claude Haiku drives the KDE
desktop through the waydive MCP server.

    waydive-voice            open the window (or show it) and listen
    waydive-voice --toggle   for a KDE shortcut: listen / finish listening /
                             stop the running task
    waydive-voice --stop     stop listening and the running task
    waydive-voice --quit
    waydive-voice --say "otevři Stažené"   send a typed command (tests, scripts)
    waydive-voice --wav file.wav           transcribe a recording instead of the mic

Speech: PipeWire (`pw-record`) -> faster-whisper on this machine (nothing
leaves the computer). The transcript goes to `claude -p` with the model
claude-haiku-5-5, the user's own Claude login, only the waydive tools
(`--tools ""`, `--strict-mcp-config`) and a short Czech system prompt.
Env: WAYDIVE_BIN, WAYDIVE_STT_MODEL (large-v3-turbo), WAYDIVE_STT_DEVICE
(cpu), WAYDIVE_VOICE_MODEL, WAYDIVE_DRY_RUN=1 (tools see but change nothing).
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

os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
ROOT = Path(__file__).resolve().parent.parent
APP_ID = "waydive-voice"
SOCKET = f"waydive-voice-{os.getuid()}"
STATE = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "waydive-voice"
WAYDIVE_BIN = os.environ.get("WAYDIVE_BIN") or str(ROOT / "rust/target/release/waydive")
STT_MODEL = os.environ.get("WAYDIVE_STT_MODEL", "large-v3-turbo")
STT_DEVICE = os.environ.get("WAYDIVE_STT_DEVICE", "cpu")
DRY = os.environ.get("WAYDIVE_DRY_RUN") == "1"
RESUME_WITHIN_S = 300      # a new command within 5 min continues the conversation
UNLOAD_AFTER_S = 600       # free the speech model's ~2 GB RAM after 10 idle minutes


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
            self.proc = subprocess.Popen(["pw-record", "--raw", "--rate", str(vc.RATE), "--channels", "1",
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
                segs, info = self.model.transcribe(audio, language="cs", beam_size=1, vad_filter=True,
                                                   condition_on_previous_text=False)
                text = " ".join(s.text.strip() for s in segs).strip()
                self.last_use = time.time()
            self.done.emit(text, time.time() - t, gen)
        except Exception as e:  # report, do not crash the window
            self.failed.emit(f"{type(e).__name__}: {e}")


# ------------------------------------------------------------------ window
class VoiceWindow(QWidget):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("Waydive hlas")
        self.setWindowFlags(Qt.WindowType.Window | Qt.WindowType.WindowStaysOnTopHint)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.resize(460, 320)

        self.status = QLabel("Připraveno")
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
        self.entry.setPlaceholderText("nebo napiš pokyn a Enter")
        self.talk = QPushButton("Mluv")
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
        self.rec.level.connect(lambda db: self.meter.setValue(int(max(0, db + 60))))
        self.rec.state.connect(self.on_rec_state)
        self.rec.finished.connect(self.on_audio)
        self.stt = Transcriber()
        self.stt.done.connect(self.on_text)
        self.stt.failed.connect(lambda e: self.fail("Přepis selhal: " + e))
        self.stt.loading.connect(lambda: self.set_status("Načítám model řeči…"))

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
        self.mcp_file.write_text(json.dumps(vc.mcp_config(WAYDIVE_BIN, DRY)), encoding="utf-8")

        self.poll = QTimer(self, interval=700, timeout=self.track_foreign)
        self.poll.start()
        QTimer(self, interval=60_000, timeout=self.stt.unload_if_idle).start()
        self.stt.preload()
        problems = []
        if not Path(WAYDIVE_BIN).exists():
            problems.append(f"chybí {WAYDIVE_BIN} (cargo build --release v rust/)")
        if not Path(claude_bin()).exists() and not shutil.which("claude"):
            problems.append("chybí příkaz claude (Claude Code CLI)")
        for p in problems:
            self.add("error", p)
        if DRY:
            self.add("info", "Zkušební režim: nástroje vidí plochu, ale nic nemění.")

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
        self.set_status("Připraveno")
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
        self.set_status("Poslouchám… (mluv, ticho = konec)")
        self.rec.start()

    def on_rec_state(self, s: str):
        if s == "speaking":
            self.set_status("Poslouchám… mluvíš")
        elif s.startswith("error:"):
            self.add("error", s[6:])

    def on_audio(self, audio):
        self.listening = False
        self.meter.setValue(0)
        if audio is None:
            if not self.status.text().startswith("Zastaveno"):
                self.set_status("Nic jsem neslyšel")
            self.busy(False)
            return
        self.set_status("Přepisuji…")
        self.transcribing = True
        self.stt.transcribe(audio, self.gen)

    def on_text(self, text: str, secs: float, gen: int):
        self.transcribing = False
        if gen != self.gen:      # Stop was pressed while transcribing
            self.busy(False)
            return
        if not text:
            self.fail("Přepis je prázdný.")
            return
        self.add("info", f"přepis {secs:.1f} s")
        self.run_agent(text)

    # ------------------------------------------------------------- agent
    def run_agent(self, text: str):
        if not text or self.proc is not None:
            return
        self.entry.clear()
        self.heard.setText("„" + text + "“")
        self.add("you", text)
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
        self.set_status("Pracuji…" + (" (navazuji)" if resume else ""))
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
                if line.kind == "say":
                    self.set_status(line.text[:80])
                self.add(line.kind, line.text)

    def on_proc_error(self, err):
        # FailedToStart gives no finished signal: without this the window stays busy
        if err == QProcess.ProcessError.FailedToStart:
            self.proc = None
            self.fail(f"claude nejde spustit ({claude_bin()}): je Claude Code CLI nainstalované?")

    def on_finished(self, code, _status):
        self.proc = None
        self.last_done = time.time()
        if self.saw_auth_problem:
            self.add("error", vc.AUTH_HINT)
            self.session = None
        elif self.stopped:
            self.session = None  # after Stop the next command starts afresh
        elif code not in (0, None):
            self.add("error", f"claude skončil s kódem {code} (podrobnosti v {STATE / 'log.txt'})")
        if self.status.text().startswith("Pracuji"):
            self.set_status("Připraveno")
        self.busy(False)

    # -------------------------------------------------------------- stop
    def stop_all(self):
        self.gen += 1
        if self.listening:
            self.rec.cancel()
        if self.transcribing:
            self.transcribing = False
            self.add("error", "Zastaveno.")
            self.busy(False)
        if self.proc is not None:
            self.stopped = True
            self.add("error", "Zastaveno.")
            self.proc.terminate()
            QTimer.singleShot(2000, lambda p=self.proc: p and p.state() != QProcess.ProcessState.NotRunning and p.kill())
        self.set_status("Zastaveno")

    def toggle(self):
        """KDE shortcut: listen; while listening finish now; while working stop."""
        if self.proc is not None or self.transcribing:
            self.stop_all()
        elif self.listening:
            self.rec.stop()
        else:
            if not self.isVisible():
                self.show()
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
            self.show()
            self.listen()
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
    cmd = {"--toggle": "toggle", "--stop": "stop", "--quit": "quit"}.get(args[0] if args else "", "show")
    if args[:1] == ["--say"] and len(args) > 1:
        cmd = "say:" + " ".join(args[1:])
    elif args[:1] == ["--wav"] and len(args) > 1:
        cmd = "wav:" + str(Path(args[1]).resolve())
    app = QApplication(sys.argv)
    app.setApplicationName("Waydive hlas")
    app.setDesktopFileName(APP_ID)
    if send(cmd):  # already running
        return 0
    if cmd in ("stop", "quit"):
        return 0
    first = cmd if cmd.startswith(("say:", "wav:")) else None
    QLocalServer.removeServer(SOCKET)
    server = QLocalServer()
    server.listen(SOCKET)
    w = VoiceWindow()

    def on_conn():
        c = server.nextPendingConnection()
        c.waitForReadyRead(500)
        w.command(bytes(c.readAll()).decode().strip())
        c.disconnectFromServer()

    server.newConnection.connect(on_conn)
    w.show()
    if first:
        QTimer.singleShot(300, lambda: w.command(first))
    elif cmd == "toggle" or os.environ.get("WAYDIVE_VOICE_NO_LISTEN") != "1":
        QTimer.singleShot(300, w.listen)
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
