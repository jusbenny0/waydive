"""Benchmark tasks: setup, natural-language goal, a check, and a scripted
reference solution (no model) used to measure the control layer itself.

All files live in a sandbox folder (default ``~/waydive-bench``) so nothing of
the user's is touched.
"""

from __future__ import annotations

import re
import shutil
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from ..controller import Desktop

SANDBOX = Path.home() / "waydive-bench"


@dataclass
class Task:
    id: str
    goal: str
    setup: Callable[[Desktop], None]
    check: Callable[[Desktop], bool]
    scripted: Callable[[Desktop], None]
    requires: tuple[str, ...] = ()

    def missing(self) -> list[str]:
        return [r for r in self.requires if shutil.which(r) is None]


def _wait(cond: Callable[[], bool], timeout: float = 8.0) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if cond():
            return True
        time.sleep(0.15)
    return False


def _reset_sandbox() -> None:
    if SANDBOX.exists():
        shutil.rmtree(SANDBOX)
    (SANDBOX / "projekty" / "web").mkdir(parents=True)
    (SANDBOX / "dokumenty").mkdir()
    (SANDBOX / "dokumenty" / "poznamka.txt").write_text("", encoding="utf-8")


def _active(desk: Desktop, cls: str = "", title: str = "") -> bool:
    try:
        w = desk.kwin.active_window()
    except Exception:
        return False
    return (not cls or cls.lower() in w.wm_class.lower()) and \
        (not title or re.search(title, w.title, re.I) is not None)


def _open_dolphin(desk: Desktop, path: Path) -> None:
    subprocess.Popen(["dolphin", "--new-window", str(path)], stdout=subprocess.DEVNULL,
                     stderr=subprocess.DEVNULL, start_new_session=True)
    _wait(lambda: _active(desk, "dolphin", re.escape(path.name)))


# ----------------------------------------------------------------- task 1


def _t1_setup(desk: Desktop) -> None:
    _reset_sandbox()
    _open_dolphin(desk, SANDBOX)


def _t1_scripted(desk: Desktop) -> None:
    snap = desk.observe()
    item = next(n for n in snap.nodes if n.name == "projekty" and n.role in ("list item", "table cell"))
    desk.click(item.id, count=2)
    _wait(lambda: _active(desk, "dolphin", "projekty"), 4)
    snap = desk.observe()
    item = next(n for n in snap.nodes if n.name == "web" and n.role in ("list item", "table cell"))
    desk.click(item.id, count=2)


T1 = Task(
    "dolphin-open-folder",
    "In the open Dolphin window, open the folder 'projekty' and inside it the folder 'web'.",
    _t1_setup,
    lambda d: _wait(lambda: _active(d, "dolphin", r"^web\b"), 3),
    _t1_scripted,
    ("dolphin",),
)


# ----------------------------------------------------------------- task 2


def _t2_setup(desk: Desktop) -> None:
    _reset_sandbox()
    _open_dolphin(desk, SANDBOX / "dokumenty")


def _t2_scripted(desk: Desktop) -> None:
    desk.key("f10")  # Dolphin: Create Folder
    if not _wait(lambda: _active(desk, "", "folder|složk"), 2):
        desk.key("ctrl+shift+n")
        _wait(lambda: _active(desk, "", "folder|složk"), 3)
    snap = desk.observe()
    field = next(n for n in snap.nodes if n.editable)
    # The dialog preselects the default name; paste replaces the selection
    # (AT-SPI insert_text would insert next to it).
    desk.type_text("pokus-123", field.id, submit=True, method="paste")


T2 = Task(
    "dolphin-new-folder",
    "In the open Dolphin window, create a new folder named 'pokus-123'.",
    _t2_setup,
    lambda d: _wait(lambda: (SANDBOX / "dokumenty" / "pokus-123").is_dir(), 3),
    _t2_scripted,
    ("dolphin",),
)


# ----------------------------------------------------------------- task 3

KATE_TEXT = "Ahoj z KDE, příliš žluťoučký kůň"


def _t3_setup(desk: Desktop) -> None:
    _reset_sandbox()
    subprocess.Popen(["kate", "--new", str(SANDBOX / "dokumenty" / "poznamka.txt")],
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    _wait(lambda: _active(desk, "kate", "poznamka"))


def _t3_scripted(desk: Desktop) -> None:
    snap = desk.observe()
    doc = next((n for n in snap.nodes if n.editable), None)
    desk.type_text(KATE_TEXT, doc.id if doc else None)
    desk.key("ctrl+s")


T3 = Task(
    "kate-type-save",
    f"In the open Kate window, type the text '{KATE_TEXT}' into the document and save it with Ctrl+S.",
    _t3_setup,
    lambda d: _wait(lambda: KATE_TEXT in (SANDBOX / "dokumenty" / "poznamka.txt").read_text(encoding="utf-8"), 3),
    _t3_scripted,
    ("kate",),
)


# ----------------------------------------------------------------- task 4


def _t4_setup(desk: Desktop) -> None:
    _reset_sandbox()
    subprocess.Popen(["systemsettings"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     start_new_session=True)
    _wait(lambda: _active(desk, "systemsettings"))
    _open_dolphin(desk, SANDBOX)


T4 = Task(
    "switch-window",
    "Switch to the System Settings window (it is already open behind Dolphin).",
    _t4_setup,
    lambda d: _wait(lambda: _active(d, "systemsettings"), 3),
    lambda d: d.focus_window("systemsettings"),
    ("dolphin", "systemsettings"),
)


# ----------------------------------------------------------------- task 5


def _t5_setup(desk: Desktop) -> None:
    subprocess.Popen(["systemsettings"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     start_new_session=True)
    _wait(lambda: _active(desk, "systemsettings"))


def _t5_check(desk: Desktop) -> bool:
    def ok() -> bool:
        try:
            snap = desk.observe()
        except Exception:
            return False
        return any(n.editable and "mouse" in n.text.lower() for n in snap.nodes)
    return _wait(ok, 3)


def _t5_scripted(desk: Desktop) -> None:
    snap = desk.observe()
    field = next(n for n in snap.nodes if n.editable)
    desk.type_text("mouse", field.id)


T5 = Task(
    "settings-search",
    "In System Settings, type 'mouse' into the search field.",
    _t5_setup,
    _t5_check,
    _t5_scripted,
    ("systemsettings",),
)

TASKS = [T1, T2, T3, T4, T5]
BY_ID = {t.id: t for t in TASKS}
