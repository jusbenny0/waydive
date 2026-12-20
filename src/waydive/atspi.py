"""Perception through the AT-SPI accessibility tree.

The tree of the active window is flattened into a short numbered list of
visible elements with role, name, state, available actions and a global
bounding box. A text model can pick an element by number, which is much
cheaper and faster than looking at pixels.

Notes from Plasma 6.8 (Wayland):

* AT-SPI is off by default (``org.a11y.Status.IsEnabled = false``). Qt apps
  only export their tree while it is on. :class:`A11yBus` turns it on for the
  duration of a session and restores the previous value afterwards.
* Extents are window-local even for ``CoordType.SCREEN``; they are moved to
  global space with :class:`~waydive.geometry.WindowFrame`.
* Not every widget exposes actions (Dolphin's toolbar "Back" has none), so the
  controller falls back to a pointer click at the element's centre.
"""

from __future__ import annotations

import subprocess
from dataclasses import dataclass, field
from typing import Any, Iterable

from .geometry import Rect, WindowFrame

# Roles worth showing to a model. Containers without a name are skipped but
# still walked, so their children appear.
INTERACTIVE_ROLES = {
    "push button", "button", "toggle button", "check box", "radio button",
    "menu item", "check menu item", "radio menu item", "menu", "menu bar",
    "combo box", "list item", "tree item", "table cell", "page tab", "link",
    "text", "entry", "password text", "spin button", "slider", "scroll bar",
    "tool bar", "icon", "terminal", "document text", "document frame",
    "dialog", "alert", "label", "heading", "status bar", "tree table",
}
SENSITIVE_ROLES = {"password text", "terminal"}


@dataclass
class Node:
    id: int
    role: str
    name: str
    bbox: Rect                     # global logical coordinates
    states: frozenset[str] = frozenset()
    actions: tuple[str, ...] = ()
    editable: bool = False
    text: str = ""                 # current text of editable fields (truncated)
    depth: int = 0
    ref: Any = field(default=None, repr=False, compare=False)

    def render(self) -> str:
        cx, cy = self.bbox.center
        parts = [f"[{self.id}] {self.role}"]
        if self.name:
            parts.append(repr(self.name[:60]))
        if self.editable:
            parts.append(f"value={self.text[:40]!r}")
        flags = sorted(s for s in self.states if s in {"focused", "checked", "selected", "disabled", "expanded"})
        if flags:
            parts.append("{" + ",".join(flags) + "}")
        if self.actions:
            parts.append("actions=" + "/".join(self.actions))
        parts.append(f"@({cx},{cy})")
        return " ".join(parts)


@dataclass
class Snapshot:
    window_title: str
    app: str
    nodes: list[Node]
    frame: WindowFrame | None = None
    truncated: bool = False
    window_id: str = ""            # KWin id of the window this came from

    def by_id(self, node_id: int) -> Node:
        for n in self.nodes:
            if n.id == node_id:
                return n
        raise KeyError(f"no element [{node_id}] in the last observation")

    def render(self, limit: int | None = None) -> str:
        lines = [f"window: {self.window_title!r} app: {self.app}"]
        nodes = self.nodes if limit is None else self.nodes[:limit]
        lines += ["  " * min(n.depth, 6) + n.render() for n in nodes]
        if self.truncated or (limit is not None and len(self.nodes) > limit):
            lines.append("... (tree truncated)")
        return "\n".join(lines)

    def find(self, name: str, role: str | None = None) -> list[Node]:
        name_l = name.lower()
        return [n for n in self.nodes
                if name_l in n.name.lower() and (role is None or n.role == role)]


# --------------------------------------------------------------------------
# a11y bus switch


class A11yBus:
    """Turns AT-SPI on for a session and restores the previous state."""

    _ARGS = ["gdbus", "call", "--session", "--dest", "org.a11y.Bus",
             "--object-path", "/org/a11y/bus", "--method"]

    def __init__(self) -> None:
        self._previous: bool | None = None

    def is_enabled(self) -> bool:
        out = subprocess.run(
            self._ARGS + ["org.freedesktop.DBus.Properties.Get", "org.a11y.Status", "IsEnabled"],
            capture_output=True, text=True, timeout=5).stdout
        return "true" in out

    def set_enabled(self, value: bool) -> None:
        subprocess.run(
            self._ARGS + ["org.freedesktop.DBus.Properties.Set", "org.a11y.Status",
                          "IsEnabled", "<true>" if value else "<false>"],
            capture_output=True, text=True, timeout=5, check=True)

    def __enter__(self) -> "A11yBus":
        self._previous = self.is_enabled()
        if not self._previous:
            self.set_enabled(True)
        return self

    def __exit__(self, *exc: object) -> None:
        if self._previous is False:
            self.set_enabled(False)


# --------------------------------------------------------------------------
# tree reading


def _atspi():
    import gi

    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi  # type: ignore

    return Atspi


