"""Look of the voice UI: the top bar and Waydive's visible cursor.

TopBar: a dark glass pill at the top centre of the screen (on Wayland the
window is a layer-shell surface, see waydive_voice.py). States: idle,
listening, working, speaking, done, paused (the user took the mouse), error.

CursorOverlay: a full-screen, click-through layer that draws Waydive's own
cursor flying to the click target (cursor_path), a fading trail behind it and
a ripple when it clicks. It only draws: the real pointer is moved by waydive
itself, so the animation never slows the control down.
"""
from __future__ import annotations

import math
import os
import random
import time
from collections import deque
from pathlib import Path

from PyQt6.QtCore import QEasingCurve, QObject, QPointF, QRectF, Qt, QTimer, QVariantAnimation, pyqtSignal
from PyQt6.QtGui import (QBrush, QColor, QFont, QFontMetrics, QFontMetricsF, QImage, QPainter, QPainterPath,
                         QPen, QTextCharFormat, QTextLayout, QTextOption)
from PyQt6.QtSvg import QSvgRenderer
from PyQt6.QtWidgets import QWidget

import cursor_path as cp
import cursor_paint_v2

# Agent cursor motion: "v2" (default since 22. 12.: one B-spline per flight,
# smootherstep timing, comet trail, soft pause) or "v1" (the first animation).
CURSOR_STYLE = os.environ.get("WAYDIVE_CURSOR_STYLE", "v2")
TRACE = open(os.environ["WAYDIVE_CURSOR_TRACE"], "a", buffering=1) if os.environ.get("WAYDIVE_CURSOR_TRACE") else None

ACCENT = QColor("#FF6FAE")       # Waydive pink (Adam, 21. 12.): live audio, paused, the agent cursor
ON_ACCENT = QColor("#2B0A1A")    # text and icons on the accent
SURFACE = QColor(22, 23, 26, 245)   # #16171A @ 96 %: works without backdrop blur
STROKE = QColor(255, 255, 255, 28)
TEXT = QColor(255, 255, 255, 240)
TEXT_DIM = QColor(255, 255, 255, 150)
TEXT_OFF = QColor(255, 255, 255, 82)
BTN_FILL = QColor(255, 255, 255, 20)
BTN_HOVER = QColor(255, 255, 255, 33)
BTN_OFF = QColor(255, 255, 255, 10)
SOLID = QColor("#F1F1F2")
ON_SOLID = QColor("#121316")
FONT = "Inter"


def rgba(c: QColor, a: float) -> QColor:
    c = QColor(c)
    c.setAlphaF(a)
    return c


def _font(px: int, weight=QFont.Weight.Normal) -> QFont:
    f = QFont(FONT)
    f.setPixelSize(px)
    f.setWeight(weight)
    f.setHintingPreference(QFont.HintingPreference.PreferNoHinting)
    return f


# ------------------------------------------------------------------- icons
# One icon set at a time, from voice/icons/<set>/<role>.svg (mic, speaker,
# speaker-muted, stop, pause, cursor, check, warning, chevron-down,
# chevron-up, caret-right; optional agent-cursor for the overlay cursor).
# Swap the set with WAYDIVE_ICONS=<folder>.
ICON_DIR = Path(__file__).resolve().parent / "icons"
ICON_SET = os.environ.get("WAYDIVE_ICONS", "tabler")   # Tabler outline (Adam, 21. 12.)
_icons: dict = {}


def icon_image(role: str, size: float, color: QColor, dpr: float = 1.0) -> QImage:
    """The role's SVG rendered at size px and tinted with color (fill or stroke icons alike)."""
    key = (ICON_SET, role, size, color.rgba(), dpr)
    img = _icons.get(key)
    if img is None:
        path = ICON_DIR / ICON_SET / f"{role}.svg"
        if not path.exists():
            path = ICON_DIR / "phosphor" / f"{role}.svg"
        px = max(1, round(size * dpr))
        img = QImage(px, px, QImage.Format.Format_ARGB32_Premultiplied)
        img.fill(Qt.GlobalColor.transparent)
        r = QSvgRenderer(str(path))
        q = QPainter(img)
        q.setRenderHint(QPainter.RenderHint.Antialiasing)
        r.render(q)
        q.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceIn)
        q.fillRect(img.rect(), color)
        q.end()
        img.setDevicePixelRatio(dpr)
        _icons[key] = img
    return img


