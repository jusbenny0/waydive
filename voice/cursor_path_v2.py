"""Path of Waydive's visible cursor, v2: one smooth curve, one smooth clock.

Drop-in for cursor_path.py (same public API: plan, choose_style, ease_out,
ease_in_out, flight_time, Path.at / .duration / .end). Pure math, no Qt.

Geometry: every path is ONE uniform cubic B-spline with clamped ends. A cubic
B-spline is C2 everywhere, so tangent and curvature are continuous along the
whole flight (G2); there are no separate "legs" to join. A plain move is a
soft bow; a flourish is the same bow with a small ring ('loop') or a small
lemniscate ('infinity') of control points woven in before the target.

Timing: position along the curve follows smootherstep (6u^5 - 15u^4 + 10u^3)
over the WHOLE path, so speed and acceleration are zero at take-off and at
landing and there is no speed jump anywhere. Inside a flourish the cursor is
slowed by a smooth density bump, so the loop is drawn calmly.
"""
from __future__ import annotations

import bisect
import math
import random

Pt = tuple[float, float]

# ---- tunables ---------------------------------------------------------------
PLAIN_MIN, PLAIN_MAX = 0.24, 0.58        # s, plain move (cap 0.6)
FLOURISH_MIN, FLOURISH_MAX = 0.95, 1.15  # s, move with a loop / figure-eight (cap 1.2)
BOW = (0.10, 0.20)                       # sideways offset of the bow's control points, fraction of distance
BOW_CAP = 140.0                          # px
FLOURISH_MIN_DIST = 360.0                # shorter moves are always plain
FLOURISH_MAX_DIST = 1100.0               # longer moves too: no time for a calm flourish inside the 1.2 s cap
LOOP_R = (24.0, 30.0)                    # control-ring radius; the drawn loop is a little smaller (about 21-27 px)
EIGHT_R = (20.0, 24.0)                   # lobe radius of the figure-eight (about 100 x 44 px overall)
FLOURISH_SLOW = 2.5                      # extra "virtual length" inside the flourish (up to 3.5x slower at its middle)
_SAMPLES = 320                           # arc-length samples per spline span


def smootherstep(u: float) -> float:
    """Quintic ease in-out: zero velocity and zero acceleration at both ends."""
    u = 0.0 if u < 0 else 1.0 if u > 1 else u
    return u * u * u * (u * (6 * u - 15) + 10)


ease_in_out = smootherstep


def ease_out(t: float) -> float:
    """Quintic ease-out (for fades): starts fast, lands with zero velocity and acceleration."""
    t = 0.0 if t < 0 else 1.0 if t > 1 else t
    return 1 - (1 - t) ** 5


def flight_time(dist: float) -> float:
    """Seconds for a plain move."""
    return max(PLAIN_MIN, min(PLAIN_MAX, 0.22 + dist / 2800))


class _Spline:
    """Uniform cubic B-spline over a control polygon; it starts and ends exactly
    on the first / last control point. Parameter u in [0, spans]; control point
    k has its peak influence at u = k."""

    def __init__(self, pts: list[Pt]):
        a, b, y, z = pts[0], pts[1], pts[-2], pts[-1]
        # phantom end points (mirror images): the curve passes exactly through the first and last
        # control point with zero curvature there, and its speed in u never drops to zero
        self.q = [(2 * a[0] - b[0], 2 * a[1] - b[1])] + list(pts) + [(2 * z[0] - y[0], 2 * z[1] - y[1])]
        self.spans = len(self.q) - 3

    def _seg(self, u: float):
        i = min(int(u), self.spans - 1)
        if i < 0:
            i = 0
        return self.q[i:i + 4], u - i

    def at(self, u: float) -> Pt:
        (a, b, c, d), t = self._seg(u)
        t2, t3 = t * t, t * t * t
        w0 = (1 - 3 * t + 3 * t2 - t3) / 6
        w1 = (4 - 6 * t2 + 3 * t3) / 6
        w2 = (1 + 3 * t + 3 * t2 - 3 * t3) / 6
        w3 = t3 / 6
        return (w0 * a[0] + w1 * b[0] + w2 * c[0] + w3 * d[0], w0 * a[1] + w1 * b[1] + w2 * c[1] + w3 * d[1])

    def d1(self, u: float) -> Pt:
        (a, b, c, d), t = self._seg(u)
        t2 = t * t
        w0, w1, w2, w3 = -(1 - t) ** 2 / 2, (3 * t2 - 4 * t) / 2, (1 + 2 * t - 3 * t2) / 2, t2 / 2
        return (w0 * a[0] + w1 * b[0] + w2 * c[0] + w3 * d[0], w0 * a[1] + w1 * b[1] + w2 * c[1] + w3 * d[1])

    def d2(self, u: float) -> Pt:
        (a, b, c, d), t = self._seg(u)
        w0, w1, w2, w3 = 1 - t, 3 * t - 2, 1 - 3 * t, t
        return (w0 * a[0] + w1 * b[0] + w2 * c[0] + w3 * d[0], w0 * a[1] + w1 * b[1] + w2 * c[1] + w3 * d[1])

    def curvature(self, u: float) -> float:
        (x1, y1), (x2, y2) = self.d1(u), self.d2(u)
        v = (x1 * x1 + y1 * y1) ** 1.5
        return (x1 * y2 - y1 * x2) / v if v > 1e-12 else 0.0


