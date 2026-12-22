"""Painting of Waydive's agent cursor, v2: soft comet trail, soft ripple, subpixel everywhere.

Drop-in for skin.paint_cursor: `paint_cursor(p, model, now, label)` reads the
same fields as skin.CursorModel (pos, trail deque of (x, y, t), ripples list of
(x, y, t), paused, visible, path, stopped_at). `CursorModelV2` below is the
matching model: same fields and methods, plus a soft pause (the flight clock
eases to a stop and back instead of freezing) and a cross-fade to grey.

The trail is drawn as continuous ribbons, never as line segments: the trail
points are smoothed with a Catmull-Rom spline, turned into one closed polygon
per layer (left edge forward, right edge back, round head) and filled. A few
nested layers of the same ribbon, each shorter and thinner, give the fade
along the length without any seam.
"""
from __future__ import annotations

import math
import os
import random
from collections import deque

from PyQt6.QtCore import QByteArray, QPointF, QRectF, Qt
from PyQt6.QtGui import QBrush, QColor, QFont, QFontMetricsF, QImage, QPainter, QPainterPath, QPen, QRadialGradient
from PyQt6.QtSvg import QSvgRenderer

import cursor_path_v2 as cp

# ---- look -------------------------------------------------------------------
ACCENT = QColor("#FF6FAE")
ON_ACCENT = QColor("#2B0A1A")
PAUSED_BODY = QColor("#8E9198")
PAUSED_TAG = QColor("#3A3C42")
GLYPH = os.environ.get("WAYDIVE_CURSOR_SVG") or os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                                             "icons", "tabler-filled", "cursor.svg")
GLYPH_PX = 44.0                 # box of the glyph (Tabler `pointer`, filled, 24 viewBox)
HOTSPOT = (3.1 / 24, 3.1 / 24)  # tip of the arrow inside the box
OUTLINE = 2.0                   # white outline, px
FONT = "Inter"

TRAIL_S = 0.34                  # the comet is the path of the last 0.34 s
TRAIL_W = 9.0                   # width at the head, px (tapers to 0)
TRAIL_ALPHA = 0.78              # opacity at the head
TRAIL_LAYERS = 6                # nested ribbons (fade along the length)
TRAIL_MAX_LEN = 280.0           # px: a fast cursor's comet is cut to this length (it never reads as a line across the screen)
TRAIL_FULL_LEN = 70.0           # px: shorter comets are proportionally thinner, so a slow cursor has no blob
FADE_S = 0.28                   # after a stop the rest of the trail fades out (quintic ease-out)
RIPPLE_S = 0.62
RIPPLE_R = (5.0, 34.0)          # ring radius start -> end
PRESS_S = 0.26                  # the glyph dips to 92 % and back on a click
TAG_HIDE_S = (0.12, 0.55, 0.20)  # tag after a click: fade out, stay hidden, fade in
PAUSE_OUT_S, PAUSE_IN_S = 0.22, 0.32   # flight clock eases to a stop / back to full speed
GREY_S = 0.18                   # cross-fade pink <-> grey


def _mix(a: QColor, b: QColor, k: float) -> QColor:
    return QColor.fromRgbF(a.redF() + (b.redF() - a.redF()) * k, a.greenF() + (b.greenF() - a.greenF()) * k,
                           a.blueF() + (b.blueF() - a.blueF()) * k, a.alphaF() + (b.alphaF() - a.alphaF()) * k)


