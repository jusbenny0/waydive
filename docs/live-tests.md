# Live tests of the Rust rewrite

Everything here moves the real mouse and keyboard, so it runs only with
the owner's OK, in one go, on the laptop screen (eDP-1). Unit tests
(`cd rust && cargo test`) need no desktop and run any time.

```bash
PYTHON=<venv-with-gi>/bin/python scripts/live-tests.sh --live   # parity popup a11y pointer paste bench say
scripts/live-tests.sh --live confirm model    # needs a human click / Ollama
```

Without `--live` the script refuses to start. It asks "ano" once more
(`WAYDIVE_YES=1` skips the question), then checks that nobody is using the
computer (the pointer must not move for 15 s, otherwise it stops), builds the
release binary, restores the accessibility switch on exit and writes
everything to `live-results/<time>/` (`summary.txt` first). It closes only
windows it opened itself. `PYTHON` is only needed for the parity section (a
Python with `gi`, e.g. the venv of the Python version).

Before: move the mouse to the laptop screen, close nothing of yours in the
sandbox `~/waydive-bench` (it is recreated), do not touch mouse or keyboard
while it runs (about 2 minutes without `model`).

## Checklist

| # | Section | What is checked | Pass when |
|---|---|---|---|
| 1 | parity | Rust `observe` (via `waydive mcp`, dry run) vs Python `Desktop.observe()` on the same Dolphin window | `parity.diff` empty |
| 2 | popup | Right click on the first folder in Dolphin opens the context menu; `observe` lists it first; toplevels of the app dumped to `popup-toplevels.txt`; screenshot saved | header `popup open: [1]..[n]` present. Then by eye: are the `@(x,y)` of the menu items on the menu in `popup-shot.png`? If yes, popup elements may get pointer clicks (remove the AT-SPI-only rule in `controller.rs`, `in_popup`). If the header is missing, note the menu's real AT-SPI role and add it to `POPUP_ROLES` |
| 2b | settings (diagnostic, not in the default run) | System Settings opens, `mouse` is typed into the focused search field, `examples/snapshot --fields` prints each field's AT-SPI character count, text by count and text to the end, before and after | a field line contains `mouse`; else the probe shows whether the text is there but the count is 0, or the text never arrived (then see `settings-shot.png`) |
| 3 | a11y | Accessibility switch after the server ends by stdin close and by SIGTERM | both equal the value before the test |
| 4 | pointer | Closed-loop uinput pointer to 5 targets on eDP-1 (logical 1536×864), including corners | each target within ±1 px, ≤ 110 ms; (1530,860) near the edge does not hang |
| 5 | paste | `dolphin-paste-path` pastes a path into Dolphin's location bar; clipboard marker restored | task ✓ and clipboard back to `waydive-clipboard-marker` |
| 6 | bench | All 6 scripted sandbox tasks (`waydive bench tasks --decider scripted --live`) | 6/6 ✓ expected (not yet seen live; `dolphin-new-folder` now via the D-Bus action `create_dir`); compare times with `docs/benchmark.md` |
| 7 | confirm | `type_text` into Konsole opens the zenity dialog; human clicks Deny | `NOT DONE: denied by user`, nothing typed. Optionally rerun and wait 60 s: timeout must also deny |
| 8 | model | `bench synthetic` and two tasks with the local model (only if Ollama runs) | numbers comparable with Python in `docs/local-models.md` |
| 9 | MCP in Claude Code | manual: `claude mcp add --scope user waydive -- <path-to-waydive>/rust/target/release/waydive mcp`, new session, one Czech sentence, e.g. „Otevři v Dolphinu složku ~/waydive-bench/dokumenty a řekni mi, jaké soubory v ní jsou.“ | 17 tools listed, Claude uses list_apps/open_path/wait_for/find on its own, answer names `poznamka.txt`, a11y off again after the session |
| 10 | hand on the mouse | manual: ask the MCP client to click a Dolphin button and move the mouse during the move | the click is refused (`pointer was moved by someone else`), nothing clicked elsewhere |
| 11 | libei | deferred, see [libei.md](libei.md) | – |
| 12 | say | `list_apps`, `open_path` (new window if a Dolphin was already open), `wait_for`, `find`, `click_text`, `guide` in the sandbox | app listed, `found 'dokumenty'`, `poznamka.txt` found and clicked, no `NOT DONE` |

## Results

**21. 12. 2026, commit `4d4ae3e`** (during the run someone used another app, so
failures that need focus may be interference):

| Section | Result |
|---|---|
| parity | OK: Rust and Python `observe` identical (28 lines) |
| a11y | OK: switch restored after stdin close and after SIGTERM |
| pointer | OK for the 3 targets on screen: ±1 px in 35–106 ms. The 2 other targets were outside the screen (eDP-1 is 1536×864 logical); the pointer stopped at the edge and reported it, no hang. Targets fixed |
| say | OK: `list_apps` found Dolphin, `open_path` opened the folder, `wait_for` 0.6 s, `find` and `click_text` clicked `poznamka.txt` |
| popup | FAIL: with the context menu open `observe` returned an empty tree. Probable cause: the open menu is the "active" toplevel and was taken as the window. Fixed (`choose_frame`: menus are never the window; then active, then named like the window title); needs a rerun |
| paste | FAIL, but not the clipboard: the task (`dolphin-new-folder`) failed before pasting because F10 opens no dialog; the clipboard was unchanged. Paste now has its own task `dolphin-paste-path` |
| bench | 3/5: `dolphin-open-folder` 1.2 s, `kate-type-save` 0.4 s, `switch-window` 0.01 s OK; `dolphin-new-folder` (F10, same as Python); `settings-search` typed but the check did not find `mouse` (rerun without interference) |

