# Benchmark

Machine: Arch Linux, KDE Plasma 6.8.4 Wayland, two outputs (2560×1600 and
1920×1080, both at 1.25 scale), RTX 4060 Laptop 8 GB, Python 3.14.

## Measured so far (17. 12. 2026)

Building blocks first, then a short live run (19:17–19:21, about 4 minutes,
Dolphin only) of the control layer **without a model**. No model has been
measured yet.

| Building block | Result | How |
|---|---|---|
| AT-SPI walk of a Dolphin window | 728 nodes in **0.18 s** | `gi.repository.Atspi`, full recursive walk incl. names, roles, extents, states |
| AT-SPI coordinates | window-local on Wayland (frame at 0,0; KWin had the window at 446,286); AT-SPI frame height 635 vs KWin 663 → ≈28 px titlebar | compared with `kdotool getwindowgeometry` |
| AT-SPI actions | buttons in the breadcrumb have `Press`/`Set Focus`; Places list items only `Toggle` (select); toolbar "Back" has **no** action | `get_action_iface()` |
| Pointer, `ydotool --absolute` | **unusable**: targets off by hundreds of px | libinput acceleration |
| Pointer, closed loop (relative + KWin feedback) | **±1 px in 0.07–0.10 s** (3–4 iterations), across both outputs | 6 targets incl. second monitor |
| Screenshot, `spectacle -b -n -a` | **0.39 s**, 2560×1545 px (physical px; window not recorded, so the scale match is derived, not measured) | one capture |
| Screenshot, `grim` | not supported by KWin | — |

### Live control layer (no model), 17. 12. 19:17–19:21

| Test | Result | Time |
|---|---|---|
| `dolphin-open-folder` (scripted): observe → double-click `projekty` → observe → double-click `web` (pointer, closed loop) | **3/3 OK** | 0.8–0.9 s per task |
| Typing a path with diacritics (`…/žluťoučká složka`) into Dolphin's location bar, Enter, folder opens - AT-SPI `insert_text` | **2/2 OK** | 0.55–0.59 s (incl. Ctrl+L, observe, Ctrl+A, Enter, wait for title) |
| Same via clipboard paste | **2/2 OK** | 0.80 s |
| `dolphin-new-folder` (scripted) | **0/3** | F10 and Ctrl+Shift+N did not open the "New Folder" dialog (keys do arrive: Ctrl+L, Ctrl+A, Enter work) |
| Right-click context menu | opens, but **not visible in AT-SPI** (no popup toplevel under the app) | — |

Bugs found and fixed in the run: PyGObject's `get_text_iface()` returns the
accessible itself, so Text/EditableText methods must be called via
`Atspi.Text.*`/`Atspi.EditableText.*`; `wl-copy` forked daemon inherited
stdout and blocked callers reading it.

Open: popup menus (context menus, hamburger menu) are not in the tree read by
`snapshot()`, so menus need screenshots or keyboard navigation for now; the
"New Folder" shortcut needs a different approach (menu or toolbar).

Probe scripts were not committed; the measured logic lives in
`waydive/input.py` (`Pointer`) and `waydive/atspi.py`.

### Local model without the desktop (`waydive-bench synthetic`), 17. 12.

Qwen3-VL-4B-Instruct Q4_K_M on Ollama (`ollama-cuda` 0.40.21), RTX 4060
Laptop. Generated 1280×800 image with 15 labelled buttons; VRAM in use with
the model loaded: 6.6 GB of 8 GB (desktop included).

| Check | Run 1 (cold) | Run 2 (warm) |
|---|---|---|
| Grounding: point inside the named button (vision, 0–1000 grid) | 15/15, median 0.93 s (first call 3.6 s, model load) | 15/15, median **0.29 s** |
| Tree mode: pick the right element for a goal (text only, ~516 input tokens) | 5/5, median 0.27 s | 5/5, median **0.17 s** |

This confirms the 0–1000 coordinate convention of Qwen3-VL through Ollama
(all points landed inside their boxes after conversion). A synthetic image is
easier than a real window; the real numbers come from `grounding` and
`tasks` with `--live`.

## Tasks

Sandbox folder `~/waydive-bench`, re-created before every task.

| id | goal | check |
|---|---|---|
| dolphin-open-folder | open `projekty` → `web` in Dolphin | active window title starts with `web` |
| dolphin-new-folder | create folder `pokus-123` | folder exists on disk |
| dolphin-paste-path (Rust) | paste the path of `projekty/web` into the location bar | active window title starts with `web`; live-tests also checks the clipboard is restored |
| kate-type-save | type a Czech sentence with diacritics into Kate and save | file content (needs `kate`, not installed) |
| switch-window | bring System Settings to front | KWin active window class |
| settings-search | type `mouse` into System Settings search | AT-SPI value of the search field |

Scripted reference solutions (e.g. F10 for "Create Folder" in Dolphin) are
untested guesses until the first live run. Teardown closes only new windows
of Dolphin, System Settings and Kate that appeared during a task.

## Results

| config | grounding hits | tasks ok | s/step (decide) | s/step (total) |
|---|---|---|---|---|
| scripted (no model, control layer only) | — | open-folder 3/3, new-folder 0/3 | — | 0.4–0.45 (2 steps in 0.8–0.9 s) |
| Claude via MCP (Claude Code subscription) | — | not run | not run | not run |
| Qwen3-VL-4B, tree mode (Ollama) | — | not run (synthetic: 5/5) | 0.17 s (synthetic, warm) | not run |
| Qwen3-VL-4B, vision mode (Ollama) | not run (synthetic: 15/15) | not run | 0.29 s (synthetic grounding, warm) | not run |
| UI-TARS-1.5-7B, vision (llama.cpp) | not run | not run | not run | not run |
| Claude Haiku 5.5 via API | dropped: no API key (decision 17. 12.) | | | |

## How to run (only on the user's go)

```bash
waydive-bench check --base-url http://127.0.0.1:11434/v1
waydive-bench tasks --decider scripted --live --repeat 3          # control layer
waydive-bench grounding --model qwen3-vl:4b-instruct-q4_K_M --live                 # no input events
waydive-bench tasks --decider local --model qwen3-vl:4b-instruct-q4_K_M --mode tree --live --repeat 3
waydive-bench tasks --decider local --model qwen3-vl:4b-instruct-q4_K_M --mode vision --live --repeat 3
```

Each run writes `bench-results/*.json` (git-ignored) and prints a Markdown
table to paste here. For Claude via MCP: register the server
(`claude mcp add waydive -- .venv/bin/waydive-mcp`), give Claude Code the
task goal from the table above, and time it from the audit log
(`~/.local/state/waydive/audit-*.jsonl`, every action has a
timestamp and duration).