# ---- model ------------------------------------------------------------------
class CursorModelV2:
    """Same fields and methods as skin.CursorModel. New: the flight runs on its
    own clock (`path_clock`) whose rate eases 1 -> 0 on pause and 0 -> 1 on
    resume, and `pause_mix` (0..1) cross-fades the cursor to grey."""

    def __init__(self, start=(200.0, 200.0), seed: int | None = None):
        self.pos = start
        self.path: cp.Path | None = None
        self.path_clock = 0.0
        self.trail: deque[tuple[float, float, float]] = deque()
        self.stopped_at: float | None = None
        self.ripples: list[tuple[float, float, float]] = []
        self.rng = random.Random(seed)
        self.n = 0
        self.visible = True
        self._paused = False
        self.pause_mix = 0.0
        self.on_arrive = None
        self._last: float | None = None
        self._rate, self._rate_from, self._rate_to, self._rate_t0, self._rate_dur = 1.0, 1.0, 1.0, 0.0, 1e-9

    def fly(self, target, now: float, style: str | None = None):
        style = style or cp.choose_style(self.rng, self.n)
        self.n += 1
        self.path = cp.plan(self.pos, target, style, self.rng)
        self.path_clock = 0.0
        self.stopped_at = None
        self._last = now   # the clock restarts here: after an idle gap the first tick must not jump to the end

    def click(self, now: float):
        self.ripples.append((self.pos[0], self.pos[1], now))

    @property
    def paused(self) -> bool:
        return self._paused

    @paused.setter
    def paused(self, on: bool):          # `model.paused = on` (as skin.CursorDriver does) starts the soft ramp
        self.set_paused(on, self._last if self._last is not None else 0.0)

    def set_paused(self, on: bool, now: float | None = None):
        if on == self._paused:
            return
        if now is None:
            now = self._last if self._last is not None else 0.0
        self._paused = on
        self._rate_from, self._rate_to = self._rate, (0.0 if on else 1.0)
        self._rate_t0, self._rate_dur = now, (PAUSE_OUT_S if on else PAUSE_IN_S)

    def tick(self, now: float):
        # a stalled or restarted timer never skips the flight: at most 50 ms per tick
        dt = 0.0 if self._last is None else min(0.05, max(0.0, now - self._last))
        self._last = now
        k = cp.smootherstep((now - self._rate_t0) / self._rate_dur)
        rate = self._rate_from + (self._rate_to - self._rate_from) * k
        mid = (self._rate + rate) / 2            # trapezoid: the clock stays smooth at any tick rate
        self._rate = rate
        step = dt / GREY_S
        self.pause_mix = min(1.0, self.pause_mix + step) if self.paused else max(0.0, self.pause_mix - step)
        if self.path is not None:
            # sample the path at least every 1/240 s, whatever the tick rate: a 60 Hz timer with jitter
            # still leaves a dense, even trail
            c0, t0 = self.path_clock, now - dt
            self.path_clock += dt * mid
            n = max(1, min(16, math.ceil(dt * 240)))
            for i in range(1, n + 1):
                f = i / n
                q = self.path.at(c0 + (self.path_clock - c0) * f)
                if not self.trail or self.trail[-1][0] != q[0] or self.trail[-1][1] != q[1]:
                    self.trail.append((q[0], q[1], t0 + dt * f))
            self.pos = self.path.at(self.path_clock)
            if self.path_clock >= self.path.duration:
                self.path = None
                self.stopped_at = now
                if self.on_arrive:
                    self.on_arrive()
        while self.trail and now - self.trail[0][2] > TRAIL_S + FADE_S:
            self.trail.popleft()
        self.ripples = [r for r in self.ripples if now - r[2] < RIPPLE_S]