def draw_icon(p: QPainter, role: str, cx: float, cy: float, size: float, color: QColor):
    dpr = p.device().devicePixelRatioF() if p.device() else 1.0
    p.drawImage(QRectF(cx - size / 2, cy - size / 2, size, size), icon_image(role, size, color, max(1.0, dpr * 2)))


# ------------------------------------------------------------------ top bar
class TopBar(QWidget):
    """The bar (design v3, docs/voice.md). `set_state(state, text, suffix)`;
    buttons emit mic/mute/stop/cancel/resume/panel.

    The text is never cut: it wraps and the bar grows downward (lines 1–2 end
    before the buttons, later lines run under them). Buttons stay on the first
    row, so they never move while the text grows.
    """
    mic = pyqtSignal()
    mute = pyqtSignal()
    stop = pyqtSignal()
    cancel = pyqtSignal()
    resume = pyqtSignal()
    panel = pyqtSignal()

    W, ROW, R = 880, 88, 44          # width, one-line height, corner radius
    PAD_L, PAD_R = 36, 16
    BTN, GAP, STOP_W = 56, 10, 116
    LINE_H = 28
    SX, ST, SB = 16, 4, 26           # transparent room for the shadow: sides, top, bottom

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.state = "idle"
        self.text = ""
        self.suffix = ""
        self.muted = False
        self.level = 0.0           # 0..1 live audio level, drives the ring
        self.clock = None          # kept for renders (nothing in the bar animates on its own)
        self._buttons: list[tuple[QRectF, str]] = []
        self._hover = ""
        self.setMouseTracking(True)
        self.h_shown = 0.0         # bar height as drawn; eases to the text's height in 160 ms
        self._h_anim = QVariantAnimation(self, duration=160)
        self._h_anim.setEasingCurve(QEasingCurve(QEasingCurve.Type.OutCubic))
        self._h_anim.valueChanged.connect(self._on_h)
        self._relayout()

    # ---------------------------------------------------------- layout
    def width_now(self) -> float:
        scr = self.screen()
        if scr is not None and scr.geometry().width() < self.W + 48:
            return scr.geometry().width() - 48
        return self.W

    def max_height(self) -> float:
        scr = self.screen()
        return (scr.geometry().height() - 24 - self.ST - self.SB) if scr is not None else 2000

    def spec(self) -> dict:
        s, t = self.state, self.text
        live = {"listening": "mic", "speaking": "speaker"}.get(s, "")
        if s == "speaking" and self.muted:
            live = ""
        d = dict(left="", left_accent=False, text=t, dim=False, live=live, chev=s in ("working", "speaking", "done", "error"),
                 stop={"listening": "on", "transcribing": "solid", "working": "solid", "speaking": "solid"}.get(s, "off"))
        if s in ("done", "error"):
            d["stop"] = "hidden"          # nothing to stop: no grey button

        if s == "idle":
            d["text"] = t or "What should I do?"
        elif s == "listening" and not t:
            d.update(text="Listening…", dim=True)
        elif s == "transcribing":
            d.update(text="Thinking…", dim=True)
        elif s == "working":
            d["left"] = "cursor"
        elif s == "speaking":
            d["left"] = "speaker"         # same place as the working icon: the text does not jump
        elif s == "done":
            d["left"] = "check"
        elif s == "error":
            d["left"] = "warning"
        elif s == "paused":
            d.update(left="pause", left_accent=True, text="Paused")
        return d

    def text_box(self, d: dict, w: float) -> tuple[float, float, float]:
        """-> (x, narrow width, wide width) of the text, from the bar's left edge."""
        if self.state == "paused":
            right = w - self.PAD_R - 124 - self.GAP - 104 - self.GAP
        else:
            right = w - self.PAD_R - 2 * self.GAP - 2 * self.BTN
            if d["stop"] != "hidden":
                right -= self.STOP_W + self.GAP
            if d["chev"]:
                right -= 44
        x = 76 if d["left"] else self.PAD_L
        return x, right - 16 - x, w - x - self.PAD_L

    def layout_text(self, d: dict, w: float) -> tuple[QTextLayout, int]:
        x, narrow, wide = self.text_box(d, w)
        suffix = "You have the mouse" if self.state == "paused" else self.suffix
        suffix = suffix.replace(" ", "\u00a0")   # "16.4 s", "Step 2" never break inside
        full = d["text"] + ("\u2003" + suffix if suffix else "")
        lay = QTextLayout(full, _font(20, QFont.Weight.Medium))
        opt = QTextOption()
        opt.setWrapMode(QTextOption.WrapMode.WrapAtWordBoundaryOrAnywhere)
        lay.setTextOption(opt)
        if suffix:
            fr = QTextLayout.FormatRange()
            fr.start, fr.length = len(d["text"]), len(full) - len(d["text"])
            cf = QTextCharFormat()
            cf.setForeground(TEXT_DIM)
            cf.setFont(_font(20, QFont.Weight.Normal))
            fr.format = cf
            lay.setFormats([fr])
        lay.beginLayout()
        n = 0
        while True:
            ln = lay.createLine()
            if not ln.isValid():
                break
            ln.setLineWidth(narrow if n < 2 else wide)
            ln.setPosition(QPointF(0, n * self.LINE_H + (self.LINE_H - ln.height()) / 2))
            n += 1
        lay.endLayout()
        return lay, max(1, n)

    def bar_height(self) -> float:
        _, n = self.layout_text(self.spec(), self.width_now())
        return self.ROW + (n - 1) * self.LINE_H

    def _relayout(self):
        h = min(self.bar_height(), self.max_height())
        if not self.h_shown or not self.isVisible():
            self._h_anim.stop()
            self._on_h(h)
        elif abs(h - self.h_shown) > 0.5:
            self._h_anim.stop()
            self._h_anim.setStartValue(float(self.h_shown))
            self._h_anim.setEndValue(float(h))
            self._h_anim.start()

    def _on_h(self, h):
        self.h_shown = float(h)
        self.setFixedSize(int(self.width_now() + 2 * self.SX), int(math.ceil(self.h_shown) + self.ST + self.SB))
        self.update()

    def set_state(self, state: str, text: str | None = None, suffix: str = ""):
        self.state = state
        if text is not None:
            self.text = text
        self.suffix = suffix
        self._relayout()
        self.update()

    # ---------------------------------------------------------- painting
    def paintEvent(self, _):
        d = self.spec()
        w = self.width_now()
        lay, n = self.layout_text(d, w)
        full = min(self.ROW + (n - 1) * self.LINE_H, self.max_height())
        h = self.h_shown or full
        rect = QRectF(self.SX, self.ST, w, h)
        p = QPainter(self)
        p.setRenderHints(QPainter.RenderHint.Antialiasing | QPainter.RenderHint.TextAntialiasing
                         | QPainter.RenderHint.SmoothPixmapTransform)
        p.setPen(Qt.PenStyle.NoPen)
        for i, a in ((12, 7), (9, 10), (6, 14), (3, 22), (1, 30)):   # soft shadow without a blur pass
            p.setBrush(QColor(0, 0, 0, a))
            p.drawRoundedRect(rect.adjusted(-i * 0.6, i * 0.5, i * 0.6, i * 1.1), self.R + i * 0.6, self.R + i * 0.6)
        p.setBrush(SURFACE)
        p.drawRoundedRect(rect, self.R, self.R)
        p.setBrush(Qt.BrushStyle.NoBrush)
        border = rgba(ACCENT, 0.55) if self.state == "paused" else STROKE
        p.setPen(QPen(border, 1))
        p.drawRoundedRect(rect.adjusted(.5, .5, -.5, -.5), self.R - .5, self.R - .5)

        cy = rect.top() + self.ROW / 2
        right = rect.right() - self.PAD_R
        self._buttons = []
        if self.state == "paused":
            right = self.pill(p, right, cy, "Continue", "resume", "accent", 124) - self.GAP
            self.pill(p, right, cy, "Cancel", "cancel", "ghost", 104)
        else:
            stop = d["stop"]
            if stop != "hidden":
                right = self.pill(p, right, cy, "Stop", "stop", {"solid": "solid", "on": "normal", "off": "off"}[stop],
                                  self.STOP_W, "stop") - self.GAP
            self.circle(p, right - self.BTN / 2, cy, "speaker-muted" if self.muted else "speaker", "mute",
                        d["live"] == "speaker")
            right -= self.BTN + self.GAP
            self.circle(p, right - self.BTN / 2, cy, "mic", "mic", d["live"] == "mic")
            right -= self.BTN + self.GAP
            if d["chev"]:
                c = QRectF(right - 40, cy - 20, 40, 40)
                if self._hover == "panel":
                    p.setPen(Qt.PenStyle.NoPen)
                    p.setBrush(BTN_FILL)
                    p.drawEllipse(c)
                draw_icon(p, "chevron-down", c.center().x(), cy, 18, TEXT_DIM)
                self._buttons.append((c, "panel"))
        if d["left"]:
            draw_icon(p, d["left"], rect.left() + 46, cy, 28, ACCENT if d["left_accent"] else rgba(QColor("white"), 0.86))
        x, _, _ = self.text_box(d, w)
        p.setPen(TEXT_DIM if d["dim"] else TEXT)
        top = rect.top() + (self.ROW - self.LINE_H) / 2
        overflow = (n - 1) * self.LINE_H + self.ROW - full      # taller than the screen: keep the newest lines
        p.setClipRect(rect.adjusted(0, 8, 0, -8))
        lay.draw(p, QPointF(rect.left() + x, top - max(0.0, overflow)))
        p.end()

    def circle(self, p: QPainter, cx: float, cy: float, role: str, name: str, live: bool):
        r = self.BTN / 2
        if live:
            lv = max(0.0, min(1.0, self.level))
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.setPen(QPen(rgba(ACCENT, 0.22 + 0.48 * lv), 2))
            rr = r + 2 + 4 * lv
            p.drawEllipse(QPointF(cx, cy), rr, rr)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(ACCENT)
            p.drawEllipse(QPointF(cx, cy), r, r)
            draw_icon(p, role, cx, cy, 26, ON_ACCENT)
        else:
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(BTN_HOVER if self._hover == name else BTN_FILL)
            p.drawEllipse(QPointF(cx, cy), r, r)
            draw_icon(p, role, cx, cy, 26, TEXT)
        self._buttons.append((QRectF(cx - r, cy - r, 2 * r, 2 * r), name))

    def pill(self, p: QPainter, right: float, cy: float, label: str, name: str, style: str, w: float,
             role: str = "") -> float:
        h = self.BTN
        r = QRectF(right - w, cy - h / 2, w, h)
        fg = TEXT
        hover = self._hover == name
        p.setPen(Qt.PenStyle.NoPen)
        if style == "solid":
            p.setBrush(SOLID)
            fg = ON_SOLID
        elif style == "accent":
            p.setBrush(ACCENT.lighter(108) if hover else ACCENT)
            fg = ON_ACCENT
        elif style == "ghost":
            p.setPen(QPen(QColor(255, 255, 255, 56), 1))
            p.setBrush(BTN_FILL if hover else Qt.BrushStyle.NoBrush)
            r = r.adjusted(.5, .5, -.5, -.5)
        elif style == "off":
            p.setBrush(BTN_OFF)
            fg = TEXT_OFF
        else:
            p.setBrush(BTN_HOVER if hover else BTN_FILL)
        p.drawRoundedRect(r, h / 2, h / 2)
        f = _font(16, QFont.Weight.DemiBold)
        tw = QFontMetricsF(f).horizontalAdvance(label)
        p.setFont(f)
        p.setPen(fg)
        total = tw + (28 if role else 0)
        sx = r.left() + (r.width() - total) / 2
        if role:
            draw_icon(p, role, sx + 10, cy, 20, fg)
            sx += 28
        fm = QFontMetricsF(f)
        p.drawText(QPointF(sx, cy + fm.capHeight() / 2), label)
        if style != "off":
            self._buttons.append((r, name))
        return r.left()

    # ------------------------------------------------------------ input
    def hit(self, pos) -> str:
        for rect, name in self._buttons:
            if rect.contains(QPointF(pos)):
                return name
        return ""

    def mouseMoveEvent(self, e):
        h = self.hit(e.position())
        if h != self._hover:
            self._hover = h
            self.update()

    def leaveEvent(self, _):
        if self._hover:
            self._hover = ""
            self.update()

    def mouseReleaseEvent(self, e):
        name = self.hit(e.position())
        if name:
            getattr(self, name).emit()
        else:
            self.panel.emit()


