"""Make a Qt window a wlr-layer-shell surface (KDE Plasma 6) through
LayerShellQt, called with ctypes because it has no Python binding.

Must be called before the window is shown. Off Wayland (or without the
library) it does nothing and returns False; the caller then falls back to an
ordinary always-on-top window.
"""
from __future__ import annotations

import ctypes
import ctypes.util

from PyQt6 import sip
from PyQt6.QtGui import QGuiApplication

# enums from LayerShellQt/window.h
LAYER_BACKGROUND, LAYER_BOTTOM, LAYER_TOP, LAYER_OVERLAY = 0, 1, 2, 3
ANCHOR_TOP, ANCHOR_BOTTOM, ANCHOR_LEFT, ANCHOR_RIGHT = 1, 2, 4, 8
KEYBOARD_NONE, KEYBOARD_EXCLUSIVE, KEYBOARD_ON_DEMAND = 0, 1, 2

_SYMS = {
    "get": "_ZN12LayerShellQt6Window3getEP7QWindow",
    "layer": "_ZN12LayerShellQt6Window8setLayerENS0_5LayerE",
    "anchors": "_ZN12LayerShellQt6Window10setAnchorsE6QFlagsINS0_6AnchorEE",
    "keyboard": "_ZN12LayerShellQt6Window24setKeyboardInteractivityENS0_21KeyboardInteractivityE",
    "zone": "_ZN12LayerShellQt6Window16setExclusiveZoneEi",
    "margins": "_ZN12LayerShellQt6Window10setMarginsERK8QMargins",
    "activate": "_ZN12LayerShellQt6Window17setActivateOnShowEb",
    "screen": "_ZN12LayerShellQt6Window9setScreenEP7QScreen",
}
_lib = None


def _load():
    global _lib
    if _lib is None:
        name = ctypes.util.find_library("LayerShellQtInterface") or "libLayerShellQtInterface.so.6"
        try:
            lib = ctypes.CDLL(name)
            fns = {k: getattr(lib, v) for k, v in _SYMS.items()}
        except (OSError, AttributeError):
            _lib = False
            return None
        fns["get"].restype = ctypes.c_void_p
        fns["get"].argtypes = [ctypes.c_void_p]
        for k in ("layer", "anchors", "keyboard", "zone"):
            fns[k].argtypes = [ctypes.c_void_p, ctypes.c_int]
        fns["activate"].argtypes = [ctypes.c_void_p, ctypes.c_bool]
        fns["margins"].argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        fns["screen"].argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        _lib = fns
    return _lib or None


def available() -> bool:
    return QGuiApplication.platformName() == "wayland" and _load() is not None


def make_layer(widget, *, layer: int, anchors: int, keyboard: int = KEYBOARD_NONE, zone: int = 0,
               margins: tuple[int, int, int, int] = (0, 0, 0, 0), screen=None, activate: bool = False) -> bool:
    if not available():
        return False
    f = _load()
    widget.winId()  # creates the QWindow
    qwin = widget.windowHandle()
    if qwin is None:
        return False
    w = f["get"](ctypes.c_void_p(sip.unwrapinstance(qwin)))
    if not w:
        return False
    f["layer"](w, layer)
    f["anchors"](w, anchors)
    f["keyboard"](w, keyboard)
    f["zone"](w, zone)
    m = (ctypes.c_int * 4)(*margins)  # QMargins: left, top, right, bottom
    f["margins"](w, ctypes.cast(m, ctypes.c_void_p))
    f["activate"](w, activate)
    if screen is not None:
        f["screen"](w, ctypes.c_void_p(sip.unwrapinstance(screen)))
    return True
