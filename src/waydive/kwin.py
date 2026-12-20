"""Window and pointer queries through KWin (via ``kdotool``).

``kdotool`` talks to KWin's scripting interface, which is the only reliable
source on Plasma Wayland for global window positions and the pointer
location. Every command is read-only except ``activate``.
"""

from __future__ import annotations

import re
import subprocess
from dataclasses import dataclass
from typing import Callable, Sequence

from .geometry import Rect

Runner = Callable[[Sequence[str]], str]


def run(cmd: Sequence[str], timeout: float = 5.0) -> str:
    proc = subprocess.run(list(cmd), capture_output=True, text=True, timeout=timeout)
    if proc.returncode != 0:
        raise RuntimeError(f"{cmd[0]} failed: {proc.stderr.strip()[:200]}")
    return proc.stdout


@dataclass(frozen=True)
class WindowInfo:
    id: str
    title: str
    wm_class: str
    pid: int
    frame: Rect


_POS = re.compile(r"Position:\s*(-?[\d.]+),(-?[\d.]+)")
_GEO = re.compile(r"Geometry:\s*([\d.]+)x([\d.]+)")
_MOUSE = re.compile(r"x:(-?\d+)\s+y:(-?\d+)")


def parse_geometry(text: str) -> Rect:
    p, g = _POS.search(text), _GEO.search(text)
    if not p or not g:
        raise ValueError(f"unexpected kdotool geometry output: {text!r}")
    return Rect(float(p[1]), float(p[2]), float(g[1]), float(g[2]))


def parse_mouse(text: str) -> tuple[int, int]:
    m = _MOUSE.search(text)
    if not m:
        raise ValueError(f"unexpected kdotool mouse output: {text!r}")
    return int(m[1]), int(m[2])


class KWin:
    def __init__(self, runner: Runner = run):
        self._run = runner

    def active_window(self) -> WindowInfo:
        wid = self._run(["kdotool", "getactivewindow"]).strip()
        return self.window(wid)

    def window(self, wid: str) -> WindowInfo:
        title = self._run(["kdotool", "getwindowname", wid]).strip()
        wm_class = self._run(["kdotool", "getwindowclassname", wid]).strip()
        pid_s = self._run(["kdotool", "getwindowpid", wid]).strip()
        frame = parse_geometry(self._run(["kdotool", "getwindowgeometry", wid]))
        return WindowInfo(wid, title, wm_class, int(pid_s or 0), frame)

    def find(self, pattern: str, *, by: str = "class") -> list[str]:
        flag = {"class": "--class", "name": "--name"}[by]
        out = self._run(["kdotool", "search", flag, pattern])
        return [line.strip() for line in out.splitlines() if line.strip()]

    def activate(self, wid: str) -> None:
        self._run(["kdotool", "windowactivate", wid])

    def close(self, wid: str) -> None:
        self._run(["kdotool", "windowclose", wid])

    def pointer(self) -> tuple[int, int]:
        return parse_mouse(self._run(["kdotool", "getmouselocation"]))