# ---------------------------------------------------------- agent cursor
TRAIL_S = 0.24          # the trail is the path of the last 0.24 s
FADE_S = 0.24           # after a stop the whole trail fades out (ease-out)
RIPPLE_S = 0.45
CURSOR_PX = 44          # the user's own pointer is 24 px
CURSOR_HOTSPOT = {"phosphor": (34 / 256, 34 / 256), "tabler": (3.3 / 24, 3.3 / 24), "tabler-filled": (3.3 / 24, 3.3 / 24)}   # arrow tip, as a fraction of the icon box


class CursorModel:
    """Time-driven state of the agent cursor; the overlay paints it."""

    def __init__(self, start=(200.0, 200.0), seed: int | None = None):
        self.pos = start
        self.path: cp.Path | None = None
        self.path_t0 = 0.0
        self.trail: deque[tuple[float, float, float]] = deque()  # x, y, t
        self.stopped_at: float | None = None
        self.ripples: list[tuple[float, float, float]] = []
        self.rng = random.Random(seed)
        self.n = 0
        self.visible = True
        self.paused = False
        self.on_arrive = None

    def fly(self, target, now: float, style: str | None = None):
        style = style or cp.choose_style(self.rng, self.n)
        self.n += 1
        self.path = cp.plan(self.pos, target, style, self.rng)
        self.path_t0 = now
        self.stopped_at = None

    def click(self, now: float):
        self.ripples.append((self.pos[0], self.pos[1], now))

    def tick(self, now: float):
        if self.path is not None:
            t = now - self.path_t0
            self.pos = self.path.at(t)
            self.trail.append((self.pos[0], self.pos[1], now))
            if t >= self.path.duration:
                self.path = None
                self.stopped_at = now
                if self.on_arrive:
                    self.on_arrive()
        while self.trail and now - self.trail[0][2] > TRAIL_S + FADE_S:
            self.trail.popleft()
        self.ripples = [r for r in self.ripples if now - r[2] < RIPPLE_S]

    def trail_alpha(self, pt_t: float, now: float) -> float:
        """Opacity of a trail point: ages while moving; after a stop the whole
        trail fades out with ease-out instead of disappearing at once."""
        age = (now - pt_t) / TRAIL_S
        a = 0.8 * max(0.0, 1.0 - age) ** 1.3
        if self.stopped_at is not None:
            k = min(1.0, (now - self.stopped_at) / FADE_S)
            a *= 1.0 - cp.ease_out(k)
        return a


