"""Notice when the user takes the mouse or keyboard while Waydive works.

Reads /dev/input/event* (the user is in the `input` group) and only counts
events: no key codes are stored or sent anywhere. Waydive's own virtual
device is skipped by name. `Activity` is the pure decision, unit tested.
"""
from __future__ import annotations

import os
import select
import struct
import threading
import time
from pathlib import Path

EV_KEY, EV_REL, EV_ABS = 1, 2, 3
ABS_X, ABS_Y, ABS_MT_X, ABS_MT_Y = 0, 1, 53, 54
OWN_DEVICES = ("waydive virtual input",)
_EVENT = struct.Struct("llHHi")  # struct input_event on 64-bit Linux


class Activity:
    """Feed kernel events; `feed` returns True when the user is clearly
    acting: a key or button press, or the pointer moved more than a few
    pixels within half a second (a bumped table does not count)."""

    def __init__(self, rel_px: int = 30, abs_units: int = 120, window_s: float = 0.5):
        self.rel_px, self.abs_units, self.window_s = rel_px, abs_units, window_s
        self.moved = 0.0
        self.since = 0.0
        self.last_abs: dict[tuple[int, int], int] = {}
        self.quiet_until = 0.0

    def quiet(self, now: float, seconds: float):
        """Ignore everything for a moment (e.g. right after 'Continue' was clicked)."""
        self.quiet_until = now + seconds
        self.moved = 0.0

    def feed(self, dev: int, typ: int, code: int, value: int, now: float) -> bool:
        if now < self.quiet_until:
            if typ == EV_ABS:
                self.last_abs[(dev, code)] = value
            return False
        if typ == EV_KEY:
            return value == 1
        if now - self.since > self.window_s:
            self.moved, self.since = 0.0, now
        if typ == EV_REL and code in (0, 1):
            self.moved += abs(value)
            return self.moved >= self.rel_px
        if typ == EV_ABS and code in (ABS_X, ABS_Y, ABS_MT_X, ABS_MT_Y):
            prev = self.last_abs.get((dev, code))
            self.last_abs[(dev, code)] = value
            if prev is None:
                return False
            self.moved += abs(value - prev) * self.rel_px / self.abs_units
            return self.moved >= self.rel_px
        return False


def device_name(path: str) -> str:
    try:
        return (Path("/sys/class/input") / Path(path).name / "device/name").read_text().strip()
    except OSError:
        return ""


class InputWatch:
    """Background thread; calls `on_active()` (from that thread) at most
    once per `cooldown_s` while `armed`."""

    def __init__(self, on_active, cooldown_s: float = 0.5):
        self.on_active = on_active
        self.cooldown_s = cooldown_s
        self.armed = False
        self.activity = Activity()
        self._fds: dict[int, str] = {}
        self._stop = threading.Event()
        self._last = 0.0
        self.error = ""
        threading.Thread(target=self._run, daemon=True).start()

    def quiet(self, seconds: float):
        self.activity.quiet(time.monotonic(), seconds)

    def stop(self):
        self._stop.set()

    def _rescan(self):
        known = set(self._fds.values())
        for p in sorted(Path("/dev/input").glob("event*")):
            sp = str(p)
            if sp in known:
                continue
            name = device_name(sp)
            if name in OWN_DEVICES:
                continue
            try:
                fd = os.open(sp, os.O_RDONLY | os.O_NONBLOCK)
            except OSError as e:
                self.error = str(e)
                continue
            self._fds[fd] = sp

    def _run(self):
        next_scan = 0.0
        while not self._stop.is_set():
            now = time.monotonic()
            if now >= next_scan:
                self._rescan()
                next_scan = now + 3.0
            if not self._fds:
                time.sleep(1.0)
                continue
            try:
                ready, _, _ = select.select(list(self._fds), [], [], 0.5)
            except (OSError, ValueError):
                ready = []
            for fd in ready:
                try:
                    data = os.read(fd, _EVENT.size * 64)
                except BlockingIOError:
                    continue
                except OSError:  # unplugged
                    os.close(fd)
                    self._fds.pop(fd, None)
                    continue
                if not self.armed:
                    continue
                t = time.monotonic()
                for off in range(0, len(data) - _EVENT.size + 1, _EVENT.size):
                    _, _, typ, code, value = _EVENT.unpack_from(data, off)
                    if self.activity.feed(fd, typ, code, value, t) and t - self._last > self.cooldown_s:
                        self._last = t
                        self.on_active()
                        break