**21. 12. 2026, second run, commit `d7a6659`** (nobody touched the desktop):
parity, a11y, pointer, paste, say OK. popup MISSING: `observe` again empty,
with the app named by its window class, i.e. Dolphin was not yet registered
on the AT-SPI bus when the freshly started server (which had just switched
accessibility on) read it. Probable cause, fixed: the reader now waits up to
4 s after connecting for an app that is not registered yet, and the popup
section observes once before pressing the menu key. bench 4/6:
`dolphin-new-folder` (F10) and `settings-search` failed; both had already
been changed after this commit (`create_dir` action, keys fallback with a
report of what the field shows) and were not part of this run.

**21. 12. 2026, third run, commit `e73e73f`** (branch `windows`): parity,
a11y, pointer, paste, say OK; bench 5/6 (`dolphin-new-folder` now passes via
`create_dir`, 0.9 s). popup MISSING again: the reader fix (`189e058`) was
committed after this run started. `settings-search` failed (1.4 s): AT-SPI
insert and AT-SPI focus + keys both left the field without `mouse`; now a
real click on the field, Ctrl+A and keys follow, and a failure lists the
fields. The script stopped with "syntax error" in the model section because
it was edited while running (bash reads scripts piecewise); it is now one
block that bash reads whole before starting. The model section now reports
how many of its 2 tasks passed instead of always DONE.

**21. 12. 2026, fourth run, commit `189e058`** (started 17:31:59, before
`7c5f18a`; the script was edited during the run again, which explains the
model section's "local: can only be used in a function" and the missing
"a11y after"; the model tasks never ran): parity, a11y, pointer, paste, say
OK, bench 5/6. popup: the reader now sees Dolphin (fix confirmed), but the
Menu key opened no menu at all (screenshot and toplevel dump show none), so
the section now right-clicks the first folder. settings-search: the field
'Search' was focused, its text stayed empty after AT-SPI insert and keys;
`7c5f18a` adds a real click into the field (not in this run).

**21. 12. 2026, fifth run, commit `7c5f18a`**: parity, a11y, pointer, paste,
say OK, bench 5/6; the script ran through (a11y after: false). The model
section is not part of the default run (`--live model`; Ollama with
`qwen3-vl:4b` is up). popup: still the Menu key (the right-click change came
in `bc4bbac`, after this run). settings-search: after AT-SPI insert, a real
click, Ctrl+A and keys the focused field 'Search' still read as empty.
Suspected: the reader asks for `character_count` characters and the Qt Quick
field reports 0; the reader now reads to the end when the count is 0. The
`settings` section checks exactly this.

**21. 12. 2026, sixth run, commit `bc4bbac`**: same as the fifth. settings-search:
after typing, the list showed only 'Mouse & Touchpad' and 'Mouse', so the
search worked; the Qt Quick field's text reads as empty over AT-SPI. The
check now compares the module list with the one before typing (shorter and
still has an item named like 'mouse'). popup: the right click selected the
folder, no popup among the toplevels; the window screenshot cannot show a
popup. The section now keeps the a11y bus on throughout (no off/on between
processes), observes twice and saves the whole laptop screen
(`popup-monitor.png`) to tell whether a menu was open at all.

**21. 12. 2026, diagnostics `popup settings`, commit `2233b21`**: settings OK.
The probe showed the cause: `character_count` fails on the Qt Quick search
field (-1), text by count is empty, `get_text(0, -1)` returns `mouse`. The
reader's read-to-the-end fallback (`2233b21`) fixes it: verified live.
popup still MISSING after the right click (the folder got selected); the
window screenshot cannot show whether a menu opened. `e0a7626` adds the whole
laptop screen (`popup-monitor.png`) and keeps the a11y bus on.

**21. 12. 2026, full run, commit `89646da`**: parity, a11y, pointer, paste,
say OK, bench 6/6 (settings-search passes). popup MISSING, but
`popup-monitor.png` shows the open Dolphin context menu: the reader did not
see it. Measured: the menu is not among the application's AT-SPI children
(live, and in an isolated session: private D-Bus, virtual `kwin_wayland`, a
PyQt6 window with a QMenu, where it was found only through its `showing`
event). Fix
(`MenuWatch` in `atspi_tree.rs`): a thread registers for
`object:state-changed` events and remembers every shown menu; `observe` adds
the ones still showing. In the isolated run the watch found the `popup menu`;
the virtual compositor closed it at once (Qt reported it not visible), so the
"still showing" half is not verified. Not yet verified live; the popup
section sets `WAYDIVE_DEBUG_MENUS=1`, so `popup.txt` ends with the watched
menus (role, states, extents). Model (separate run): 0/2, the model clicked the same label
7 times and clicked 'Network' instead of switching windows; the agent now
flags a repeated action with no change and the prompt says how to open
folders and reach other windows.

## After the run
- Send `summary.txt` (and `popup.txt` + `shot-3.png`) to whoever reviews the run.
- Fix what failed on the work branch; write results into `docs/rust-plan.md`.
- Merge to `main` only after the owner's yes.

## Nested KWin (rule since 22. 12. 2026)

Run a nested `kwin_wayland --virtual` only through `scripts/nested-kwin.sh -- COMMAND`. It gives the
nested KWin its own D-Bus session, runtime, config, data and cache dirs (set before the bus daemon
starts, so activated services such as portals get them too), runs it under a 1.5 GB memory cap and
checks afterwards that the real KWin shortcut component is still active (exit 3 if not).
A nested KWin on the real session bus once took over kglobalaccel's `kwin` component and left
Alt+Tab dead after it exited.