def paint_cursor(p: QPainter, m: CursorModel, now: float, label: str = "Waydive"):
    """Agent cursor (design v3): flat accent glyph from the icon set with a
    white outline, a tapering trail of the last 0.24 s, one ripple per click."""
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    # trail: newest segment 8 px wide, tapering to 0 at the tail; no trail while paused
    pts = list(m.trail) if not m.paused else []
    for i in range(1, len(pts)):
        x0, y0, _ = pts[i - 1]
        x1, y1, t1 = pts[i]
        a = m.trail_alpha(t1, now)
        if a <= 0.01:
            continue
        age = min(1.0, (now - t1) / TRAIL_S)
        p.setPen(QPen(rgba(ACCENT, a), max(0.5, 8 * (1 - age)), Qt.PenStyle.SolidLine, Qt.PenCapStyle.FlatCap))
        p.drawLine(QPointF(x0, y0), QPointF(x1, y1))
    # click ripple: one ring, 8 -> 30 px in 0.45 s, ease-out
    for x, y, t in m.ripples:
        k = min(1.0, (now - t) / RIPPLE_S)
        e = cp.ease_out(k)
        rr = 8 + 22 * e
        p.setPen(QPen(rgba(ACCENT, 0.8 * (1 - k)), 2.5 - 1.5 * k))
        p.setBrush(rgba(ACCENT, 0.16 * (1 - k)))
        p.drawEllipse(QPointF(x, y), rr, rr)
    if not m.visible:
        return
    x, y = m.pos
    body = QColor("#8E9198") if m.paused else ACCENT
    size = CURSOR_PX
    hx, hy = CURSOR_HOTSPOT.get(ICON_SET, (0.13, 0.13))
    left, top = x - hx * size, y - hy * size
    dpr = max(1.0, (p.device().devicePixelRatioF() if p.device() else 1.0) * 2)
    role = "agent-cursor" if (ICON_DIR / ICON_SET / "agent-cursor.svg").exists() else "cursor"
    shadow = icon_image(role, size, QColor(0, 0, 0, 97), dpr)
    white = icon_image(role, size, QColor(255, 255, 255), dpr)
    fill = icon_image(role, size, body, dpr)
    p.drawImage(QRectF(left, top + 3, size, size), shadow)
    for dx, dy in ((-2, 0), (2, 0), (0, -2), (0, 2), (-1.4, -1.4), (1.4, -1.4), (-1.4, 1.4), (1.4, 1.4)):
        p.drawImage(QRectF(left + dx, top + dy, size, size), white)   # 2 px white outline
    p.drawImage(QRectF(left, top, size, size), fill)
    # name tag; hidden while it would cover a click target
    if m.path is None and m.ripples:
        return
    text = "Paused" if m.paused else label
    f = _font(13, QFont.Weight.DemiBold)
    p.setFont(f)
    w = QFontMetricsF(f).horizontalAdvance(text) + 22
    tag = QRectF(x + 26, y + 36 - 13, w, 26)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor("#3A3C42") if m.paused else ACCENT)
    p.drawRoundedRect(tag, 13, 13)
    p.setPen(QColor(255, 255, 255) if m.paused else ON_ACCENT)
    p.drawText(tag, Qt.AlignmentFlag.AlignCenter, text)


