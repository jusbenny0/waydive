"""Pointer and keyboard through ``ydotool`` (uinput).

Findings on Plasma 6.8 Wayland, two outputs at 1.25 scale:

* ``ydotool mousemove --absolute`` is unusable: libinput pointer acceleration
  distorts it (targets ended up hundreds of pixels off).
* Relative moves are amplified by acceleration (about 2x for large moves),
  but a closed loop works: move, read the real position from KWin, correct.
  Measured: within 1 px in 3-4 iterations, 70-100 ms, across both outputs.
* ``ydotool type`` sends US keycodes. With a ``us,cz`` layout, anything typed
  while the Czech layout is active (and every non-ASCII character) comes out
  wrong, so non-ASCII text goes through the clipboard instead.

Negative relative moves must be passed after ``--`` (``mousemove -- -50 30``).
"""

from __future__ import annotations

import subprocess
import time
from typing import Callable, Sequence

from .kwin import KWin

Runner = Callable[[Sequence[str]], None]


def _run(cmd: Sequence[str]) -> None:
    subprocess.run(list(cmd), capture_output=True, text=True, timeout=10, check=True)


# Linux input-event-codes (subset). Names follow xdotool/pyautogui style.
KEYCODES: dict[str, int] = {
    "esc": 1, "escape": 1, "1": 2, "2": 3, "3": 4, "4": 5, "5": 6, "6": 7, "7": 8, "8": 9, "9": 10, "0": 11,
    "minus": 12, "-": 12, "equal": 13, "=": 13, "backspace": 14, "tab": 15,
    "q": 16, "w": 17, "e": 18, "r": 19, "t": 20, "y": 21, "u": 22, "i": 23, "o": 24, "p": 25,
    "bracketleft": 26, "[": 26, "bracketright": 27, "]": 27, "enter": 28, "return": 28,
    "ctrl": 29, "control": 29, "leftctrl": 29,
    "a": 30, "s": 31, "d": 32, "f": 33, "g": 34, "h": 35, "j": 36, "k": 37, "l": 38,
    "semicolon": 39, ";": 39, "apostrophe": 40, "'": 40, "grave": 41, "`": 41,
    "shift": 42, "leftshift": 42, "backslash": 43, "\\": 43,
    "z": 44, "x": 45, "c": 46, "v": 47, "b": 48, "n": 49, "m": 50,
    "comma": 51, ",": 51, "period": 52, ".": 52, "slash": 53, "/": 53, "rightshift": 54,
    "alt": 56, "leftalt": 56, "space": 57, " ": 57, "capslock": 58,
    "f1": 59, "f2": 60, "f3": 61, "f4": 62, "f5": 63, "f6": 64, "f7": 65, "f8": 66, "f9": 67, "f10": 68,
    "f11": 87, "f12": 88, "rightctrl": 97, "altgr": 100, "rightalt": 100,
    "home": 102, "up": 103, "pageup": 104, "page_up": 104, "left": 105, "right": 106, "end": 107,
    "down": 108, "pagedown": 109, "page_down": 109, "insert": 110, "delete": 111, "del": 111,
    "super": 125, "meta": 125, "win": 125, "leftmeta": 125, "menu": 127,
}

BUTTONS = {"left": 0xC0, "right": 0xC1, "middle": 0xC2}


def parse_combo(combo: str) -> list[int]:
    """``"ctrl+shift+t"`` -> keycodes in press order. Raises on unknown keys."""
    keys = [k.strip().lower() for k in combo.split("+") if k.strip()]
    if not keys:
        raise ValueError("empty key combo")
    codes = []
    for k in keys:
        if k not in KEYCODES:
            raise ValueError(f"unknown key {k!r}")
        codes.append(KEYCODES[k])
    return codes


def combo_events(combo: str) -> list[str]:
    """ydotool ``key`` arguments: press all in order, release in reverse."""
    codes = parse_combo(combo)
    return [f"{c}:1" for c in codes] + [f"{c}:0" for c in reversed(codes)]


def is_ascii_typable(text: str) -> bool:
    return all(32 <= ord(ch) < 127 or ch in "\n\t" for ch in text)


class Pointer:
    """Closed-loop pointer positioning on top of relative uinput moves."""

    def __init__(self, kwin: KWin | None = None, runner: Runner = _run,
                 *, settle: float = 0.02, max_iter: int = 15, tolerance: int = 1):
        self.kwin = kwin or KWin()
        self._run = runner
        self.settle = settle
        self.max_iter = max_iter
        self.tolerance = tolerance

    def move(self, tx: int, ty: int) -> tuple[int, int]:
        gain = 2.0  # initial guess for libinput acceleration on large moves
        x, y = self.kwin.pointer()
        for _ in range(self.max_iter):
            dx, dy = tx - x, ty - y
            if abs(dx) <= self.tolerance and abs(dy) <= self.tolerance:
                return x, y
            cx, cy = round(dx / gain), round(dy / gain)
            if cx == 0 and dx:
                cx = 1 if dx > 0 else -1
            if cy == 0 and dy:
                cy = 1 if dy > 0 else -1
            self._run(["ydotool", "mousemove", "--", str(cx), str(cy)])
            time.sleep(self.settle)
            nx, ny = self.kwin.pointer()
            commanded, actual = abs(cx) + abs(cy), abs(nx - x) + abs(ny - y)
            if commanded > 3 and actual > 0:
                gain = max(0.5, min(4.0, actual / commanded))
            x, y = nx, ny
        raise RuntimeError(f"pointer did not reach ({tx},{ty}); stuck at ({x},{y})")

    def click(self, x: int, y: int, button: str = "left", count: int = 1) -> None:
        self.move(x, y)
        args = ["ydotool", "click"]
        if count > 1:
            args += ["--repeat", str(count), "--next-delay", "60"]
        self._run(args + [hex(BUTTONS[button])])

    def scroll(self, x: int, y: int, amount: int) -> None:
        """Positive amount scrolls down (wheel notches)."""
        self.move(x, y)
        self._run(["ydotool", "mousemove", "--wheel", "--", "0", str(-amount)])


class Keyboard:
    def __init__(self, runner: Runner = _run):
        self._run = runner

    def key(self, combo: str) -> None:
        self._run(["ydotool", "key", *combo_events(combo)])

    def type_ascii(self, text: str) -> None:
        if not is_ascii_typable(text):
            raise ValueError("type_ascii only handles printable ASCII; use paste()")
        self._run(["ydotool", "type", "--key-delay", "4", "--", text])

    def paste(self, text: str, *, terminal: bool = False) -> None:
        """Put ``text`` on the clipboard, paste it, then restore the old clipboard."""
        # wl-copy forks a daemon that owns the clipboard; it must not inherit
        # our stdout/stderr or callers reading our output hang until it exits.
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        old = subprocess.run(["wl-paste", "--no-newline"], capture_output=True, timeout=5)
        subprocess.run(["wl-copy", "--", text], check=True, timeout=5, **quiet)
        time.sleep(0.05)
        self.key("ctrl+shift+v" if terminal else "ctrl+v")
        time.sleep(0.15)
        if old.returncode == 0:
            subprocess.run(["wl-copy"], input=old.stdout, timeout=5, **quiet)
        else:
            subprocess.run(["wl-copy", "--clear"], timeout=5, **quiet)
