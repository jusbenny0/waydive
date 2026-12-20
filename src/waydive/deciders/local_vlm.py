"""Local model decider over an OpenAI-compatible endpoint.

Works with Ollama (``http://127.0.0.1:11434/v1``), llama.cpp ``llama-server``
and vLLM, so runtimes can be swapped without code changes. Only loopback
endpoints are accepted unless ``allow_remote=True``: the point of a local
model is that the screen never leaves the machine.

Two profiles, because GUI models disagree on coordinates:

* ``qwen-vl`` (Qwen3-VL and other Qwen-VL style models): points on a
  0..1000 grid relative to the image. Independent of resizing.
* ``ui-tars`` (UI-TARS-1.5): absolute pixels of the image *after* the
  reference ``smart_resize`` (multiples of 28). We send the image already at
  that size so the runtime should not resize it again - verify per runtime,
  a silent resize shifts every click.

Each profile supports ``mode="tree"`` (text only: AT-SPI list, model picks
an element id) where the model allows text, and ``mode="vision"``
(screenshot, model returns a point).
"""

from __future__ import annotations

import base64
import json
import re
import time
import urllib.parse
import urllib.request
from dataclasses import dataclass

from ..geometry import norm1000_to_pixels, smart_resize
from .base import ACTION_SCHEMA_TEXT, Action, Decision, Observation, parse_json_action

LOOPBACK = {"127.0.0.1", "localhost", "::1"}


@dataclass
class Profile:
    name: str
    coords: str                    # "norm1000" | "pixels"
    resize: str = "max_side"       # "max_side" | "smart_resize"


PROFILES = {
    "qwen-vl": Profile("qwen-vl", coords="norm1000"),
    "ui-tars": Profile("ui-tars", coords="pixels", resize="smart_resize"),
}

SYSTEM_TREE = """You operate a KDE Plasma desktop for the user.
You get the task, the recent history and a numbered list of visible elements of the
active window: [id] role 'name' {state} actions @(x,y).
Pick exactly one next action. Use element ids from the list.
""" + ACTION_SCHEMA_TEXT

SYSTEM_VISION_QWEN = """You operate a KDE Plasma desktop for the user.
You get the task, the recent history and a screenshot of the active window.
Pick exactly one next action. For click/double_click/scroll give "point":[x,y]
on a 0-1000 grid relative to the screenshot (0,0 top-left, 1000,1000 bottom-right)
instead of "element". For type, click the field first in an earlier step or give "point".
""" + ACTION_SCHEMA_TEXT.replace('"element":12', '"point":[500,120]').replace(
    '"element":5,', '"point":[400,60],').replace('"element":3,', '"point":[500,500],')

# UI-TARS-1.5 computer-use prompt (abridged from the official template).
SYSTEM_UI_TARS = """You are a GUI agent. You are given a task and your action history, with screenshots. You need to perform the next action to complete the task.

## Output Format
```
Thought: ...
Action: ...
```

## Action Space
click(start_box='<|box_start|>(x1,y1)<|box_end|>')
left_double(start_box='<|box_start|>(x1,y1)<|box_end|>')
right_single(start_box='<|box_start|>(x1,y1)<|box_end|>')
hotkey(key='')
type(content='') #If you want to submit your input, use "\\n" at the end of `content`.
scroll(start_box='<|box_start|>(x1,y1)<|box_end|>', direction='down or up or right or left')
wait()
finished(content='xxx')

## Note
- Use English in `Thought` part.
- Write a small plan and finally summarize your next action (with its target element) in one sentence in `Thought` part.
"""


def parse_ui_tars(text: str) -> Action:
    """Parse ``Action: click(start_box='(x,y)')`` style replies (pixels)."""
    m = re.search(r"Action:\s*(.+)", text, re.S)
    body = (m.group(1) if m else text).strip()
    call = re.match(r"(\w+)\((.*)\)", body, re.S)
    if not call:
        return Action("fail", reason="unparseable UI-TARS reply", raw=text)
    name, args = call.group(1), call.group(2)
    box = re.search(r"start_box=['\"]([^'\"]*)['\"]", args)
    nums = re.findall(r"-?\d+(?:\.\d+)?", box.group(1)) if box else []
    point = (float(nums[0]), float(nums[1])) if len(nums) >= 2 else None
    if len(nums) >= 4:  # a box: use its centre
        point = ((float(nums[0]) + float(nums[2])) / 2, (float(nums[1]) + float(nums[3])) / 2)
    content = re.search(r"content='((?:[^'\\]|\\.)*)'", args)
    if name in ("click", "left_single"):
        return Action("click", point=point, raw=text)
    if name == "left_double":
        return Action("double_click", point=point, raw=text)
    if name == "right_single":
        return Action("right_click", point=point, raw=text)
    if name == "type":
        s = content.group(1).encode().decode("unicode_escape") if content else ""
        return Action("type", text=s.rstrip("\n"), submit=s.endswith("\n"), raw=text)
    if name == "hotkey":
        key = re.search(r"key='([^']*)'", args)
        return Action("key", combo=(key.group(1) if key else "").replace(" ", "+"), raw=text)
    if name == "scroll":
        d = re.search(r"direction='(\w+)'", args)
        amount = {"down": 3, "up": -3}.get(d.group(1) if d else "down", 3)
        return Action("scroll", point=point, amount=amount, raw=text)
    if name == "finished":
        return Action("done", reason=content.group(1) if content else "", raw=text)
    if name == "wait":
        return Action("wait", raw=text)
    return Action("fail", reason=f"unsupported UI-TARS action {name}", raw=text)