# ---- trail ------------------------------------------------------------------
def _smooth_trail(pts: list[tuple[float, float, float]], now: float) -> list[tuple[float, float, float]]:
    """Trail points (x, y, t), oldest first -> dense smooth centreline (x, y, age 0..1), head first.
    Catmull-Rom through the samples, about one point per 2.5 px, cut exactly where age reaches 1."""
    n = len(pts)
    if n < 2:
        return []
    out: list[tuple[float, float, float]] = []
    for i in range(n - 1):
        p0, p1, p2, p3 = pts[max(i - 1, 0)], pts[i], pts[i + 1], pts[min(i + 2, n - 1)]
        d = math.hypot(p2[0] - p1[0], p2[1] - p1[1])
        m = max(1, min(40, int(d / 2.5) + 1))
        for j in range(m):
            t = j / m
            t2, t3 = t * t, t * t * t
            x = 0.5 * (2 * p1[0] + (p2[0] - p0[0]) * t + (2 * p0[0] - 5 * p1[0] + 4 * p2[0] - p3[0]) * t2
                       + (3 * p1[0] - p0[0] - 3 * p2[0] + p3[0]) * t3)
            y = 0.5 * (2 * p1[1] + (p2[1] - p0[1]) * t + (2 * p0[1] - 5 * p1[1] + 4 * p2[1] - p3[1]) * t2
                       + (3 * p1[1] - p0[1] - 3 * p2[1] + p3[1]) * t3)
            out.append((x, y, (now - (p1[2] + (p2[2] - p1[2]) * t)) / TRAIL_S))
    out.append((pts[-1][0], pts[-1][1], (now - pts[-1][2]) / TRAIL_S))
    out.reverse()                                   # head (youngest) first
    cut: list[tuple[float, float, float]] = []
    for k, q in enumerate(out):
        if q[2] >= 1.0:
            if k > 0:                               # interpolate the exact tail end
                a = out[k - 1]
                f = (1.0 - a[2]) / (q[2] - a[2]) if q[2] > a[2] else 0.0
                cut.append((a[0] + (q[0] - a[0]) * f, a[1] + (q[1] - a[1]) * f, 1.0))
            break
        cut.append(q)
    # length cap: "age" becomes max(time age, distance from the head / TRAIL_MAX_LEN), cut where it reaches 1
    res: list[tuple[float, float, float]] = []
    s = 0.0
    for k, q in enumerate(cut):
        if k:
            s += math.hypot(q[0] - cut[k - 1][0], q[1] - cut[k - 1][1])
        age = max(q[2], s / TRAIL_MAX_LEN)
        if age >= 1.0:
            if res:
                a = res[-1]
                f = (1.0 - a[2]) / (age - a[2]) if age > a[2] else 0.0
                res.append((a[0] + (q[0] - a[0]) * f, a[1] + (q[1] - a[1]) * f, 1.0))
            break
        res.append((q[0], q[1], age))
    return res


def _ribbon(line: list[tuple[float, float, float]], frac: float, half_w: float) -> QPainterPath | None:
    """One closed polygon: the part of the centreline with age < frac, half-width tapering to 0 at its tail."""
    pts = [q for q in line if q[2] < frac]
    if len(pts) < 2:
        return None
    k = len(pts)
    if k < len(line):                               # exact tail point of this layer
        a, b = line[k - 1], line[k]
        f = (frac - a[2]) / (b[2] - a[2]) if b[2] > a[2] else 0.0
        pts.append((a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, frac))
    left: list[QPointF] = []
    right: list[QPointF] = []
    n = len(pts)
    for i, (x, y, age) in enumerate(pts):
        ax, ay, _ = pts[max(i - 1, 0)]
        bx, by, _ = pts[min(i + 1, n - 1)]
        tx, ty = ax - bx, ay - by                   # direction of travel (tail -> head)
        d = math.hypot(tx, ty)
        if d < 1e-9:
            continue
        nx, ny = -ty / d, tx / d
        w = half_w * (1.0 - age / frac) ** 1.25
        left.append(QPointF(x + nx * w, y + ny * w))
        right.append(QPointF(x - nx * w, y - ny * w))
    if len(left) < 2:
        return None
    path = QPainterPath(left[0])
    for q in left[1:]:
        path.lineTo(q)
    for q in reversed(right):
        path.lineTo(q)
    # round head: half circle from the right edge back to the left edge
    hx, hy = pts[0][0], pts[0][1]
    a0 = math.degrees(math.atan2(-(right[0].y() - hy), right[0].x() - hx))
    path.arcTo(QRectF(hx - half_w, hy - half_w, 2 * half_w, 2 * half_w), a0, 180.0)
    path.closeSubpath()
    path.setFillRule(Qt.FillRule.WindingFill)
    return path


