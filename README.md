# Waydive

*Česky: [README.cs.md](README.cs.md)*

Computer use for **KDE Plasma 6 on Wayland**, built for privacy. An AI model
operates your desktop apps the way a person would: it reads what is in the
window, clicks, types and presses keys. The model can be **Claude** (through
Claude Code, as an MCP server) or a **local vision model** on your own GPU.

> Status: **early prototype (0.1)**. Clicking and typing (including Czech
> diacritics) work end to end in Dolphin on Plasma 6.8.4. The local model
> (Qwen3-VL-4B) is measured offline only, not yet on a live desktop. Popup
> and context menus are not yet visible to the model. See
> [docs/benchmark.md](docs/benchmark.md) for exactly what has been measured.

## What it is, in one paragraph

A Python program (about 2,800 lines, Python ≥ 3.12, Apache-2.0) that sits
between an AI model and the KDE desktop. It gives the model a short text list
of the elements in the active window (buttons, fields, list items, with
numbers), lets the model say "click 12" or "type this into 7", checks whether
the action is risky, asks you if it is, and then performs it with real mouse
and keyboard input. It does **not** contain a model; it connects to one.

## When to use it

As a last resort. Desktop control moves your real mouse and keyboard, so a
CLI, an API, plain files or a browser automation tool is almost always the
better route. Use this when a task only exists in a desktop GUI. The MCP
server tells Claude the same thing.

## How it works

```
 model ── Claude Code (MCP server, stdio)      ── or ──  local VLM (Ollama / llama.cpp, loopback only)
   │
 controller: safety policy → confirmation dialog (zenity) → audit log → dry-run switch
   │
 ├─ perception: AT-SPI tree of the active window → element list with ids
 │              + window position from KWin (kdotool) → global coordinates
 │              + Spectacle screenshot as fallback
 └─ actions:    AT-SPI actions / text insertion where the app supports it,
                otherwise mouse via ydotool (uinput) with closed-loop positioning,
                keys via ydotool, text via AT-SPI or clipboard paste
```

### 1. Seeing: the accessibility tree (AT-SPI)

KDE apps expose their widgets to screen readers through AT-SPI. The tool
switches the accessibility bus on (`org.a11y.Status.IsEnabled`) at the first
use and restores the previous value on exit. It walks the active window
(a Dolphin window of ~700 nodes takes ~0.18 s), keeps visible, interactive
elements and renders them compactly:

```
window: 'Documents — Dolphin' app: dolphin
  [12] push button 'Create Folder' actions=Press @(812,94)
  [13] text 'Location' value='/home/user/Documents' {focused} @(640,94)
```

A text-only model can act on that list, which is faster, cheaper and more
private than sending pixels. Screenshots (Spectacle) are a fallback for apps
or widgets that expose nothing.

### 2. Coordinates on Wayland

Wayland hides global window positions from clients, and AT-SPI reports
coordinates relative to the window. The tool asks KWin for the window
geometry through `kdotool`, works out the titlebar height (KWin frame height
minus the AT-SPI client height) and converts to global logical coordinates.
Screenshots are in physical pixels (e.g. ×1.25), so there is exactly one
conversion function for image pixels → screen points.

### 3. Clicking: closed-loop pointer

