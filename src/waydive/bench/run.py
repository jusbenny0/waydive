"""Benchmark CLI.

Nothing touches the desktop without ``--live``. Examples::

    waydive-bench check                                   # environment only
    waydive-bench synthetic                               # model on a generated image
    waydive-bench tasks --decider scripted --live         # control layer, no model
    waydive-bench tasks --decider local --model qwen3-vl:4b-instruct-q4_K_M --profile qwen-vl \\
        --mode tree --live
    waydive-bench grounding --model qwen3-vl:4b-instruct-q4_K_M --live    # screenshot + tree, no input

Results go to ``bench-results/`` as JSON plus a Markdown table on stdout.
"""

from __future__ import annotations

import argparse
import json
import shutil
import statistics
import sys
import time
import urllib.request
from dataclasses import asdict
from pathlib import Path

RESULTS = Path("bench-results")


def _env_report(base_url: str | None = None) -> list[tuple[str, bool, str]]:
    import subprocess

    rows = []
    for tool in ("kdotool", "ydotool", "spectacle", "wl-copy", "zenity", "dolphin", "systemsettings", "kate"):
        rows.append((tool, shutil.which(tool) is not None, ""))
    try:
        out = subprocess.run(["systemctl", "--user", "is-active", "ydotool"], capture_output=True,
                             text=True, timeout=5).stdout.strip()
        rows.append(("ydotool service", out == "active", out))
    except Exception as e:
        rows.append(("ydotool service", False, str(e)))
    try:
        import gi

        gi.require_version("Atspi", "2.0")
        rows.append(("python gi Atspi", True, ""))
    except Exception as e:
        rows.append(("python gi Atspi", False, str(e)))
    if base_url:
        try:
            with urllib.request.urlopen(base_url.rstrip("/") + "/models", timeout=3) as r:
                ids = [m.get("id") for m in json.loads(r.read()).get("data", [])]
            rows.append((f"endpoint {base_url}", True, ", ".join(ids[:8])))
        except Exception as e:
            rows.append((f"endpoint {base_url}", False, str(e)[:80]))
    return rows


def cmd_check(args) -> int:
    from .tasks import TASKS

    for name, ok, note in _env_report(args.base_url):
        print(f"{'ok ' if ok else 'MISSING'}  {name}  {note}")
    print()
    for t in TASKS:
        miss = t.missing()
        print(f"task {t.id:22} {'ready' if not miss else 'needs ' + ', '.join(miss)}  - {t.goal}")
    return 0


TEARDOWN_CLASSES = ("dolphin", "systemsettings", "kate")


def _window_ids(desk) -> set[str]:
    try:
        return set(desk.kwin.find(".", by="class"))
    except Exception:
        return set()


def _close_new_windows(desk, before: set[str]) -> None:
    """Teardown: close only benchmark-app windows that appeared during the task
    (never anything else the user may have opened meanwhile)."""
    for wid in _window_ids(desk) - before:
        try:
            if any(c in desk.kwin.window(wid).wm_class.lower() for c in TEARDOWN_CLASSES):
                desk.kwin.close(wid)
        except Exception:
            pass
    time.sleep(0.5)


def _make_decider(args):
    from ..deciders.local_vlm import LocalVLM

    return LocalVLM(args.model, base_url=args.base_url, profile=args.profile, mode=args.mode)


def _md_table(rows: list[dict]) -> str:
    out = ["| config | task | ok | steps | s/step (decide) | s/step (total) | total s |",
           "|---|---|---|---|---|---|---|"]
    for r in rows:
        out.append(f"| {r['config']} | {r['task']} | {'✓' if r['ok'] else '✗'} | {r['steps']} | "
                   f"{r['decide_per_step']:.2f} | {r['total_per_step']:.2f} | {r['total_s']:.1f} |")
    return "\n".join(out)


def cmd_tasks(args) -> int:
    from ..agent import run_task
    from ..atspi import A11yBus
    from ..controller import Desktop
    from .tasks import BY_ID, TASKS

    tasks = TASKS if args.tasks == "all" else [BY_ID[t] for t in args.tasks.split(",")]
    config = "scripted" if args.decider == "scripted" else f"{args.model} {args.profile} {args.mode}"
    if not args.live:
        print(f"DRY RUN ({config}); add --live to act on the desktop. Would run {args.repeat}x:")
        for t in tasks:
            print(f"  {t.id}: {t.goal}" + (f"  [skipped: needs {', '.join(t.missing())}]" if t.missing() else ""))
        return 0
    decider = None if args.decider == "scripted" else _make_decider(args)
    rows = []
    with A11yBus():
        desk = Desktop()
        for t in tasks:
            if t.missing():
                print(f"skip {t.id}: needs {', '.join(t.missing())}", file=sys.stderr)
                continue
            for rep in range(args.repeat):
                before = _window_ids(desk)
                t.setup(desk)
                time.sleep(0.8)
                t0 = time.perf_counter()
                err, steps, decide = "", [], []
                try:
                    if decider is None:
                        t.scripted(desk)
                        n_steps = 1
                    else:
                        res = run_task(desk, decider, t.goal, mode=args.mode, max_steps=args.max_steps,
                                       image_target=decider.image_target if args.mode == "vision" else None)
                        steps = [asdict(s) for s in res.steps]
                        decide = [s.decide_s for s in res.steps]
                        n_steps = len(res.steps)
                        err = res.error
                except Exception as e:
                    err, n_steps = f"{type(e).__name__}: {e}", 0
                total = time.perf_counter() - t0
                ok = t.check(desk)
                rows.append({"config": config, "task": t.id, "rep": rep, "ok": ok, "steps": n_steps,
                             "decide_per_step": statistics.fmean(decide) if decide else 0.0,
                             "total_per_step": total / max(n_steps, 1), "total_s": total,
                             "error": err, "trace": steps})
                print(f"{t.id} rep{rep}: {'OK' if ok else 'FAIL'} {total:.1f}s {err}", file=sys.stderr)
                _close_new_windows(desk, before)
    RESULTS.mkdir(exist_ok=True)
    out = RESULTS / f"tasks-{time.strftime('%Y%m%d-%H%M%S')}.json"
    out.write_text(json.dumps(rows, ensure_ascii=False, indent=1))
    print(_md_table(rows))
    print(f"\nsaved {out}", file=sys.stderr)
    return 0


