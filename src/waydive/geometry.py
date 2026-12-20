"""Coordinate spaces.

Three spaces matter on KDE Plasma (Wayland) with fractional scaling:

* **global logical** - KWin's compositor space, shared by all outputs. The
  pointer position (``kdotool getmouselocation``) and window geometry
  (``kdotool getwindowgeometry``) use it. Every action ends up here.
* **window-local logical** - what AT-SPI reports on Wayland. A Qt client does
  not know where its window sits, so even ``CoordType.SCREEN`` extents come
  back relative to the window's client area (observed on Plasma 6.8: the
  frame reported (0, 0) while KWin placed the window at (446, 286)).
* **image pixels** - screenshots from Spectacle are in physical pixels, i.e.
  logical size times the output scale (1.25 on the reference machine).

All conversions live here so they can be unit tested without a desktop.
"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Rect:
    x: float
    y: float
    w: float
    h: float

    @property
    def center(self) -> tuple[int, int]:
        return round(self.x + self.w / 2), round(self.y + self.h / 2)

    @property
    def empty(self) -> bool:
        return self.w <= 0 or self.h <= 0

    def contains(self, px: float, py: float) -> bool:
        return self.x <= px < self.x + self.w and self.y <= py < self.y + self.h

    def translate(self, dx: float, dy: float) -> "Rect":
        return Rect(self.x + dx, self.y + dy, self.w, self.h)


@dataclass(frozen=True)
class WindowFrame:
    """Where a window's client area sits in global logical space.

    ``frame`` comes from KWin (includes decorations). ``client_height`` is the
    height AT-SPI reports for the toplevel frame. Breeze draws a titlebar but
    no side or bottom borders by default, so the difference is the titlebar
    height. This is a heuristic (unverified for themes with side borders);
    when KWin exposes client geometry directly, prefer that.
    """

    frame: Rect
    client_width: float | None = None
    client_height: float | None = None

    @property
    def client_origin(self) -> tuple[float, float]:
        top = 0.0
        left = 0.0
        if self.client_height is not None and self.client_height > 0:
            top = max(0.0, self.frame.h - self.client_height)
        if self.client_width is not None and self.client_width > 0:
            left = max(0.0, (self.frame.w - self.client_width) / 2)
        return self.frame.x + left, self.frame.y + top

    def local_to_global(self, r: Rect) -> Rect:
        ox, oy = self.client_origin
        return r.translate(ox, oy)


def image_to_logical(px: float, py: float, scale: float) -> tuple[float, float]:
    """Physical image pixels -> logical pixels of the same captured area."""
    if scale <= 0:
        raise ValueError("scale must be positive")
    return px / scale, py / scale


def norm1000_to_pixels(nx: float, ny: float, width: float, height: float) -> tuple[float, float]:
    """Qwen-VL style 0..1000 grid -> pixels of the image that was sent."""
    return nx / 1000.0 * width, ny / 1000.0 * height


def image_point_to_global(
    px: float,
    py: float,
    *,
    sent_size: tuple[int, int],
    captured_logical: Rect,
) -> tuple[int, int]:
    """Point in the image the model saw -> global logical coordinates.

    ``sent_size`` is the size of the (possibly resized) image sent to the
    model; ``captured_logical`` is the area it shows in global logical space.
    Resizing and output scale are both absorbed by this single ratio.
    """
    sw, sh = sent_size
    if sw <= 0 or sh <= 0:
        raise ValueError("sent_size must be positive")
    gx = captured_logical.x + px * captured_logical.w / sw
    gy = captured_logical.y + py * captured_logical.h / sh
    return round(gx), round(gy)


def smart_resize(width: int, height: int, *, factor: int = 28,
                 min_pixels: int = 56 * 56, max_pixels: int = 1280 * 28 * 28) -> tuple[int, int]:
    """Qwen2-VL / UI-TARS reference resize: both sides multiples of ``factor``
    with total pixels in [min_pixels, max_pixels], aspect ratio kept.

    Sending an image already at this size means the runtime should not
    resize again, so absolute coordinates from UI-TARS map 1:1.
    """
    import math

    if width <= 0 or height <= 0:
        raise ValueError("size must be positive")
    h_bar = max(factor, round(height / factor) * factor)
    w_bar = max(factor, round(width / factor) * factor)
    if h_bar * w_bar > max_pixels:
        beta = math.sqrt((height * width) / max_pixels)
        h_bar = max(factor, math.floor(height / beta / factor) * factor)
        w_bar = max(factor, math.floor(width / beta / factor) * factor)
    elif h_bar * w_bar < min_pixels:
        beta = math.sqrt(min_pixels / (height * width))
        h_bar = math.ceil(height * beta / factor) * factor
        w_bar = math.ceil(width * beta / factor) * factor
    return w_bar, h_bar
