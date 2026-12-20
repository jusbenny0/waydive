"""Observe -> decide -> act loop for a standalone decider (local model)."""

from __future__ import annotations

import time
from dataclasses import dataclass, field

from .controller import ActionDenied, Desktop
from .deciders.base import Action, Decider, Observation
from .geometry import image_point_to_global
from .screenshot import Capture, resize_png


@dataclass
class StepRecord:
    index: int
    action: str
    observe_s: float
    decide_s: float
    act_s: float
    detail: str = ""

    @property
    def total_s(self) -> float:
        return self.observe_s + self.decide_s + self.act_s


@dataclass
class RunResult:
    task: str
    finished: bool             # decider said "done"
    steps: list[StepRecord] = field(default_factory=list)
    error: str = ""


def describe(a: Action) -> str:
    if a.kind in ("click", "double_click", "right_click"):
        where = f"[{a.element}]" if a.element is not None else f"{a.point}"
        return f"{a.kind} {where}"
    if a.kind == "type":
        return f"type {len(a.text)} chars" + (" + Enter" if a.submit else "")
    if a.kind == "key":
        return f"key {a.combo}"
    if a.kind == "launch":
        return f"launch {a.text}"
    return f"{a.kind} {a.reason}".strip()


def execute(desk: Desktop, a: Action, obs: Observation) -> str:
    """Run one decided action on the desktop. Returns a short detail string."""
    gx = gy = None
    if a.point is not None and obs.capture is not None:
        gx, gy = image_point_to_global(a.point[0], a.point[1], sent_size=obs.capture.size,
                                       captured_logical=obs.capture.area)
    if a.kind in ("click", "double_click", "right_click"):
        return desk.click(a.element, gx, gy, button="right" if a.kind == "right_click" else "left",
                          count=2 if a.kind == "double_click" else 1).detail
    if a.kind == "type":
        if a.element is None and gx is not None:
            desk.click(None, gx, gy)
        return desk.type_text(a.text, a.element, submit=a.submit).detail
    if a.kind == "key":
        return desk.key(a.combo).detail
    if a.kind == "scroll":
        return desk.scroll(a.amount or 3, a.element, gx, gy).detail
    if a.kind == "launch":
        return desk.launch(a.text).detail
    if a.kind == "wait":
        time.sleep(1.0)
        return "waited 1 s"
    raise ValueError(f"cannot execute {a.kind!r}")


def fit_capture(cap: Capture, image_target=None, max_side: int = 1280) -> Capture:
    """Resize a raw capture for the model: per-profile target size, else max side."""
    target = image_target(cap.raw_size) if image_target else None
    png, size, _ = resize_png(cap.png, target, None if target else max_side)
    return Capture(png, size, cap.raw_size, cap.area)


def run_task(desk: Desktop, decider: Decider, task: str, *, mode: str = "tree",
             max_steps: int = 8, image_target=None) -> RunResult:
    """``mode``: "tree" (AT-SPI list) or "vision" (screenshot)."""
    res = RunResult(task, False)
    history: list[str] = []
    for i in range(1, max_steps + 1):
        t = time.perf_counter()
        if mode == "tree":
            obs = Observation(task, snapshot=desk.observe())
        else:
            obs = Observation(task, capture=fit_capture(desk.screenshot(max_side=None), image_target))
        observe_s = time.perf_counter() - t
        dec = decider.decide(obs, history)
        a = dec.action
        if a.kind in ("done", "fail"):
            res.steps.append(StepRecord(i, a.kind, observe_s, dec.seconds, 0.0, a.reason))
            res.finished = a.kind == "done"
            if a.kind == "fail":
                res.error = a.reason or "decider gave up"
            return res
        t = time.perf_counter()
        try:
            detail = execute(desk, a, obs)
        except ActionDenied as e:
            detail = f"denied: {e}"
        except Exception as e:  # keep going; the model sees the error in history
            detail = f"error: {e}"
        act_s = time.perf_counter() - t
        res.steps.append(StepRecord(i, describe(a), observe_s, dec.seconds, act_s, detail))
        history.append(f"{describe(a)} -> {detail}")
        time.sleep(0.4)  # let the UI settle
    res.error = "max steps reached"
    return res
