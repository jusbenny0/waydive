"""Path of Waydive's visible cursor: a playful flight that still ends exactly
on the click target. Pure math (no Qt), unit tested.

plan(start, end, style) -> Path with .at(t) for t in [0, duration].
Styles: 'arc' (one bezier bow), 'loop' (a small circle before the target),
'infinity' (a figure eight before the target). The flourish happens around a
point short of the target, then a short eased approach lands on the target,
so the last segment is calm and the end point is exact.
"""
from __future__ import annotations

import math
import random
from dataclasses import dataclass

Pt = tuple[float, float]


def ease_in_out(t: float) -> float:
    """Cubic ease in-out on [0, 1]."""
    return 4 * t ** 3 if t < 0.5 else 1 - (-2 * t + 2) ** 3 / 2


def ease_out(t: float) -> float:
    return 1 - (1 - t) ** 3


def bezier(p0: Pt, p1: Pt, p2: Pt, p3: Pt, t: float) -> Pt:
    u = 1 - t
    return (u ** 3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t ** 3 * p3[0],
            u ** 3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t ** 3 * p3[1])


def _arc_controls(a: Pt, b: Pt, bow: float) -> tuple[Pt, Pt]:
    """Controls for a bow to one side: `bow` is the sideways offset as a
    fraction of the distance (sign chooses the side)."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    nx, ny = -dy, dx  # normal, length = distance
    return ((a[0] + dx * 0.3 + nx * bow, a[1] + dy * 0.3 + ny * bow),
            (a[0] + dx * 0.7 + nx * bow, a[1] + dy * 0.7 + ny * bow))


@dataclass
class Segment:
    kind: str          # 'bezier', 'loop', 'infinity'
    duration: float
    data: tuple

    def at(self, u: float) -> Pt:
        if self.kind == "bezier":
            return bezier(*self.data, ease_in_out(u))
        c, r, phase, turn = self.data
        s = ease_in_out(u)
        if self.kind == "loop":
            # starts and ends on the circle at `phase` (the entry point)
            a = phase + turn * 2 * math.pi * s
            return (c[0] + r * math.cos(a), c[1] + r * math.sin(a))
        # infinity (lemniscate of Gerono, rotated by `phase`), starts/ends at its centre
        a = 2 * math.pi * s * turn
        x, y = r * math.sin(a), r * math.sin(a) * math.cos(a)
        cp, sp = math.cos(phase), math.sin(phase)
        return (c[0] + x * cp - y * sp, c[1] + x * sp + y * cp)


@dataclass
class Path:
    segments: list[Segment]
    end: Pt

    @property
    def duration(self) -> float:
        return sum(s.duration for s in self.segments)

    def at(self, t: float) -> Pt:
        if t >= self.duration:
            return self.end
        for s in self.segments:
            if t <= s.duration:
                return s.at(t / s.duration if s.duration else 1.0)
            t -= s.duration
        return self.end


def flight_time(dist: float) -> float:
    """Seconds for a plain flight: quick for short hops, capped for long ones."""
    return min(0.9, 0.28 + dist / 2400)


def plan(start: Pt, end: Pt, style: str = "arc", rng: random.Random | None = None) -> Path:
    rng = rng or random.Random()
    dist = math.dist(start, end)
    side = rng.choice((-1, 1))
    if style == "arc" or dist < 120:
        c1, c2 = _arc_controls(start, end, side * rng.uniform(0.12, 0.25))
        return Path([Segment("bezier", flight_time(dist), (start, c1, c2, end))], end)
    # flourish point: short of the target, back along the way it came
    k = min(140.0, dist * 0.4) / dist
    f = (end[0] + (start[0] - end[0]) * k, end[1] + (start[1] - end[1]) * k)
    c1, c2 = _arc_controls(start, f, side * rng.uniform(0.12, 0.22))
    first = Segment("bezier", flight_time(math.dist(start, f)), (start, c1, c2, f))
    heading = math.atan2(f[1] - c2[1], f[0] - c2[0])  # arriving direction
    if style == "loop":
        r = rng.uniform(34, 46)
        # circle tangent to the heading at f: centre to the side
        centre = (f[0] - side * r * math.sin(heading), f[1] + side * r * math.cos(heading))
        phase = math.atan2(f[1] - centre[1], f[0] - centre[0])
        mid = Segment("loop", 0.55, (centre, r, phase, side))
    else:  # infinity
        r = rng.uniform(42, 56)
        mid = Segment("infinity", 0.8, (f, r, heading, side))
    a1, a2 = _arc_controls(f, end, side * 0.08)
    last = Segment("bezier", 0.26, (f, a1, a2, end))
    return Path([first, mid, last], end)


def choose_style(rng: random.Random, n_click: int) -> str:
    """Mostly plain arcs; now and then a flourish (never twice in a row)."""
    if n_click % 3 == 2:
        return rng.choice(("loop", "infinity"))
    return "arc"
