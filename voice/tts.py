"""Speak the agent's answer on this machine: piper (English voice
en_US-lessac-high) -> pw-play. Nothing leaves the computer. Without piper
or the voice file the window simply stays silent (and says so once).

The voice is downloaded by install.sh into ~/.local/share/waydive-voice/piper.
"""
from __future__ import annotations

import os
import re
import subprocess
import threading
import time
from pathlib import Path

VOICE = os.environ.get("WAYDIVE_TTS_VOICE", "en_US-lessac-high")
SPEAKER = os.environ.get("WAYDIVE_SPEAKER", "")
VOICE_DIR = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "waydive-voice/piper"


def clean_for_speech(text: str) -> str:
    """Drop markdown, paths' slashes and arrows that read badly aloud."""
    t = re.sub(r"`([^`]*)`", r"\1", text)
    t = re.sub(r"[*_#>→•]+", " ", t)
    t = re.sub(r"https?://\S+", "a link", t)
    t = re.sub(r"\s+", " ", t).strip()
    return t[:400]


def envelope(data: bytes, rate: int) -> list[float]:
    """RMS of each 20 ms block of s16 mono audio, mapped from -50..-10 dBFS to 0..1."""
    import array
    import math
    a = array.array("h")
    a.frombytes(data[: len(data) // 2 * 2])
    n = max(1, rate // 50)
    out = []
    for i in range(0, len(a), n):
        blk = a[i:i + n]
        rms = math.sqrt(sum(x * x for x in blk) / len(blk)) / 32768 if blk else 0.0
        db = 20 * math.log10(rms) if rms > 0 else -100.0
        out.append(max(0.0, min(1.0, (db + 50) / 40)))
    return out


class Speaker:
    def __init__(self, on_state=None):
        self.on_state = on_state or (lambda s: None)
        self.voice = None
        self.problem = ""
        self.play: subprocess.Popen | None = None
        self._gen = 0
        self._lock = threading.Lock()
        self.env: list[float] = []      # loudness 0..1 per 20 ms of the answer being played
        self.t_play: float | None = None

    def model_path(self) -> Path:
        return VOICE_DIR / f"{VOICE}.onnx"

    def ready(self) -> bool:
        return self._load() is not None

    def _load(self):
        if self.voice is None and not self.problem:
            try:
                try:
                    from piper_tts import PiperVoice  # type: ignore
                except ImportError:
                    from piper import PiperVoice  # type: ignore
            except ImportError:
                self.problem = "piper is not installed (voice/install.sh)"
                return None
            if not self.model_path().exists():
                self.problem = f"missing voice {self.model_path()} (voice/install.sh)"
                return None
            try:
                self.voice = PiperVoice.load(str(self.model_path()))
            except Exception as e:  # report, do not crash
                self.problem = f"piper: {e}"
        return self.voice

    def say(self, text: str):
        self.stop()
        text = clean_for_speech(text)
        if not text:
            return
        self._gen += 1
        threading.Thread(target=self._run, args=(text, self._gen), daemon=True).start()

    def _chunks(self, voice, text):
        """(rate, bytes) chunks for piper-tts 1.3 and 1.2."""
        if hasattr(voice, "synthesize") and not hasattr(voice, "synthesize_stream_raw"):
            for c in voice.synthesize(text):
                yield c.sample_rate, c.audio_int16_bytes
        else:
            rate = voice.config.sample_rate
            for b in voice.synthesize_stream_raw(text):
                yield rate, b

    def _run(self, text: str, gen: int):
        voice = self._load()
        if voice is None:
            return
        with self._lock:
            if gen != self._gen:
                return
            self.on_state("speaking")
            try:
                for rate, data in self._chunks(voice, text):
                    if gen != self._gen:
                        break
                    env = envelope(data, rate)
                    if self.play is None:
                        self.env = []
                        self.t_play = time.monotonic()
                        target = ["--target", SPEAKER] if SPEAKER else []   # WAYDIVE_SPEAKER: a PipeWire node name
                        self.play = subprocess.Popen(["pw-play", *target, "--raw", "--rate", str(rate), "--channels", "1",
                                                      "--format", "s16", "-"], stdin=subprocess.PIPE,
                                                     stderr=subprocess.DEVNULL)
                    self.env.extend(env)
                    self.play.stdin.write(data)
                if self.play is not None:
                    self.play.stdin.close()
                    self.play.wait()
            except (OSError, BrokenPipeError, ValueError):
                pass
            finally:
                self.play = None
                self.t_play = None
                if gen == self._gen:
                    self.on_state("done")

    def level(self) -> float:
        """Loudness of what is heard right now (0..1), for the speaker ring."""
        t0 = self.t_play
        if t0 is None:
            return 0.0
        i = int((time.monotonic() - t0 - 0.08) / 0.02)   # pw-play starts ~80 ms after the first write
        env = self.env
        return env[i] if 0 <= i < len(env) else 0.0

    def stop(self):
        self._gen += 1
        p = self.play
        if p is not None:
            try:
                p.kill()
            except OSError:
                pass