GROUNDABLE = {"push button", "button", "toggle button", "page tab", "menu item", "check box",
              "radio button", "list item", "link", "combo box"}


def cmd_grounding(args) -> int:
    """Ask the model where named elements are; score against AT-SPI boxes. No input events."""
    from ..agent import fit_capture
    from ..atspi import A11yBus
    from ..controller import Desktop
    from ..geometry import image_point_to_global

    if not args.live:
        print("DRY RUN: with --live this waits --delay seconds (switch to the window you want "
              "measured), reads its AT-SPI tree, takes ONE screenshot of it and asks the local model "
              f"where up to {args.limit} named elements are. No clicks or keys are sent.")
        return 0
    decider = _make_decider(args)
    rows = []
    with A11yBus():
        desk = Desktop()
        print(f"switch to the target window; measuring in {args.delay}s", file=sys.stderr)
        time.sleep(args.delay)
        snap = desk.observe()
        targets = [n for n in snap.nodes if n.role in GROUNDABLE and n.name.strip()
                   and n.bbox.w >= 6 and n.bbox.h >= 6]
        seen, uniq = set(), []
        for n in targets:  # names must be unambiguous
            if sum(1 for m in targets if m.name == n.name) == 1 and n.name not in seen:
                seen.add(n.name)
                uniq.append(n)
        cap = fit_capture(desk.screenshot(max_side=None), decider.image_target)
        for n in uniq[: args.limit]:
            pt, dt, raw = decider.ground(cap, f"the {n.role} '{n.name}'")
            hit, dist = False, None
            if pt is not None:
                gx, gy = image_point_to_global(pt[0], pt[1], sent_size=cap.size, captured_logical=cap.area)
                hit = n.bbox.contains(gx, gy)
                cx, cy = n.bbox.center
                dist = ((gx - cx) ** 2 + (gy - cy) ** 2) ** 0.5
            rows.append({"element": f"{n.role} '{n.name}'", "hit": hit, "dist_px": dist,
                         "seconds": dt, "raw": raw[:200]})
            print(f"{'HIT ' if hit else 'MISS'} {dt:5.2f}s  {n.role} '{n.name}'", file=sys.stderr)
    RESULTS.mkdir(exist_ok=True)
    out = RESULTS / f"grounding-{time.strftime('%Y%m%d-%H%M%S')}.json"
    out.write_text(json.dumps({"model": decider.name, "window": snap.app, "rows": rows},
                              ensure_ascii=False, indent=1))
    hits = sum(r["hit"] for r in rows)
    secs = [r["seconds"] for r in rows]
    print(f"| {decider.name} | {len(rows)} | {hits}/{len(rows)} | "
          f"{statistics.median(secs) if secs else 0:.2f} |")
    print(f"saved {out}", file=sys.stderr)
    return 0


def cmd_synthetic(args) -> int:
    from .synthetic import run

    r = run(args.model, args.base_url, args.profile)
    print(f"| {args.model} | synthetic | grounding {r['grounding_hits']}/{r['grounding_total']} "
          f"(median {r['grounding_median_s']:.2f} s) | tree {r['tree_ok']}/{r['tree_total']} "
          f"(median {r['tree_median_s']:.2f} s) |")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="waydive-bench", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    def model_args(sp):
        sp.add_argument("--model", default="qwen3-vl:4b-instruct-q4_K_M")
        sp.add_argument("--base-url", default="http://127.0.0.1:11434/v1")
        sp.add_argument("--profile", default="qwen-vl", choices=["qwen-vl", "ui-tars"])
        sp.add_argument("--live", action="store_true", help="actually use the desktop")

    c = sub.add_parser("check")
    c.add_argument("--base-url", default=None)
    c.set_defaults(fn=cmd_check)

    t = sub.add_parser("tasks")
    model_args(t)
    t.add_argument("--decider", choices=["scripted", "local"], default="local")
    t.add_argument("--mode", choices=["tree", "vision"], default="tree")
    t.add_argument("--tasks", default="all")
    t.add_argument("--repeat", type=int, default=1)
    t.add_argument("--max-steps", type=int, default=8)
    t.set_defaults(fn=cmd_tasks)

    g = sub.add_parser("grounding")
    model_args(g)
    g.add_argument("--limit", type=int, default=15)
    g.add_argument("--delay", type=float, default=3.0)
    g.set_defaults(fn=cmd_grounding, mode="vision")

    sy = sub.add_parser("synthetic", help="model check on a generated image, no desktop")
    model_args(sy)
    sy.set_defaults(fn=cmd_synthetic)

    args = p.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    raise SystemExit(main())