class LocalVLM:
    def __init__(self, model: str, *, base_url: str = "http://127.0.0.1:11434/v1",
                 profile: str = "qwen-vl", mode: str = "vision", allow_remote: bool = False,
                 temperature: float = 0.0, max_tokens: int = 256, timeout: float = 120.0):
        host = urllib.parse.urlparse(base_url).hostname or ""
        if host not in LOOPBACK and not allow_remote:
            raise ValueError(f"refusing non-local endpoint {base_url!r} (allow_remote=False)")
        self.model = model
        self.base_url = base_url.rstrip("/")
        self.profile = PROFILES[profile]
        self.mode = mode
        self.temperature = temperature
        self.max_tokens = max_tokens
        self.timeout = timeout
        self.name = f"local:{model}:{profile}:{mode}"

    # The image the model gets, sized per profile.
    def image_target(self, raw_size: tuple[int, int]) -> tuple[int, int] | None:
        if self.profile.resize == "smart_resize":
            return smart_resize(*raw_size)
        return None

    def _post(self, messages: list[dict]) -> dict:
        body = json.dumps({"model": self.model, "messages": messages,
                           "temperature": self.temperature, "max_tokens": self.max_tokens}).encode()
        req = urllib.request.Request(self.base_url + "/chat/completions", data=body,
                                     headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=self.timeout) as r:  # noqa: S310 (loopback enforced)
            return json.loads(r.read())

    def _messages(self, obs: Observation, history: list[str]) -> list[dict]:
        hist = "\n".join(f"- {h}" for h in history[-8:]) or "(none)"
        if self.mode == "tree":
            assert obs.snapshot is not None
            user = f"Task: {obs.task}\nHistory:\n{hist}\n\nElements:\n{obs.snapshot.render(limit=150)}"
            return [{"role": "system", "content": SYSTEM_TREE}, {"role": "user", "content": user}]
        assert obs.capture is not None
        img = "data:image/png;base64," + base64.b64encode(obs.capture.png).decode()
        system = SYSTEM_UI_TARS if self.profile.name == "ui-tars" else SYSTEM_VISION_QWEN
        user_text = f"Task: {obs.task}\nHistory:\n{hist}"
        return [{"role": "system", "content": system},
                {"role": "user", "content": [{"type": "text", "text": user_text},
                                             {"type": "image_url", "image_url": {"url": img}}]}]

    def to_image_pixels(self, point: tuple[float, float], size: tuple[int, int]) -> tuple[float, float]:
        if self.profile.coords == "norm1000":
            return norm1000_to_pixels(point[0], point[1], *size)
        return point

    def decide(self, obs: Observation, history: list[str]) -> Decision:
        t = time.perf_counter()
        resp = self._post(self._messages(obs, history))
        dt = time.perf_counter() - t
        text = resp["choices"][0]["message"].get("content") or ""
        action = parse_ui_tars(text) if self.profile.name == "ui-tars" and self.mode == "vision" \
            else parse_json_action(text)
        if action.point is not None and obs.capture is not None:
            action.point = self.to_image_pixels(action.point, obs.capture.size)
        usage = resp.get("usage") or {}
        return Decision(action, dt, usage.get("prompt_tokens"), usage.get("completion_tokens"))

    def ground(self, capture, instruction: str) -> tuple[tuple[float, float] | None, float, str]:
        """Grounding only: where is ``instruction``? Returns image pixels of ``capture``."""
        img = "data:image/png;base64," + base64.b64encode(capture.png).decode()
        if self.profile.name == "ui-tars":
            prompt = (f"{SYSTEM_UI_TARS}\n## User Instruction\nClick on: {instruction}")
        else:
            prompt = (f"Find the UI element: {instruction}\nReply only with JSON "
                      '{"point":[x,y]} on a 0-1000 grid relative to the image.')
        msgs = [{"role": "user", "content": [{"type": "text", "text": prompt},
                                             {"type": "image_url", "image_url": {"url": img}}]}]
        t = time.perf_counter()
        resp = self._post(msgs)
        dt = time.perf_counter() - t
        text = resp["choices"][0]["message"].get("content") or ""
        act = parse_ui_tars(text) if self.profile.name == "ui-tars" else parse_json_action(text)
        pt = self.to_image_pixels(act.point, capture.size) if act.point else None
        return pt, dt, text