def paint_trail(p: QPainter, m, now: float, color: QColor = ACCENT, opacity: float = 1.0):
    line = _smooth_trail(list(m.trail), now)
    if len(line) < 2:
        return
    length = sum(math.hypot(line[i + 1][0] - line[i][0], line[i + 1][1] - line[i][1]) for i in range(len(line) - 1))
    scale = cp.smootherstep(length / TRAIL_FULL_LEN)          # thin out short comets smoothly
    if getattr(m, "stopped_at", None) is not None:
        opacity *= 1.0 - cp.ease_out((now - m.stopped_at) / FADE_S)
    if scale <= 0.01 or opacity <= 0.005:
        return
    layer_a = 1.0 - (1.0 - TRAIL_ALPHA) ** (1.0 / TRAIL_LAYERS)   # the layers add up to TRAIL_ALPHA at the head
    c = QColor(color)
    c.setAlphaF(layer_a * opacity)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QBrush(c))
    for k in range(1, TRAIL_LAYERS + 1):
        f = k / TRAIL_LAYERS
        path = _ribbon(line, f, TRAIL_W / 2 * scale * (0.45 + 0.55 * f))
        if path is not None:
            p.drawPath(path)


# ---- ripple -----------------------------------------------------------------
def paint_ripple(p: QPainter, x: float, y: float, age: float, color: QColor = ACCENT):
    """A soft ring: radial gradient, no hard stroke. Expands with a quintic ease-out and fades smoothly."""
    if not 0.0 <= age < RIPPLE_S:
        return
    u = age / RIPPLE_S
    r = RIPPLE_R[0] + (RIPPLE_R[1] - RIPPLE_R[0]) * cp.ease_out(u)
    a = (1.0 - cp.smootherstep(u)) * 0.75
    band = 5.0 + 5.0 * u                                 # ring softens (gets wider) as it grows
    outer = r + band
    g = QRadialGradient(QPointF(x, y), outer)
    def stop(rr, alpha):
        c = QColor(color); c.setAlphaF(max(0.0, alpha)); g.setColorAt(max(0.0, min(1.0, rr / outer)), c)
    stop(0.0, 0.10 * a)
    stop(max(0.0, r - band), 0.12 * a)
    stop(r - band * 0.35, 0.70 * a)
    stop(r, a)
    stop(r + band * 0.35, 0.55 * a)
    stop(outer, 0.0)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QBrush(g))
    p.drawEllipse(QPointF(x, y), outer, outer)


# ---- glyph ------------------------------------------------------------------
_glyph_cache: dict = {}
_SS = 4          # glyph is rasterised at 4x and drawn with smooth scaling at subpixel positions
_PAD = 6         # px of room around the box for the outline and shadow


