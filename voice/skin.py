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
import random
import time
from collections import deque

from PyQt6.QtCore import QObject, QPointF, QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import (QBrush, QColor, QFont, QFontMetrics, QLinearGradient, QPainter, QPainterPath,
                         QPen, QRadialGradient)
from PyQt6.QtWidgets import QWidget

import cursor_path as cp

ACCENT = QColor("#7C8CFF")       # Waydive blue-violet: bar accents and the agent cursor
ACCENT_2 = QColor("#B07CFF")
AMBER = QColor("#FFB547")        # paused: the user has the mouse
GREEN = QColor("#4ADE80")
RED = QColor("#FF6B6B")
GLASS = QColor(18, 19, 26, 235)
FG = QColor(240, 242, 255)
DIM = QColor(240, 242, 255, 140)
FONT = "Inter"

STATE_TEXT = {
    "idle": "Řekni, co mám udělat",
    "listening": "Poslouchám",
    "transcribing": "Rozumím…",
    "working": "Pracuji",
    "speaking": "Odpovídám",
    "done": "Hotovo",
    "paused": "Waydive právě pracuje",
    "error": "Něco se nepovedlo",
}


def _font(px: int, weight=QFont.Weight.Normal) -> QFont:
    f = QFont(FONT)
    f.setPixelSize(px)
    f.setWeight(weight)
    return f