`ydotool mousemove --absolute` lands hundreds of pixels off on Plasma because
libinput pointer acceleration distorts it. Instead the pointer moves in
relative steps, reads its real position back from KWin after each step and
corrects, adapting to the acceleration as it goes. Measured: ±1 px in
0.07–0.10 s across two monitors. Where the app offers an AT-SPI action
(e.g. a button's "Press"), that is used instead of the mouse.

### 4. Typing on Wayland

`ydotool type` sends US-layout keycodes, so non-ASCII text (and anything typed
while a non-US layout is active) comes out wrong. Text therefore goes in
through AT-SPI `insert_text` where the field supports it, otherwise through the
clipboard (`wl-copy` + Ctrl+V, previous clipboard restored). Keys and
shortcuts (`ctrl+l`, `enter`) go through ydotool as raw keycodes.

### 5. Deciding: Claude or a local model

* **Claude via Claude Code.** `waydive-mcp` is an MCP server (stdio) with the
  tools `observe`, `screenshot`, `click`, `click_in_screenshot`, `type_text`,
  `press_key`, `scroll`, `launch_app`, `open_path`, `focus_window`. Acting
  tools return the fresh element list, so one tool call is usually one step.
  Claude Code runs the loop; window contents you let it observe go to
  Anthropic as part of the conversation.
* **Local model.** `waydive-run "task"` runs its own loop with a vision-language
  model on an OpenAI-compatible endpoint on this machine (Ollama by default;
  the code refuses any non-loopback address). Two modes: `tree` (the element
  list as text) and `vision` (a screenshot; the model returns a point).
  Default model: Qwen3-VL-4B-Instruct, which fits an 8 GB laptop GPU. See
  [docs/local-models.md](docs/local-models.md).

## Safety

* **No auto-approval.** Actions in terminals, password fields, anything that
  looks like payment or banking (keywords, card numbers via Luhn check), and
  windows of polkit, KWallet, pinentry, KRunner and password managers need a
  human "Allow once" in a dialog. Default button is deny; no answer in 60 s
  means deny.
* Risk is judged on the element actually acted on: the element id, the element
  under a coordinate click, or the focused element for typing and keys.
* One action at a time; while a confirmation is open, other actions are
  refused, so the model cannot click its own approval.
* Element ids are refused if the active window changed since the last look.
* `WAYDIVE_DRY_RUN=1`: the model sees the desktop, nothing is executed.
* **No telemetry.** A local audit log (`~/.local/state/waydive/`,
  mode 0700) records every action with timing; typed text is stored only as
  its length.

## Install

Arch Linux / Plasma 6 Wayland. System packages:

```bash
sudo pacman -S --needed at-spi2-core python-gobject kdotool ydotool spectacle wl-clipboard zenity
systemctl --user enable --now ydotool   # your user must be in group "input"
```

Python (the venv needs system site packages for `gi`/Atspi):

```bash
git clone <repo-url> waydive && cd waydive
python -m venv --system-site-packages .venv
.venv/bin/pip install -e ".[dev]"
.venv/bin/pytest            # 27 tests, no desktop needed
```

### With Claude Code (Rust binary, recommended)

```bash
sudo pacman -S --needed at-spi2-core kdotool spectacle wl-clipboard zenity rust
cd rust && cargo build --release && cd ..       # -> rust/target/release/waydive
claude mcp add --scope user waydive -- "$PWD/rust/target/release/waydive" mcp
claude mcp list                                 # waydive: ✓ Connected
```

The binary needs write access to `/dev/uinput` (group `input`), no `ydotoold`.
Trial run that sees the desktop but changes nothing: add `-e WAYDIVE_DRY_RUN=1`
before `--`. Remove with `claude mcp remove --scope user waydive`. Only one
server named `waydive` should be registered (Rust or Python, not both).

Then just say what you want, in any language:

> *Otevři v Dolphinu Stažené a najdi poslední PDF.*
> *In System Settings, turn on Night Light.*

The server tells Claude how to work (its MCP instructions), and besides the
low-level tools it has task-level ones: `list_apps` (open windows, installed
apps, user folders), `open_path` (accepts "Stažené", "Downloads", "~/x"),
`wait_for`, `find` and `click_text` (by visible label, case and diacritics
ignored), `app_actions` / `app_action` (any menu command of a KDE app over
D-Bus, no menu has to be opened) and `guide` (recipes and shortcuts for Dolphin, Kate, System
Settings, Konsole, Okular, file dialogs, tray apps, browsers). `launch_app` on an
app that already runs only as a tray icon brings its window back over D-Bus. The MCP prompt `do`
(`/mcp__waydive__do <task>` in Claude Code) wraps one sentence into that
procedure. Loading the server does nothing to the desktop; AT-SPI is switched
on at the first tool call and back off when the server ends.

### On Windows (written, not yet run)

The Rust binary also builds for Windows 10/11 with the same 17 MCP tools:
UI Automation instead of AT-SPI, `SendInput` instead of uinput, a system
message box (default No, timeout = No) for confirmations, Windows safety rules
(PowerShell/cmd, UAC and sign-in windows, `del /s`, `Remove-Item -Recurse` …).
It type-checks from Linux but has **not been run on Windows yet**. In PowerShell:

```powershell
cd waydive\rust; cargo build --release
claude mcp add --scope user waydive -- "$PWD\target\release\waydive.exe" mcp
```

Install details, what differs and the first-run checklist:
[docs/windows.md](docs/windows.md).

### With Claude Code (Python)

```bash
claude mcp add --scope user waydive -- "$PWD/.venv/bin/waydive-mcp"
```

Same low-level tools, no task-level tools, no popup menus.

### With a local model

```bash
sudo pacman -S ollama-cuda && sudo systemctl enable --now ollama
ollama pull qwen3-vl:4b-instruct-q4_K_M    # not plain qwen3-vl:4b (slow "thinking" build)
.venv/bin/waydive-bench check                 # is the endpoint up and the model there?
.venv/bin/waydive-run "In Dolphin open the folder projects"
.venv/bin/waydive-run --mode vision "Click the Search button"
.venv/bin/waydive-run --dry-run "..."         # decide only, execute nothing
```

## Limitations (0.1)

* Popup and context menus are not in the tree yet (screenshot or keyboard).
* Some shortcuts did not work in tests (Dolphin "New Folder" via F10 / Ctrl+Shift+N).
* AT-SPI `insert_text` inserts next to a selection instead of replacing it.
* Hidden tab pages can still report as showing, so lists may contain duplicates.
* Pasted text lands in Klipper's clipboard history.
* The accessibility switch is restored on normal exit and SIGTERM, not SIGKILL.
  With several servers at once (one per Claude Code session) the last one to
  switch it on turns it off; the others switch it on again at their next look.
* Apps started before accessibility was switched on may need a restart.
* Tested only on one machine (Arch, Plasma 6.8.4, two outputs at 1.25 scale).

## Rust version (preview)

[`rust/`](rust/README.md) holds a rewrite as one binary (`waydive mcp | run |
bench | apps`) with the same safety rules and the 10 low-level MCP tools of the
Python version, plus the task-level tools above, app menu actions over D-Bus,
an attempt to list popup menus (not verified, see below) and a pointer that
refuses to click when someone else moves the mouse.

* Checked live (one machine, 21. 12. 2026): `observe` identical to Python on
  Dolphin; the uinput pointer within ±1 px in 35–106 ms; the accessibility
  switch restored after the server ends; the task-level tools (`list_apps`,
  `open_path`, `wait_for`, `find`, `click_text`) in Dolphin; scripted
  benchmark tasks 6/6: opening folders, a new folder via the app's menu
  action, pasting a path, typing and saving in Kate, switching windows,
  System Settings search.
* Known limits, not verified live: **popup and context menus** (Qt does not
  list them among the app's children; a watch of AT-SPI events was written
  for this but has not passed a live run, so use the keyboard or a
  screenshot); **tasks driven by the local model** (`waydive run`, `bench
  tasks --decider local`: 0/2 so far); `waydive mcp` registered in Claude
  Code; the hand-on-the-mouse check. 95 unit tests need no desktop. Details:
  [docs/live-tests.md](docs/live-tests.md).

## Benchmark

`waydive-bench` never touches the desktop without `--live`. Tasks run in a
sandbox folder `~/waydive-bench`; `--decider scripted` measures the control
layer without a model; `synthetic` checks a model on a generated image.
Results: [docs/benchmark.md](docs/benchmark.md).

## License

Apache-2.0. Inspired by the idea (not the code) of
[Open Skydive](https://github.com/Valen-Team/open-skydive).
