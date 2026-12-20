"""Offline model check on a synthetic UI image: no desktop, no input events.

Draws 15 labelled buttons, asks the model where each one is (grounding,
vision) and which element fits five goals (tree mode, text only).
"""

from __future__ import annotations

import io
import random
import statistics

from PIL import Image, ImageDraw, ImageFont

from ..atspi import Node, Snapshot
from ..deciders.base import Observation
from ..deciders.local_vlm import LocalVLM
from ..geometry import Rect
from ..screenshot import Capture


def run(model: str, base_url: str, profile: str = "qwen-vl") -> dict:
    random.seed(1)
    W, H = 1280, 800
    img = Image.new("RGB", (W, H), (239, 240, 241))
    d = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype("/usr/share/fonts/noto/NotoSans-Regular.ttf", 16)
    except OSError:
        font = ImageFont.load_default()
    labels = ["Back", "Forward", "Home", "Search", "Split", "New Folder", "Delete", "Rename",
              "Properties", "Copy", "Paste", "Settings", "Close", "Open Terminal", "Sort by Name"]
    boxes = {}
    for i, lab in enumerate(labels):
        x = 40 + (i % 5) * 245 + random.randint(0, 40); y = 80 + (i // 5) * 220 + random.randint(0, 80)
        w, h = 150, 40
        d.rounded_rectangle([x, y, x + w, y + h], 6, fill=(252, 252, 252), outline=(160, 160, 160))
        d.text((x + 12, y + 10), lab, fill=(30, 30, 30), font=font)
        boxes[lab] = Rect(x, y, w, h)
    buf = io.BytesIO(); img.save(buf, "PNG")
    cap = Capture(buf.getvalue(), (W, H), (W, H), Rect(0, 0, W, H))
    m = LocalVLM(model, base_url=base_url, profile=profile, max_tokens=64)
    hits, times = 0, []
    for lab, r in boxes.items():
        pt, dt, raw = m.ground(cap, f"the button '{lab}'")
        ok = pt is not None and r.contains(*pt)
        hits += ok; times.append(dt)
        print(f"{'HIT ' if ok else 'MISS'} {dt:5.2f}s {lab:14} -> {pt} raw={raw.strip()[:60]!r}")
    print(f"grounding: {hits}/{len(boxes)} hits, median {statistics.median(times):.2f}s, first {times[0]:.2f}s")
    # tree mode: text-only decision
    nodes = [Node(i + 1, "push button", lab, r, actions=("Press",)) for i, (lab, r) in enumerate(boxes.items())]
    snap = Snapshot("synthetic — Dolphin", "dolphin", nodes)
    mt = LocalVLM(model, base_url=base_url, profile=profile, mode="tree", max_tokens=64)
    ok, tt = 0, []
    for goal, want in [("Create a new folder", "New Folder"), ("Go back to the previous folder", "Back"),
                       ("Open a terminal here", "Open Terminal"), ("Rename the selected file", "Rename"),
                       ("Show the file properties", "Properties")]:
        dec = mt.decide(Observation(goal, snapshot=snap), [])
        got = snap.by_id(dec.action.element).name if dec.action.element else None
        ok += got == want; tt.append(dec.seconds)
        print(f"{'OK  ' if got == want else 'BAD '} {dec.seconds:5.2f}s {goal!r} -> {dec.action.kind} {got} (in {dec.input_tokens} tok)")
    print(f"tree decisions: {ok}/5, median {statistics.median(tt):.2f}s")
    return {"grounding_hits": hits, "grounding_total": len(boxes),
            "grounding_median_s": statistics.median(times), "tree_ok": ok, "tree_total": 5,
            "tree_median_s": statistics.median(tt)}