# ------------------------------------------------------------------- icons
def icon_mic(p: QPainter, c: QPointF, s: float, color: QColor, slash: bool = False):
    pen = QPen(color, s * 0.11, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
    p.setPen(pen)
    p.setBrush(Qt.BrushStyle.NoBrush)
    w, h = s * 0.36, s * 0.56
    p.drawRoundedRect(QRectF(c.x() - w / 2, c.y() - s * 0.42, w, h), w / 2, w / 2)
    arc = QRectF(c.x() - s * 0.3, c.y() - s * 0.25, s * 0.6, s * 0.5)
    p.drawArc(arc, 200 * 16, 140 * 16)
    p.drawLine(QPointF(c.x(), c.y() + s * 0.25), QPointF(c.x(), c.y() + s * 0.4))
    if slash:
        p.drawLine(QPointF(c.x() - s * 0.38, c.y() - s * 0.38), QPointF(c.x() + s * 0.38, c.y() + s * 0.38))


def icon_speaker(p: QPainter, c: QPointF, s: float, color: QColor, muted: bool):
    pen = QPen(color, s * 0.11, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
    p.setPen(pen)
    body = QPainterPath()
    x, y = c.x() - s * 0.32, c.y()
    body.moveTo(x, y - s * 0.12)
    body.lineTo(x + s * 0.14, y - s * 0.12)
    body.lineTo(x + s * 0.32, y - s * 0.3)
    body.lineTo(x + s * 0.32, y + s * 0.3)
    body.lineTo(x + s * 0.14, y + s * 0.12)
    body.lineTo(x, y + s * 0.12)
    body.closeSubpath()
    p.setBrush(QBrush(color))
    p.drawPath(body)
    p.setBrush(Qt.BrushStyle.NoBrush)
    if muted:
        p.drawLine(QPointF(c.x() + s * 0.12, y - s * 0.14), QPointF(c.x() + s * 0.4, y + s * 0.14))
        p.drawLine(QPointF(c.x() + s * 0.12, y + s * 0.14), QPointF(c.x() + s * 0.4, y - s * 0.14))
    else:
        p.drawArc(QRectF(c.x() - s * 0.1, y - s * 0.2, s * 0.36, s * 0.4), -50 * 16, 100 * 16)
        p.drawArc(QRectF(c.x() - s * 0.16, y - s * 0.34, s * 0.6, s * 0.68), -50 * 16, 100 * 16)


def icon_stop(p: QPainter, c: QPointF, s: float, color: QColor):
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QBrush(color))
    w = s * 0.42
    p.drawRoundedRect(QRectF(c.x() - w / 2, c.y() - w / 2, w, w), s * 0.08, s * 0.08)


# ------------------------------------------------------------------ top bar
class TopBar(QWidget):
    """The pill. `set_state(state, text)`; buttons emit mic/mute/stop/cancel/resume."""
    mic = pyqtSignal()
    mute = pyqtSignal()
    stop = pyqtSignal()
    cancel = pyqtSignal()
    resume = pyqtSignal()
    panel = pyqtSignal()

    H = 56
    PAD = 8      # room for the soft shadow around the pill

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.state = "idle"
        self.text = ""
        self.muted = False
        self.level = 0.0           # 0..1 microphone level, drives the wave
        self.t0 = time.monotonic()
        self.clock = None          # fixed time for renders
        self._buttons: list[tuple[QRectF, str]] = []
        self._hover = ""
        self.setMouseTracking(True)
        self.setFixedSize(self.size_for("idle"))
        self._anim = QTimer(self, interval=16, timeout=self.update)
        self._anim.start()

    @staticmethod
    def size_for(state: str):
        from PyQt6.QtCore import QSize
        return QSize((640 if state == "paused" else 560) + 2 * TopBar.PAD, TopBar.H + TopBar.PAD + 10)

    def now(self) -> float:
        return self.clock if self.clock is not None else time.monotonic() - self.t0

    def set_state(self, state: str, text: str | None = None):
        self.state = state
        if text is not None:
            self.text = text
        self.setFixedSize(self.size_for(state))
        self.update()

    # ---------------------------------------------------------- painting
    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        r = QRectF(self.PAD, 2, self.width() - 2 * self.PAD, self.H)
        rad = r.height() / 2
        # soft shadow
        p.setPen(Qt.PenStyle.NoPen)
        for i, a in ((8, 10), (6, 16), (4, 22), (2, 30)):
            p.setBrush(QColor(0, 0, 0, a))
            p.drawRoundedRect(r.adjusted(-i * 0.5, i * 0.6, i * 0.5, i * 0.9), rad + i * 0.5, rad + i * 0.5)
        p.setBrush(GLASS)
        accent = self.accent()
        border = QLinearGradient(r.topLeft(), r.topRight())
        border.setColorAt(0, QColor(accent.red(), accent.green(), accent.blue(), 150 if self.state != "idle" else 40))
        border.setColorAt(0.5, QColor(255, 255, 255, 28))
        border.setColorAt(1, QColor(255, 255, 255, 18))
        p.setPen(QPen(QBrush(border), 1.2))
        p.drawRoundedRect(r, rad, rad)

        x = r.left() + 14
        self.paint_orb(p, QPointF(x + 14, r.center().y()), accent)
        x += 40
        self._buttons = []
        right = r.right() - 10
        if self.state == "paused":
            right = self.paint_text_button(p, right, "Pokračovat", "resume", accent, filled=True)
            right = self.paint_text_button(p, right - 8, "Zrušit", "cancel", accent, filled=False)
        else:
            for name in ("stop", "mute", "mic"):
                right = self.paint_icon_button(p, right, name, accent)
        # texts
        p.setPen(DIM if self.state != "paused" else AMBER)
        p.setFont(_font(11, QFont.Weight.DemiBold))
        label = STATE_TEXT.get(self.state, self.state).upper() if self.state != "paused" else STATE_TEXT["paused"]
        if self.state == "paused":
            p.setFont(_font(13, QFont.Weight.DemiBold))
            p.drawText(QRectF(x, r.top() + 9, right - x - 10, 20), Qt.AlignmentFlag.AlignVCenter, label)
            p.setPen(DIM)
            p.setFont(_font(12))
            p.drawText(QRectF(x, r.top() + 28, right - x - 10, 18), Qt.AlignmentFlag.AlignVCenter,
                       "Pohnul jsi myší, tak čekám. Myš je tvoje.")
        elif not self.text:
            p.setPen(FG)
            p.setFont(_font(14, QFont.Weight.Medium))
            p.drawText(QRectF(x, r.top(), right - x - 10, r.height()), Qt.AlignmentFlag.AlignVCenter,
                       STATE_TEXT.get(self.state, self.state))
        else:
            p.drawText(QRectF(x, r.top() + 9, right - x - 10, 16), Qt.AlignmentFlag.AlignVCenter, self.spaced(label))
            p.setPen(FG)
            p.setFont(_font(14, QFont.Weight.Medium))
            fm = QFontMetrics(p.font())
            text = fm.elidedText(self.text, Qt.TextElideMode.ElideLeft, int(right - x - 12))
            p.drawText(QRectF(x, r.top() + 25, right - x - 10, 22), Qt.AlignmentFlag.AlignVCenter, text)
        p.end()

    @staticmethod
    def spaced(s: str) -> str:
        return s  # letter spacing via font would be nicer; kept simple

    def accent(self) -> QColor:
        return {"paused": AMBER, "done": GREEN, "error": RED}.get(self.state, ACCENT)

    def paint_orb(self, p: QPainter, c: QPointF, accent: QColor):
        t = self.now()
        s = self.state
        if s == "listening":
            # live wave: 5 bars, height from the mic level and a little motion
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(accent)
            for i in range(5):
                k = 0.35 + 0.65 * abs(math.sin(t * 6 + i * 1.3)) * (0.4 + self.level)
                h = 6 + 18 * min(1.0, k)
                p.drawRoundedRect(QRectF(c.x() - 13 + i * 6, c.y() - h / 2, 3.2, h), 1.6, 1.6)
            return
        g = QRadialGradient(c, 16)
        g.setColorAt(0, QColor(accent.red(), accent.green(), accent.blue(), 90))
        g.setColorAt(1, QColor(accent.red(), accent.green(), accent.blue(), 0))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QBrush(g))
        p.drawEllipse(c, 16, 16)
        if s in ("working", "transcribing", "paused"):
            # a comet running round the ring
            speed = 0.0 if s == "paused" else 1.6
            a0 = (t * speed * 360) % 360
            for i in range(14):
                col = QColor(accent)
                col.setAlpha(int(255 * (1 - i / 14)))
                p.setPen(QPen(col, 2.6, cap=Qt.PenCapStyle.RoundCap))
                p.drawArc(QRectF(c.x() - 10, c.y() - 10, 20, 20), int(-(a0 - i * 12) * 16), int(-10 * 16))
            if s == "paused":
                p.setPen(QPen(AMBER, 2.4, cap=Qt.PenCapStyle.RoundCap))
                p.drawLine(QPointF(c.x() - 2.5, c.y() - 4), QPointF(c.x() - 2.5, c.y() + 4))
                p.drawLine(QPointF(c.x() + 2.5, c.y() - 4), QPointF(c.x() + 2.5, c.y() + 4))
        elif s == "done":
            p.setPen(QPen(GREEN, 2.6, cap=Qt.PenCapStyle.RoundCap, join=Qt.PenJoinStyle.RoundJoin))
            path = QPainterPath(QPointF(c.x() - 6, c.y()))
            path.lineTo(c.x() - 1.5, c.y() + 4.5)
            path.lineTo(c.x() + 6.5, c.y() - 4.5)
            p.drawPath(path)
        elif s == "speaking":
            p.setPen(QPen(accent, 2.2, cap=Qt.PenCapStyle.RoundCap))
            for i, rr in enumerate((5, 9)):
                a = int(255 * (0.5 + 0.5 * math.sin(t * 5 - i)))
                col = QColor(accent)
                col.setAlpha(a)
                p.setPen(QPen(col, 2.2, cap=Qt.PenCapStyle.RoundCap))
                p.drawArc(QRectF(c.x() - rr, c.y() - rr, 2 * rr, 2 * rr), -45 * 16, 90 * 16)
            p.setBrush(accent)
            p.setPen(Qt.PenStyle.NoPen)
            p.drawEllipse(QPointF(c.x() - 3, c.y()), 2.5, 2.5)
        else:  # idle / error: a calm dot
            p.setBrush(accent)
            p.drawEllipse(c, 4.5, 4.5)

    def paint_icon_button(self, p: QPainter, right: float, name: str, accent: QColor) -> float:
        d = 34
        rect = QRectF(right - d, 2 + (self.H - d) / 2, d, d)
        active = (name == "mic" and self.state == "listening") or (name == "mute" and self.muted)
        hot = name == "stop" and self.state in ("working", "listening", "transcribing", "speaking")
        if active:
            p.setBrush(QColor(accent.red(), accent.green(), accent.blue(), 60))
        elif hot:
            p.setBrush(QColor(255, 107, 107, 46))
        else:
            p.setBrush(QColor(255, 255, 255, 22 if self._hover == name else 12))
        p.setPen(Qt.PenStyle.NoPen)
        p.drawEllipse(rect)
        c = rect.center()
        col = accent if active else (RED if hot else FG)
        if name == "mic":
            icon_mic(p, c, 18, col)
        elif name == "mute":
            icon_speaker(p, c, 18, col if not self.muted else DIM, self.muted)
        else:
            icon_stop(p, c, 18, col)
        self._buttons.append((rect, name))
        return right - d - 6

    def paint_text_button(self, p: QPainter, right: float, label: str, name: str, accent: QColor, filled: bool) -> float:
        p.setFont(_font(13, QFont.Weight.DemiBold))
        w = QFontMetrics(p.font()).horizontalAdvance(label) + 28
        rect = QRectF(right - w, 2 + (self.H - 32) / 2, w, 32)
        p.setPen(Qt.PenStyle.NoPen if filled else QPen(QColor(255, 255, 255, 60), 1))
        p.setBrush(accent if filled else QColor(255, 255, 255, 10))
        p.drawRoundedRect(rect, 16, 16)
        p.setPen(QColor(25, 20, 10) if filled else FG)
        p.drawText(rect, Qt.AlignmentFlag.AlignCenter, label)
        self._buttons.append((rect, name))
        return right - w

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

    def mouseReleaseEvent(self, e):
        name = self.hit(e.position())
        if name:
            getattr(self, name).emit()
        else:
            self.panel.emit()


