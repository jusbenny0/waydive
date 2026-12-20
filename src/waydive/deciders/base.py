"""Decider interface: given a task and an observation, pick one action."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from typing import Protocol

from ..atspi import Snapshot
from ..screenshot import Capture


@dataclass
class Action:
    kind: str                       # click | double_click | type | key | scroll | launch | done | fail
    element: int | None = None      # AT-SPI element id (tree mode)
    point: tuple[float, float] | None = None  # pixel in the image that was sent (vision mode)
    text: str = ""
    combo: str = ""
    amount: int = 0
    submit: bool = False
    reason: str = ""
    raw: str = field(default="", repr=False)


@dataclass
class Observation:
    task: str
    snapshot: Snapshot | None = None
    capture: Capture | None = None


@dataclass
class Decision:
    action: Action
    seconds: float
    input_tokens: int | None = None
    output_tokens: int | None = None


class Decider(Protocol):
    name: str

    def decide(self, obs: Observation, history: list[str]) -> Decision: ...


ACTION_SCHEMA_TEXT = """\
Reply with ONE JSON object and nothing else, one of:
{"action":"click","element":12}
{"action":"double_click","element":12}
{"action":"type","element":5,"text":"hello","submit":false}
{"action":"key","combo":"ctrl+l"}
{"action":"scroll","element":3,"amount":3}
{"action":"launch","app":"org.kde.dolphin"}
{"action":"done","reason":"..."}
{"action":"fail","reason":"..."}"""


_JSON_OBJ = re.compile(r"\{.*\}", re.S)


def parse_json_action(text: str) -> Action:
    """Parse the first JSON object in a model reply into an :class:`Action`."""
    m = _JSON_OBJ.search(text)
    if not m:
        return Action("fail", reason="no JSON in reply", raw=text)
    blob = m.group()
    try:
        d = json.loads(blob)
    except json.JSONDecodeError:
        # Models sometimes add trailing text after the object; try shrinking.
        for end in range(len(blob), 1, -1):
            if blob[end - 1] != "}":
                continue
            try:
                d = json.loads(blob[:end])
                break
            except json.JSONDecodeError:
                continue
        else:
            return Action("fail", reason="invalid JSON in reply", raw=text)
    kind = str(d.get("action", "")).lower()
    point = None
    if "point" in d and isinstance(d["point"], (list, tuple)) and len(d["point"]) == 2:
        point = (float(d["point"][0]), float(d["point"][1]))
    elif "x" in d and "y" in d:
        point = (float(d["x"]), float(d["y"]))
    element = d.get("element")
    return Action(
        kind=kind or "fail",
        element=int(element) if isinstance(element, (int, float, str)) and str(element).isdigit() else None,
        point=point,
        text=str(d.get("text", d.get("app", ""))),
        combo=str(d.get("combo", d.get("key", ""))),
        amount=int(d.get("amount", 0) or 0),
        submit=bool(d.get("submit", False)),
        reason=str(d.get("reason", "")),
        raw=text,
    )
