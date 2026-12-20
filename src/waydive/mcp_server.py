"""MCP server exposing the desktop to Claude Code (stdio).

Register it yourself (nothing is added to your config automatically)::

    claude mcp add --scope user waydive -- /path/to/waydive/.venv/bin/waydive-mcp

Loading the server does nothing to the desktop; AT-SPI is switched on at the
first tool call and restored when the server exits.

Set ``WAYDIVE_DRY_RUN=1`` to try it without any input reaching the desktop.

Tools return the compact AT-SPI element list after each action, so the
model can usually continue without a separate ``observe`` call.
"""

from __future__ import annotations

import atexit
import os
import signal
import sys
import threading

from mcp.server.mcpserver import Image, MCPServer

from .atspi import A11yBus
from .controller import ActionDenied, Desktop

INSTRUCTIONS = """\
Controls the user's KDE Plasma (Wayland) desktop.
Last resort, not the default path: use it only when the job cannot be done
through a CLI, an API, files or a browser tool, and the user asked for it or
it clearly pays off. It moves the real mouse and keyboard.
Prefer `observe` (accessibility tree) over `screenshot`: it is faster and gives
element ids. Act by element id; use x/y only for things missing from the tree.
Some actions (terminals, password fields, payments) pop up a confirmation for
the human; if it is denied, do not retry the same action - ask the user.
"""

server = MCPServer("waydive", instructions=INSTRUCTIONS)
_desktop: Desktop | None = None
_bus = A11yBus()
_init_lock = threading.Lock()


def desktop() -> Desktop:
    """Created on the first tool call, not at startup: merely loading the
    server (every Claude Code session does) leaves AT-SPI untouched.

    Tools run in worker threads, so this must not touch signals (main thread
    only); the SIGTERM handler is installed in ``main``.
    """
    global _desktop
    with _init_lock:
        if _desktop is None:
            _bus.__enter__()
            atexit.register(_bus.__exit__, None, None, None)
            _desktop = Desktop(dry_run=os.environ.get("WAYDIVE_DRY_RUN") == "1")
    return _desktop


def _after(detail: str, observe_after: bool) -> str:
    if not observe_after:
        return detail
    d = desktop()
    try:
        snap = d.observe()
        return f"{detail}\n\n{snap.render(limit=150)}"
    except Exception as e:  # window may be gone, etc.
        return f"{detail}\n\n(observe failed: {e})"


def _guarded(fn, *args, observe_after: bool = True, **kw) -> str:
    try:
        res = fn(*args, **kw)
    except ActionDenied as e:
        return f"NOT DONE: {e}"
    return _after(res.detail, observe_after)


@server.tool()
def observe(max_elements: int = 150) -> str:
    """List visible elements of the active window: [id] role 'name' {state} actions @(x,y)."""
    return desktop().observe().render(limit=max_elements)


@server.tool()
def screenshot() -> Image:
    """Screenshot of the active window (fallback when the tree is empty or unclear).
    To click something seen only here, use click_in_screenshot with image pixels."""
    cap = desktop().screenshot()
    return Image(data=cap.png, format="png")


@server.tool()
def click_in_screenshot(x: int, y: int, double: bool = False) -> str:
    """Click a pixel of the LAST screenshot (for things missing from the tree).
    x,y are pixels of that image; they are converted to screen coordinates."""
    from .geometry import image_point_to_global

    d = desktop()
    cap = d.last_capture
    if cap is None:
        return "NOT DONE: take a screenshot first"
    gx, gy = image_point_to_global(x, y, sent_size=cap.size, captured_logical=cap.area)
    return _guarded(d.click, None, gx, gy, count=2 if double else 1)


@server.tool()
def click(element: int | None = None, x: int | None = None, y: int | None = None,
          button: str = "left", double: bool = False) -> str:
    """Click an element from the last observation (preferred) or global logical x,y."""
    return _guarded(desktop().click, element, x, y, button=button, count=2 if double else 1)


@server.tool()
def type_text(text: str, element: int | None = None, submit: bool = False) -> str:
    """Type text into an element (or the focused widget). submit=True presses Enter after."""
    return _guarded(desktop().type_text, text, element, submit=submit)


@server.tool()
def press_key(combo: str) -> str:
    """Press a key or combination, e.g. 'enter', 'ctrl+l', 'alt+tab', 'ctrl+shift+t'."""
    return _guarded(desktop().key, combo)


@server.tool()
def scroll(amount: int, element: int | None = None, x: int | None = None, y: int | None = None) -> str:
    """Scroll by wheel notches (positive = down) over an element or point."""
    return _guarded(desktop().scroll, amount, element, x, y)


@server.tool()
def launch_app(desktop_id: str) -> str:
    """Start an application by .desktop id, e.g. 'org.kde.dolphin', 'systemsettings'."""
    return _guarded(desktop().launch, desktop_id, observe_after=False)


@server.tool()
def open_path(path: str) -> str:
    """Open a folder or document in its default application (no executables)."""
    return _guarded(desktop().open_path, path, observe_after=False)


@server.tool()
def focus_window(pattern: str, by: str = "class") -> str:
    """Bring a window to front by class ('dolphin') or title regex (by='name')."""
    res = desktop().focus_window(pattern, by=by)
    return _after(res.detail, res.ok)


def main() -> None:
    # Restore the a11y switch also when the client terminates us.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    server.run("stdio")


if __name__ == "__main__":
    main()
