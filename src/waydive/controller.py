"""High-level desktop control: observe, act, with safety checks and audit.

Every acting method goes through :meth:`Desktop._guard`, which runs the
safety policy, asks the human when needed (blocking) and writes the audit
log. ``dry_run=True`` performs perception but turns actions into log entries.
"""

from __future__ import annotations

import os
import stat
import functools
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path

from . import atspi
from .audit import AuditLog
from .input import Keyboard, Pointer, is_ascii_typable
from .kwin import KWin, WindowInfo
from .safety import ActionContext, Confirmer, assess, default_confirmer
from .screenshot import Capture, capture_active_window

# Roles where the AT-SPI action means "activate" (safe to use instead of a
# pointer click). For list items "Toggle" only selects, so they get a click.
ACTION_ROLES = {"push button", "button", "toggle button", "check box", "radio button",
                "menu item", "check menu item", "radio menu item", "page tab", "link"}


class ActionDenied(Exception):
    pass


def exclusive(fn):
    """One action at a time. While an action (or its confirmation dialog) is in
    progress, any concurrent action is refused instead of queued, so a model
    cannot act - or click the dialog - before the human answers.
    MCP 2.x runs sync tools in worker threads, so this matters."""

    @functools.wraps(fn)
    def wrapper(self, *args, **kwargs):
        if not self._action_lock.acquire(blocking=False):
            raise ActionDenied("another action or a confirmation is still pending")
        try:
            return fn(self, *args, **kwargs)
        finally:
            self._action_lock.release()

    return wrapper


@dataclass
class Result:
    ok: bool
    detail: str
    seconds: float