def _bump(x: float) -> float:
    """Smooth 0 -> 1 -> 0 on [0, 1] (C2), a single soft hump."""
    if x <= 0 or x >= 1:
        return 0.0
    return smootherstep(x / 0.5) * smootherstep((1 - x) / 0.5)


class Path:
    """A planned flight. `.at(t)` for t in [0, duration] -> (x, y); exact end point."""

    def __init__(self, ctrl: list[Pt], duration: float | None = None, style: str = "arc",
                 slow: tuple[float, float] | None = None):
        self.style = style
        self.start, self.end = ctrl[0], ctrl[-1]
        self.spline = sp = _Spline(ctrl)
        self.slow = slow                      # spline-parameter range of the flourish, or None
        n = sp.spans * _SAMPLES
        self._u = [sp.spans * i / n for i in range(n + 1)]
        self._lam = [0.0]                     # cumulative "virtual length" (real length, stretched in the flourish)
        self.length = 0.0
        prev = sp.at(0.0)
        for i in range(1, n + 1):
            cur = sp.at(self._u[i])
            ds = math.hypot(cur[0] - prev[0], cur[1] - prev[1])
            um = (self._u[i - 1] + self._u[i]) / 2
            rho = 1.0 + (FLOURISH_SLOW * _bump((um - slow[0]) / (slow[1] - slow[0])) if slow else 0.0)
            self.length += ds
            self._lam.append(self._lam[-1] + ds * rho)
            prev = cur
        self.virtual_length = self._lam[-1]
        if duration is None:
            duration = (flight_time(self.length) if slow is None else
                        max(FLOURISH_MIN, min(FLOURISH_MAX, 0.55 + self.virtual_length / 2600)))
        self.duration = duration

    def param_at(self, t: float) -> float:
        if t <= 0:
            return 0.0
        if t >= self.duration:
            return float(self.spline.spans)
        lam = self.virtual_length * smootherstep(t / self.duration)
        j = bisect.bisect_right(self._lam, lam) - 1
        if j >= len(self._lam) - 1:
            return float(self.spline.spans)
        span = self._lam[j + 1] - self._lam[j]
        f = (lam - self._lam[j]) / span if span > 1e-12 else 0.0
        return self._u[j] + (self._u[j + 1] - self._u[j]) * f

    def at(self, t: float) -> Pt:
        if t <= 0:
            return self.start
        if t >= self.duration:
            return self.end
        return self.spline.at(self.param_at(t))


def _unit(a: Pt, b: Pt) -> tuple[float, float, float]:
    dx, dy = b[0] - a[0], b[1] - a[1]
    d = math.hypot(dx, dy)
    return (dx / d, dy / d, d) if d > 1e-9 else (1.0, 0.0, 0.0)


