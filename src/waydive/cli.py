"""``waydive-run``: give one task to the local vision model and let it act.

Example::

    waydive-run "V Dolphinu otevři složku Stažené"
    waydive-run --mode vision --max-steps 6 "Open the folder projekty"
    waydive-run --dry-run "..."     # model decides, nothing reaches the desktop

The model runs on this machine (Ollama by default); the screen never leaves
it. Risky actions (terminals, passwords, payments) still ask in a dialog.
Stop a run with Ctrl+C.
"""

from __future__ import annotations

import argparse
import sys


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="waydive-run", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("task", help="what to do, in plain language")
    p.add_argument("--model", default="qwen3-vl:4b-instruct-q4_K_M")
    p.add_argument("--base-url", default="http://127.0.0.1:11434/v1")
    p.add_argument("--profile", default="qwen-vl", choices=["qwen-vl", "ui-tars"])
    p.add_argument("--mode", default="tree", choices=["tree", "vision"],
                   help="tree = accessibility list (fast, default); vision = screenshot")
    p.add_argument("--max-steps", type=int, default=8)
    p.add_argument("--dry-run", action="store_true", help="log actions, do not perform them")
    args = p.parse_args(argv)

    from .agent import run_task
    from .atspi import A11yBus
    from .controller import Desktop
    from .deciders.local_vlm import LocalVLM

    decider = LocalVLM(args.model, base_url=args.base_url, profile=args.profile, mode=args.mode)
    with A11yBus():
        desk = Desktop(dry_run=args.dry_run)
        res = run_task(desk, decider, args.task, mode=args.mode, max_steps=args.max_steps,
                       image_target=decider.image_target if args.mode == "vision" else None)
    for s in res.steps:
        print(f"{s.index}. {s.action}  ({s.decide_s:.2f} s model)  {s.detail}")
    if res.finished:
        print("hotovo (model říká, že úkol splnil)")
        return 0
    print(f"nedokončeno: {res.error or 'došly kroky'}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