class CursorDriver(QObject):
    """Owns the cursor model and its 60 fps clock; repaints every overlay
    (one per screen). Coordinates are global (as waydive's)."""
    idle = pyqtSignal()

    def __init__(self):
        super().__init__()
        self.model = cursor_paint_v2.CursorModelV2() if CURSOR_STYLE == "v2" else CursorModel()
        self.overlays: list["CursorOverlay"] = []
        self.t0 = time.monotonic()
        self.timer = QTimer(self, interval=16, timeout=self._tick)
        self.timer.setTimerType(Qt.TimerType.PreciseTimer)
        self.placed = False

    def now(self) -> float:
        return time.monotonic() - self.t0

    def place(self, x: float, y: float):
        self.model.pos = (x, y)
        self.placed = True

    def fly(self, x: float, y: float, click: bool = True, on_arrive=None):
        m = self.model
        m.visible = True

        def arrived():
            m.on_arrive = None
            if click:
                m.click(self.now())
            if on_arrive:
                on_arrive()
        m.on_arrive = arrived
        m.fly((float(x), float(y)), self.now())
        self.timer.start()

    def set_paused(self, on: bool):
        self.model.paused = on
        self._repaint()
        if self.model.visible:
            self.timer.start()   # v2 eases the flight clock and the grey in and out

    def hide_cursor(self):
        self.model.visible = False
        self._repaint()

    def _repaint(self):
        for o in self.overlays:
            o.update()

    def busy(self) -> bool:
        m = self.model
        fading = hasattr(m, "pause_mix") and (0.0 < m.pause_mix < 1.0 or (m.paused and m.pause_mix < 1.0))
        return m.path is not None or bool(m.ripples) or bool(m.trail) or fading

    def _tick(self):
        now = self.now()
        self.model.tick(now)
        if TRACE is not None:   # WAYDIVE_CURSOR_TRACE=file: one line per frame, to check smoothness
            x, y = self.model.pos
            TRACE.write(f"{time.monotonic():.5f} {now:.5f} {x:.2f} {y:.2f} {int(self.model.path is not None)}\n")
        self._repaint()
        if not self.busy():
            self.timer.stop()
            self.idle.emit()


class CursorOverlay(QWidget):
    """Full-screen, click-through layer on one screen (layer-shell overlay on
    Wayland); paints the shared driver's cursor translated to this screen."""

    def __init__(self, driver: CursorDriver, origin: tuple[int, int]):
        super().__init__()
        self.setWindowFlags(Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint
                            | Qt.WindowType.WindowTransparentForInput | Qt.WindowType.Tool)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.driver = driver
        self.origin = origin
        driver.overlays.append(self)

    def paintEvent(self, _):
        p = QPainter(self)
        p.translate(-self.origin[0], -self.origin[1])
        if CURSOR_STYLE == "v2":
            cursor_paint_v2.paint_cursor(p, self.driver.model, self.driver.now())
        else:
            paint_cursor(p, self.driver.model, self.driver.now())
        p.end()