def find_app(pid: int):
    """AT-SPI application object for a process id, or None."""
    Atspi = _atspi()
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app is None:
            continue
        try:
            if app.get_process_id() == pid:
                return app
        except Exception:  # dead apps raise
            continue
    return None


def _states(acc, Atspi) -> frozenset[str]:
    ss = acc.get_state_set()
    names = set()
    for st, label in ((Atspi.StateType.FOCUSED, "focused"), (Atspi.StateType.CHECKED, "checked"),
                      (Atspi.StateType.SELECTED, "selected"), (Atspi.StateType.EXPANDED, "expanded"),
                      (Atspi.StateType.SHOWING, "showing"), (Atspi.StateType.ACTIVE, "active"),
                      (Atspi.StateType.EDITABLE, "editable")):
        if ss.contains(st):
            names.add(label)
    if not ss.contains(Atspi.StateType.ENABLED):
        names.add("disabled")
    return frozenset(names)


def active_frame(app):
    """Toplevel of ``app`` that KWin considers active (falls back to first showing)."""
    Atspi = _atspi()
    fallback = None
    for i in range(app.get_child_count()):
        top = app.get_child_at_index(i)
        if top is None:
            continue
        ss = top.get_state_set()
        if ss.contains(Atspi.StateType.ACTIVE):
            return top
        if fallback is None and ss.contains(Atspi.StateType.SHOWING):
            fallback = top
    return fallback


def snapshot(window, *, max_nodes: int = 400, max_depth: int = 40) -> Snapshot:
    """Read the AT-SPI tree of a KWin window (:class:`waydive.kwin.WindowInfo`)."""
    Atspi = _atspi()
    app = find_app(window.pid)
    if app is None:
        return Snapshot(window.title, window.wm_class, [], None)
    top = active_frame(app)
    if top is None:
        return Snapshot(window.title, app.get_name(), [], None)
    ext = top.get_extents(Atspi.CoordType.WINDOW)
    frame = WindowFrame(window.frame, client_width=ext.width, client_height=ext.height)
    nodes: list[Node] = []
    truncated = False

    def walk(acc, depth: int) -> None:
        nonlocal truncated
        if acc is None or depth > max_depth:
            return
        if len(nodes) >= max_nodes:
            truncated = True
            return
        try:
            states = _states(acc, Atspi)
        except Exception:
            return
        if "showing" not in states:
            return  # hidden subtree
        role = acc.get_role_name()
        name = acc.get_name() or ""
        e = acc.get_extents(Atspi.CoordType.WINDOW)
        local = Rect(e.x, e.y, e.width, e.height)
        if role in INTERACTIVE_ROLES and not local.empty and (name or role in {"text", "entry", "password text", "terminal", "document text"}):
            act = acc.get_action_iface()
            actions = tuple(act.get_action_name(i) for i in range(act.get_n_actions())) if act else ()
            editable = acc.get_editable_text_iface() is not None and "editable" in states
            text = ""
            if editable and role != "password text":
                if acc.get_text_iface() is not None:
                    n = Atspi.Text.get_character_count(acc)
                    text = Atspi.Text.get_text(acc, 0, min(n, 200)) or ""
            nodes.append(Node(len(nodes) + 1, role, name, frame.local_to_global(local),
                              states, actions, editable, text, depth, acc))
        for i in range(acc.get_child_count()):
            walk(acc.get_child_at_index(i), depth + 1)

    walk(top, 0)
    return Snapshot(window.title, app.get_name(), nodes, frame, truncated)


# --------------------------------------------------------------------------
# actions on nodes (no pointer involved)


PREFERRED_ACTIONS = ("Press", "press", "click", "Click", "activate", "Activate", "Toggle", "toggle")


def do_default_action(node: Node, preferred: Iterable[str] = PREFERRED_ACTIONS) -> str | None:
    """Run the node's best AT-SPI action. Returns its name, or None if none."""
    acc = node.ref
    if acc is None:
        return None
    act = acc.get_action_iface()
    if act is None:
        return None
    names = [act.get_action_name(i) for i in range(act.get_n_actions())]
    for want in preferred:
        if want in names:
            act.do_action(names.index(want))
            return want
    return None


def insert_text(node: Node, text: str) -> bool:
    """Insert ``text`` at the caret of an editable node. False if unsupported."""
    # In PyGObject the interface getters return the accessible itself, so the
    # interface methods must be called through their classes.
    Atspi = _atspi()
    acc = node.ref
    if acc is None or not node.editable or acc.get_editable_text_iface() is None:
        return False
    pos = -1
    if acc.get_text_iface() is not None:
        pos = Atspi.Text.get_caret_offset(acc)
        if pos < 0:
            pos = Atspi.Text.get_character_count(acc)
    return bool(Atspi.EditableText.insert_text(acc, max(pos, 0), text, len(text.encode("utf-8"))))


def grab_focus(node: Node) -> bool:
    acc = node.ref
    if acc is None:
        return False
    comp = acc.get_component_iface()
    return bool(comp and comp.grab_focus())