def plan(start: Pt, end: Pt, style: str = "arc", rng: random.Random | None = None) -> Path:
    """Plan a flight. Styles: 'arc' (soft bow), 'loop' (one small loop before
    the target), 'infinity' (one small figure-eight). Short moves are always 'arc'."""
    rng = rng or random.Random()
    dx, dy, dist = _unit(start, end)
    nx, ny = -dy, dx
    side = rng.choice((-1, 1))
    if dist < 1.0:
        mid = ((start[0] + end[0]) / 2, (start[1] + end[1]) / 2)
        return Path([start, mid, end], duration=PLAIN_MIN)
    if style == "arc" or not FLOURISH_MIN_DIST <= dist <= FLOURISH_MAX_DIST:
        bow = side * min(BOW_CAP, rng.uniform(*BOW) * dist)
        c1 = (start[0] + dx * dist * 0.30 + nx * bow, start[1] + dy * dist * 0.30 + ny * bow)
        c2 = (start[0] + dx * dist * 0.70 + nx * bow * 0.85, start[1] + dy * dist * 0.70 + ny * bow * 0.85)
        return Path([start, c1, c2, end], style="arc")
    # flourish point E: on the straight line, a little short of the target
    back = max(60.0, min(90.0, 0.20 * dist))
    e = (end[0] - dx * back, end[1] - dy * back)
    bow = side * min(BOW_CAP, rng.uniform(*BOW) * dist * 0.6)
    r = rng.uniform(*(LOOP_R if style == "loop" else EIGHT_R))
    step = 0.75 * r                                    # spacing of the flourish's control points
    lead = min(3.0 * r, 0.25 * dist)
    run = dist - back - lead                           # straight distance before the lead-in
    c1 = (start[0] + dx * run * 0.36 + nx * bow, start[1] + dy * run * 0.36 + ny * bow)
    c2 = (start[0] + dx * run * 0.72 + nx * bow * 0.45, start[1] + dy * run * 0.72 + ny * bow * 0.45)
    ctrl = [start, c1, c2, (e[0] - dx * lead, e[1] - dy * lead), (e[0] - dx * step, e[1] - dy * step)]
    first = len(ctrl)
    if style == "loop":
        cx, cy = e[0] + side * nx * r, e[1] + side * ny * r           # ring centre beside the line
        a0 = math.atan2(e[1] - cy, e[0] - cx)
        n = 8                                                          # 8 steps of 45 deg = one full turn
        for k in range(n + 1):
            a = a0 + side * k * 2 * math.pi / n
            ctrl.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    else:
        # figure-eight: two round lobes of radius r joined by straight crossings at +-45 deg,
        # laid along the heading; it leaves E along the heading and returns the same way
        q = math.sqrt(0.5)
        guide: list[Pt] = [(0.0, 0.0)]
        def arc(cx_, a_from, a_to):
            m = max(2, round(abs(a_to - a_from) * r / step))
            for i in range(m + 1):
                a = a_from + (a_to - a_from) * i / m
                guide.append((cx_ + r * math.cos(a), r * math.sin(a)))
        arc(r / q, math.radians(135), math.radians(-135))              # right lobe, clockwise 270 deg
        guide.append((0.0, 0.0))
        arc(-r / q, math.radians(45), math.radians(315))               # left lobe, counter-clockwise 270 deg
        guide.append((0.0, 0.0))
        rot = math.atan2(dy, dx) - side * math.pi / 4
        cr, sr = math.cos(rot), math.sin(rot)
        for x, y in guide:
            y *= side
            ctrl.append((e[0] + x * cr - y * sr, e[1] + x * sr + y * cr))
    last = len(ctrl) - 1
    ctrl.append((e[0] + dx * step, e[1] + dy * step))
    ctrl.append((end[0] - dx * back * 0.4, end[1] - dy * back * 0.4))   # straightens the landing
    ctrl.append(end)
    return Path(ctrl, style=style, slow=(first - 5.0, last + 5.0))


def choose_style(rng: random.Random, n_click: int) -> str:
    """Flourishes are rare: at most every 4th move, and then only half the
    time (about 1 move in 8); loops twice as often as figure-eights."""
    if n_click % 4 == 3 and rng.random() < 0.5:
        return rng.choice(("loop", "loop", "infinity"))
    return "arc"