# ---------------------------------------------------------- agent cursor
TRAIL_S = 0.45          # how long a trail point lives while moving
FADE_S = 0.6            # trail fade after the cursor stops (ease-out)
RIPPLE_S = 0.55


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
        a = max(0.0, 1.0 - age)
        if self.stopped_at is not None:
            k = min(1.0, (now - self.stopped_at) / FADE_S)
            a *= 1.0 - cp.ease_out(k)
        return a


def paint_cursor(p: QPainter, m: CursorModel, now: float, label: str = "Waydive"):
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    p.setOpacity(0.45 if m.paused else 1.0)  # the user has the mouse: Waydive steps back
    # trail: a tapering ribbon of segments, newest the widest
    pts = list(m.trail)
    for i in range(1, len(pts)):
        x0, y0, _ = pts[i - 1]
        x1, y1, t1 = pts[i]
        a = m.trail_alpha(t1, now)
        if a <= 0.01:
            continue
        frac = i / len(pts)
        col = QColor(ACCENT)
        col = QColor.fromRgbF(ACCENT.redF() * (1 - frac) + ACCENT_2.redF() * frac,
                              ACCENT.greenF() * (1 - frac) + ACCENT_2.greenF() * frac,
                              ACCENT.blueF() * (1 - frac) + ACCENT_2.blueF() * frac, a)
        glow = QColor(col)
        glow.setAlphaF(a * 0.22)
        p.setPen(QPen(glow, 6 + 14 * frac * a, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
        p.drawLine(QPointF(x0, y0), QPointF(x1, y1))
        p.setPen(QPen(col, 2.5 + 5 * frac * a, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
        p.drawLine(QPointF(x0, y0), QPointF(x1, y1))
    # click ripples
    for x, y, t in m.ripples:
        k = (now - t) / RIPPLE_S
        for j, delay in enumerate((0.0, 0.18)):
            kk = (k - delay) / (1 - delay)
            if kk <= 0:
                continue
            e = cp.ease_out(min(1.0, kk))
            col = QColor(ACCENT if j == 0 else ACCENT_2)
            col.setAlphaF(max(0.0, 1 - e))
            fill = QColor(col)
            fill.setAlphaF(max(0.0, 0.18 * (1 - e)))
            p.setPen(QPen(col, 4 * (1 - e) + 1))
            p.setBrush(fill if j == 0 else Qt.BrushStyle.NoBrush)
            p.drawEllipse(QPointF(x, y), 6 + 34 * e, 6 + 34 * e)
        fl = max(0.0, 1 - k * 3)
        if fl > 0:
            col = QColor(255, 255, 255)
            col.setAlphaF(0.7 * fl)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(col)
            p.drawEllipse(QPointF(x, y), 7 * fl + 2, 7 * fl + 2)
    if not m.visible:
        return
    x, y = m.pos
    # glow
    g = QRadialGradient(QPointF(x + 6, y + 9), 26)
    g.setColorAt(0, QColor(ACCENT.red(), ACCENT.green(), ACCENT.blue(), 110))
    g.setColorAt(1, QColor(ACCENT.red(), ACCENT.green(), ACCENT.blue(), 0))
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QBrush(g))
    p.drawEllipse(QPointF(x + 6, y + 9), 26, 26)
    # arrow, tip exactly on the click point
    arrow = QPainterPath(QPointF(x, y))
    for dx, dy in ((0, 22), (6, 16.5), (10, 25.5), (14, 23.5), (10, 15), (18, 15)):
        arrow.lineTo(x + dx, y + dy)
    arrow.closeSubpath()
    grad = QLinearGradient(QPointF(x, y), QPointF(x + 16, y + 24))
    grad.setColorAt(0, ACCENT)
    grad.setColorAt(1, ACCENT_2)
    p.setPen(QPen(QColor(255, 255, 255), 1.6, join=Qt.PenJoinStyle.RoundJoin))
    p.setBrush(QBrush(grad))
    p.drawPath(arrow)
    # name tag
    p.setFont(_font(11, QFont.Weight.DemiBold))
    w = QFontMetrics(p.font()).horizontalAdvance(label) + 16
    tag = QRectF(x + 18, y + 22, w, 20)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QBrush(grad))
    p.drawRoundedRect(tag, 10, 10)
    p.setPen(QColor(255, 255, 255))
    p.drawText(tag, Qt.AlignmentFlag.AlignCenter, label)


class CursorDriver(QObject):
    """Owns the cursor model and its 60 fps clock; repaints every overlay
    (one per screen). Coordinates are global (as waydive's)."""
    idle = pyqtSignal()

    def __init__(self):
        super().__init__()
        self.model = CursorModel()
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

    def hide_cursor(self):
        self.model.visible = False
        self._repaint()

    def _repaint(self):
        for o in self.overlays:
            o.update()

    def busy(self) -> bool:
        m = self.model
        return m.path is not None or bool(m.ripples) or bool(m.trail)

    def _tick(self):
        self.model.tick(self.now())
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
        paint_cursor(p, self.driver.model, self.driver.now())
        p.end()