class Desktop:
    def __init__(self, *, dry_run: bool = False, confirmer: Confirmer | None = None,
                 audit: AuditLog | None = None, kwin: KWin | None = None):
        self.dry_run = dry_run
        self.kwin = kwin or KWin()
        self.pointer = Pointer(self.kwin)
        self.keyboard = Keyboard()
        self.confirmer = confirmer or default_confirmer()
        self.audit = audit or AuditLog()
        self.last: atspi.Snapshot | None = None
        self.last_window: WindowInfo | None = None
        self._action_lock = threading.Lock()
        self.last_capture: Capture | None = None

    # ------------------------------------------------------------ perception

    def observe(self, max_nodes: int = 400) -> atspi.Snapshot:
        t = time.perf_counter()
        win = self.kwin.active_window()
        snap = atspi.snapshot(win, max_nodes=max_nodes)
        snap.window_id = win.id
        self.last, self.last_window = snap, win
        self.audit.write("observe", window=win.title, app=snap.app, nodes=len(snap.nodes),
                         seconds=round(time.perf_counter() - t, 3))
        return snap

    def screenshot(self, *, target: tuple[int, int] | None = None, max_side: int | None = 1280) -> Capture:
        t = time.perf_counter()
        win = self.kwin.active_window()
        self.last_window = win
        cap = capture_active_window(win.frame, target=target, max_side=max_side)
        self.last_capture = cap
        self.audit.write("screenshot", window=win.title, size=cap.size,
                         seconds=round(time.perf_counter() - t, 3))
        return cap

    # --------------------------------------------------------------- helpers

    def _node(self, element: int) -> atspi.Node:
        if self.last is None:
            raise ValueError("observe first: element ids come from the last observation")
        self._check_fresh()
        return self.last.by_id(element)

    def _check_fresh(self) -> None:
        """Element ids and positions are only valid for the window they came from."""
        win = self.last_window
        if self.last is not None and win is not None and self.last.window_id \
                and win.id != self.last.window_id:
            raise ValueError("the active window changed since the last observation; observe again")

    def _current_snapshot(self) -> atspi.Snapshot | None:
        win = self.last_window
        if self.last is None or win is None or self.last.window_id != win.id:
            return None
        return self.last

    def _node_at(self, x: int, y: int) -> atspi.Node | None:
        """Smallest element of the last observation containing (x, y), for safety checks."""
        snap = self._current_snapshot()
        if snap is None:
            return None
        hits = [n for n in snap.nodes if n.bbox.contains(x, y)]
        return min(hits, key=lambda n: n.bbox.w * n.bbox.h) if hits else None

    def _focused(self) -> atspi.Node | None:
        snap = self._current_snapshot()
        if snap is None:
            return None
        return next((n for n in snap.nodes if "focused" in n.states), None)

    def _ctx(self, kind: str, description: str, node: atspi.Node | None = None,
             text: str = "", key: str = "") -> ActionContext:
        win = self.last_window
        return ActionContext(kind=kind, description=description,
                             window_title=win.title if win else "",
                             window_class=win.wm_class if win else "",
                             target_role=node.role if node else "",
                             target_name=node.name if node else "",
                             text=text, key=key)

    def _guard(self, ctx: ActionContext) -> None:
        verdict = assess(ctx)
        if verdict.needs_confirmation:
            self.audit.write("confirm_asked", kind=ctx.kind, description=ctx.description,
                             reasons=verdict.reasons)
            ok = self.confirmer.confirm(ctx, verdict)
            self.audit.write("confirm_answer", kind=ctx.kind, allowed=ok)
            if not ok:
                raise ActionDenied(f"denied by user ({', '.join(verdict.reasons)})")

    def _refresh_window(self) -> None:
        try:
            self.last_window = self.kwin.active_window()
        except Exception:
            pass

    def _done(self, kind: str, t0: float, detail: str, **fields) -> Result:
        dt = time.perf_counter() - t0
        self.audit.write(kind, detail=detail, dry_run=self.dry_run, seconds=round(dt, 3), **fields)
        return Result(True, detail, dt)

    # ---------------------------------------------------------------- actions

    @exclusive
    def click(self, element: int | None = None, x: int | None = None, y: int | None = None,
              *, button: str = "left", count: int = 1) -> Result:
        t0 = time.perf_counter()
        self._refresh_window()
        node = self._node(element) if element is not None else None
        if node is not None:
            x, y = node.bbox.center
            desc = f"{'double-' if count == 2 else ''}{button} click on {node.role} {node.name!r} at ({x},{y})"
        elif x is not None and y is not None:
            desc = f"{button} click at ({x},{y})"
            target = self._node_at(int(x), int(y))
            if target is not None:
                desc += f" (on {target.role} {target.name!r})"
            self._guard(self._ctx("click", desc, target))
            if self.dry_run:
                return self._done("click", t0, "dry-run: " + desc)
            self.pointer.click(int(x), int(y), button, count)
            return self._done("click", t0, desc, method="pointer")
        else:
            raise ValueError("click needs an element id or x and y")
        self._guard(self._ctx("click", desc, node))
        if self.dry_run:
            return self._done("click", t0, "dry-run: " + desc)
        if node is not None and button == "left" and count == 1 and node.role in ACTION_ROLES:
            used = atspi.do_default_action(node)
            if used:
                return self._done("click", t0, f"{desc} via AT-SPI action {used}", method="atspi")
        self.pointer.click(int(x), int(y), button, count)
        return self._done("click", t0, desc, method="pointer")

    @exclusive
    def type_text(self, text: str, element: int | None = None, *, submit: bool = False,
                  method: str = "auto") -> Result:
        """Type into ``element`` (or the focused widget).

        ``auto``: AT-SPI ``insert_text`` when the element is editable,
        otherwise clipboard paste (works with any keyboard layout and with
        diacritics). ``paste``: always clipboard (replaces a selection, unlike
        ``insert_text``). ``keys``: ydotool ``type`` (ASCII only, US layout).
        """
        t0 = time.perf_counter()
        self._refresh_window()
        node = self._node(element) if element is not None else None
        target = node or self._focused()
        where = f"{node.role} {node.name!r}" if node else "focused widget"
        desc = f"type {len(text)} characters into {where}" + (" and press Enter" if submit else "")
        self._guard(self._ctx("type", desc, target, text=text))
        if self.dry_run:
            return self._done("type", t0, "dry-run: " + desc, text=text)
        used = None
        if node is not None:
            if not atspi.grab_focus(node):
                cx, cy = node.bbox.center
                self.pointer.click(cx, cy)
            if method == "auto" and node.editable and atspi.insert_text(node, text):
                used = "atspi"
        if used is None:
            if method == "keys" and is_ascii_typable(text):
                self.keyboard.type_ascii(text)
                used = "keys"
            else:
                terminal = bool(self.last_window and "konsole" in self.last_window.wm_class.lower())
                self.keyboard.paste(text, terminal=terminal)
                used = "paste"
        if submit:
            self.keyboard.key("enter")
        return self._done("type", t0, f"{desc} via {used}", text=text, method=used)

    @exclusive
    def key(self, combo: str) -> Result:
        t0 = time.perf_counter()
        self._refresh_window()
        desc = f"press {combo}"
        self._guard(self._ctx("key", desc, self._focused(), key=combo))
        if self.dry_run:
            return self._done("key", t0, "dry-run: " + desc)
        self.keyboard.key(combo)
        return self._done("key", t0, desc)

    @exclusive
    def scroll(self, amount: int, element: int | None = None, x: int | None = None,
               y: int | None = None) -> Result:
        t0 = time.perf_counter()
        self._refresh_window()
        node = self._node(element) if element is not None else None
        if node is not None:
            x, y = node.bbox.center
        if x is None or y is None:
            raise ValueError("scroll needs an element id or x and y")
        node = node or self._node_at(int(x), int(y))
        desc = f"scroll {amount} at ({x},{y})"
        self._guard(self._ctx("scroll", desc, node))
        if self.dry_run:
            return self._done("scroll", t0, "dry-run: " + desc)
        self.pointer.scroll(int(x), int(y), amount)
        return self._done("scroll", t0, desc)

    @exclusive
    def launch(self, desktop_id: str) -> Result:
        """Start an application by its .desktop id, e.g. ``org.kde.dolphin``."""
        t0 = time.perf_counter()
        desktop_id = desktop_id.removesuffix(".desktop")
        if not desktop_id.replace(".", "").replace("-", "").replace("_", "").isalnum():
            raise ValueError("desktop id may only contain letters, digits, . - _")
        desc = f"launch application {desktop_id}"
        self._guard(ActionContext(kind="launch", description=desc))
        if self.dry_run:
            return self._done("launch", t0, "dry-run: " + desc)
        subprocess.Popen(["kstart", "--application", desktop_id],
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        return self._done("launch", t0, desc)

    @exclusive
    def open_path(self, path: str) -> Result:
        """Open a folder (or a non-executable file) in its default KDE application."""
        t0 = time.perf_counter()
        p = Path(os.path.expanduser(path)).resolve()
        if not p.exists():
            raise FileNotFoundError(str(p))
        if p.is_file() and (p.stat().st_mode & (stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)):
            raise ActionDenied("refusing to open an executable file")
        desc = f"open {p}"
        self._guard(ActionContext(kind="launch", description=desc))
        if self.dry_run:
            return self._done("open", t0, "dry-run: " + desc)
        subprocess.Popen(["kioclient", "exec", str(p)], stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
        return self._done("open", t0, desc)

    @exclusive
    def focus_window(self, pattern: str, by: str = "class") -> Result:
        t0 = time.perf_counter()
        ids = self.kwin.find(pattern, by=by)
        if not ids:
            return Result(False, f"no window matches {pattern!r}", time.perf_counter() - t0)
        desc = f"focus window {pattern!r}"
        if self.dry_run:
            return self._done("focus", t0, "dry-run: " + desc)
        self.kwin.activate(ids[-1])
        return self._done("focus", t0, desc)

    def wait_for_window(self, pattern: str, timeout: float = 10.0, by: str = "name") -> bool:
        """Poll KWin until the active window's title (or class) matches ``pattern``."""
        import re

        end = time.monotonic() + timeout
        rx = re.compile(pattern, re.I)
        while time.monotonic() < end:
            try:
                w = self.kwin.active_window()
                if rx.search(w.title if by == "name" else w.wm_class):
                    self.last_window = w
                    return True
            except Exception:
                pass
            time.sleep(0.1)
        return False