def _glyph(color: QColor) -> tuple[QImage, QImage]:
    """(glyph with white outline, black silhouette for the shadow), cached per colour."""
    key = color.rgba()
    if key in _glyph_cache:
        return _glyph_cache[key]
    data = open(GLYPH, "rb").read().replace(b"currentColor", b"#000000")
    r = QSvgRenderer(QByteArray(data))
    box = int(GLYPH_PX * _SS)
    def tinted(col: QColor) -> QImage:
        im = QImage(box, box, QImage.Format.Format_ARGB32_Premultiplied); im.fill(Qt.GlobalColor.transparent)
        q = QPainter(im); q.setRenderHint(QPainter.RenderHint.Antialiasing); r.render(q)
        q.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceIn); q.fillRect(im.rect(), col); q.end()
        return im
    white, body = tinted(QColor("white")), tinted(color)
    side = box + 2 * _PAD * _SS
    img = QImage(side, side, QImage.Format.Format_ARGB32_Premultiplied); img.fill(Qt.GlobalColor.transparent)
    q = QPainter(img); q.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform)
    for k in range(48):                                   # outline = the silhouette stamped on a circle
        a = 2 * math.pi * k / 48
        q.drawImage(QPointF(_PAD * _SS + OUTLINE * _SS * math.cos(a), _PAD * _SS + OUTLINE * _SS * math.sin(a)), white)
    q.drawImage(_PAD * _SS, _PAD * _SS, body); q.end()
    sil = QImage(img); q = QPainter(sil)
    q.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceIn); q.fillRect(sil.rect(), QColor(0, 0, 0)); q.end()
    small = sil.scaled(side // 10, side // 10, Qt.AspectRatioMode.IgnoreAspectRatio, Qt.TransformationMode.SmoothTransformation)
    sil = small.scaled(side, side, Qt.AspectRatioMode.IgnoreAspectRatio, Qt.TransformationMode.SmoothTransformation)
    _glyph_cache[key] = (img, sil)
    return img, sil


def _font(px: int) -> QFont:
    f = QFont(FONT); f.setPixelSize(px); f.setWeight(QFont.Weight.DemiBold)
    f.setHintingPreference(QFont.HintingPreference.PreferNoHinting)
    return f


def paint_cursor(p: QPainter, m, now: float, label: str = "Waydive"):
    """Trail, ripples, glyph and tag. Everything is positioned with floats; nothing is snapped to pixels."""
    if not getattr(m, "visible", True):
        return
    p.save()
    p.setRenderHints(QPainter.RenderHint.Antialiasing | QPainter.RenderHint.SmoothPixmapTransform
                     | QPainter.RenderHint.TextAntialiasing)
    mix = getattr(m, "pause_mix", 1.0 if m.paused else 0.0)       # 0 = active, 1 = paused (grey)
    if mix < 1.0 and (hasattr(m, "pause_mix") or not m.paused):
        paint_trail(p, m, now, ACCENT, 1.0 - mix)
    for x, y, t0 in m.ripples:
        paint_ripple(p, x, y, now - t0)
    x, y = m.pos
    # press: a small dip of the glyph about its tip on each click
    scale = 1.0
    since = min((now - t0 for _, _, t0 in m.ripples), default=None)
    if since is not None and 0.0 <= since < PRESS_S:
        scale = 1.0 - 0.08 * math.sin(math.pi * cp.smootherstep(since / PRESS_S))
    side = GLYPH_PX + 2 * _PAD
    ox, oy = HOTSPOT[0] * GLYPH_PX + _PAD, HOTSPOT[1] * GLYPH_PX + _PAD
    def draw(color: QColor, opacity: float):
        if opacity <= 0.003:
            return
        img, sil = _glyph(color)
        rect = QRectF(x - ox * scale, y - oy * scale, side * scale, side * scale)
        p.setOpacity(0.34 * opacity); p.drawImage(rect.translated(0.0, 2.5), sil)
        p.setOpacity(opacity); p.drawImage(rect, img)
    if mix <= 0.0:
        draw(ACCENT, 1.0)
    elif mix >= 1.0:
        draw(PAUSED_BODY, 1.0)
    else:
        draw(_mix(ACCENT, PAUSED_BODY, cp.smootherstep(mix)), 1.0)
    p.setOpacity(1.0)
    # tag: hidden around a click so it never covers the target
    tag_a = 1.0
    if since is not None:
        o, hold, i = TAG_HIDE_S
        if since < o: tag_a = 1.0 - cp.smootherstep(since / o)
        elif since < o + hold: tag_a = 0.0
        elif since < o + hold + i: tag_a = cp.smootherstep((since - o - hold) / i)
    text = "Paused" if mix > 0.5 else label
    if text and tag_a > 0.003:
        f = _font(13); fm = QFontMetricsF(f)
        w = fm.horizontalAdvance(text) + 22.0
        r = QRectF(x + 26.0, y + 36.0, w, 26.0)
        k = cp.smootherstep(mix)
        p.setOpacity(tag_a * (abs(2 * mix - 1) if 0 < mix < 1 else 1.0))   # text swaps at the middle of the cross-fade
        p.setPen(Qt.PenStyle.NoPen); p.setBrush(_mix(ACCENT, PAUSED_TAG, k)); p.drawRoundedRect(r, 13.0, 13.0)
        p.setFont(f); p.setPen(_mix(ON_ACCENT, QColor(255, 255, 255, 235), k))
        p.drawText(QPointF(r.x() + 11.0, r.center().y() + fm.capHeight() / 2), text)
    p.restore()
