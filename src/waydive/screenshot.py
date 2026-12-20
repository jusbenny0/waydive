"""Screenshot fallback through Spectacle.

On Plasma 6 the KWin ``ScreenShot2`` D-Bus interface is restricted to
authorised desktop files and ``grim`` is unsupported (no wlr screencopy), so
the CLI of Spectacle - which is authorised - is used:
``spectacle -b -n -S -a -o FILE`` (background, no notification, no shadow,
active window, decorations included).
Measured: about 0.39 s per capture.

Images come in physical pixels (logical size x output scale). The
:class:`Capture` keeps the logical rectangle it shows, so a point in any
resized copy can be mapped back to global coordinates with
:func:`waydive.geometry.image_point_to_global`.
"""

from __future__ import annotations

import io
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

from .geometry import Rect


@dataclass
class Capture:
    png: bytes                 # image as sent to a model (possibly resized)
    size: tuple[int, int]      # size of ``png``
    raw_size: tuple[int, int]  # physical capture size
    area: Rect                 # global logical rectangle shown in the image

    @property
    def scale(self) -> float:
        return self.raw_size[0] / self.area.w if self.area.w else 1.0


def _spectacle(mode_flag: str) -> bytes:
    with tempfile.TemporaryDirectory(prefix="waydive-") as tmp:
        out = Path(tmp) / "shot.png"
        subprocess.run(["spectacle", "-b", "-n", "-S", mode_flag, "-o", str(out)],
                       capture_output=True, timeout=15, check=True)
        return out.read_bytes()


def resize_png(data: bytes, target: tuple[int, int] | None = None,
               max_side: int | None = None) -> tuple[bytes, tuple[int, int], tuple[int, int]]:
    from PIL import Image

    img = Image.open(io.BytesIO(data))
    raw = img.size
    if target is None and max_side and max(raw) > max_side:
        k = max_side / max(raw)
        target = (max(1, round(raw[0] * k)), max(1, round(raw[1] * k)))
    if target and target != raw:
        img = img.convert("RGB").resize(target, Image.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, format="PNG", optimize=False)
    return buf.getvalue(), img.size, raw


class CaptureMismatch(RuntimeError):
    pass


def check_scale(raw: tuple[int, int], area: Rect, tolerance: float = 0.03) -> float:
    """The capture must be the logical area times one uniform scale.

    If x and y scales differ, the image does not show exactly ``area`` (a
    shadow, missing decoration, wrong window) and every point mapped from it
    would be off - fail loudly instead of clicking in the wrong place.
    """
    if area.w <= 0 or area.h <= 0:
        raise CaptureMismatch("empty capture area")
    sx, sy = raw[0] / area.w, raw[1] / area.h
    if abs(sx - sy) > tolerance * max(sx, sy) or not 0.5 <= sx <= 4:
        raise CaptureMismatch(
            f"screenshot {raw[0]}x{raw[1]} does not match window {area.w:g}x{area.h:g} "
            f"(scale x {sx:.3f}, y {sy:.3f})")
    return sx


def capture_active_window(frame: Rect, *, target: tuple[int, int] | None = None,
                          max_side: int | None = 1280) -> Capture:
    """Capture the active window. ``frame`` is its KWin frame geometry.

    Decorations are included and shadows excluded (``-S``), so the image
    should cover exactly the KWin frame; :func:`check_scale` enforces it.
    (Not yet verified on a live capture.)
    """
    png, size, raw = resize_png(_spectacle("-a"), target, max_side)
    check_scale(raw, frame)
    return Capture(png, size, raw, frame)


def capture_screen(desktop: Rect, *, target: tuple[int, int] | None = None,
                   max_side: int | None = 1600) -> Capture:
    """Capture all outputs. ``desktop`` is the union of output geometries."""
    png, size, raw = resize_png(_spectacle("-f"), target, max_side)
    return Capture(png, size, raw, desktop)
