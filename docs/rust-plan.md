# Rust rewrite: plan

Status 20. 12. 2026: part 1 (core) done. Part 2 (perception): AT-SPI reader
checked live on Dolphin, output identical to Python (36 elements), 48-64 ms
vs 55-82 ms in Python (release build, sequential D-Bus calls; not yet
parallel). KWin geometry still via `kdotool` in the example. Part 3 started:
closed-loop pointer over a uinput device checked live: ±1 px in 19-28 ms
(Python: 70-100 ms); targets off screen fail fast at the edge.
The Python version stays the reference until the Rust one does everything it does.

## Why Rust (what actually improves)

| | Python today | Rust target |
|---|---|---|
| Install | venv with `--system-site-packages` (PyGObject from the system), 2 pip deps | one static-ish binary, no Python, no GObject |
| AT-SPI | PyGObject `Atspi` (C library via introspection), blocking | `atspi` crate over `zbus`, async, direct D-Bus; tree walk can be parallel per subtree |
| Popup menus | not visible (`snapshot` only walks the active window's frame) | subscribe to AT-SPI events (`window:activate`, `object:state-changed:showing`) and track popup toplevels; the event API is first-class in the crate |
| Input | spawns `ydotool` per move (≈5–10 ms each, closed loop = 3–4 spawns) | write uinput events directly (`evdev`/`input-linux`), later libei (`reis`) with the RemoteDesktop portal, so no `ydotoold` and no group `input` |
| Pointer feedback | spawns `kdotool getmouselocation` per step | KWin D-Bus scripting via `zbus` kept in one connection |
| MCP | `mcp` Python SDK 2.x | `rmcp` (official Rust SDK) |
| Typing | correct, via AT-SPI or clipboard | same, plus virtual keymap upload with libei so Unicode can be typed without the clipboard |

Speed: the decision step (model) dominates (0.2–1 s); Rust mainly cuts
perception (0.18 s → expected tens of ms, to be measured) and pointer
latency (no process spawns). The bigger wins are one binary, popup menus via
events and no ydotool daemon.

## Crates

| Area | Crate | Notes |
|---|---|---|
| AT-SPI | `atspi` 0.30 (+ `zbus` 6) | pure Rust, async (tokio feature) |
| KWin window geometry, pointer | `zbus` + KWin scripting (`org.kde.KWin /Scripting`) | replaces `kdotool` calls |
| Input | `evdev` 0.13 (uinput) first; `reis` 0.7 (libei) later | libei needs the XDG RemoteDesktop portal, which shows a one-time KDE prompt — good for safety |
| Screenshot | `spectacle` subprocess at first; later XDG Screenshot portal via `ashpd` | same behaviour as now |
| Image | `image` 0.25 | resize, PNG |
| MCP server | `rmcp` 3.x (stdio) | same 10 tools, same names |
| Local model | `reqwest` (blocking or async) + `serde_json` | loopback-only check stays |
| Safety | `regex` | same rules, same tests |
| Confirm dialog | `zenity` subprocess | unchanged |
| CLI | `clap` | `waydive run`, `waydive bench`, `waydive mcp` as subcommands of one binary |

## Layout

Cargo workspace in `rust/` next to the Python package:

```
rust/
  waydive-core/     geometry, safety, key parsing, action schema, JSON parsing  (no I/O, unit tests)
  waydive-desktop/  AT-SPI, KWin, input, screenshot, audit log                    (Linux I/O)
  waydive/          binary: mcp | run | bench, local VLM client
```

## Parts (each must pass its tests before the next)

1. **Core** – port `geometry.py`, `safety.py` (assess, Luhn, regexes), key
   combo parsing, `parse_json_action`, `parse_ui_tars`. Port the matching
   Python tests. No desktop.
2. **Perception** – AT-SPI snapshot with the same node filter and render
   format; KWin geometry over D-Bus. Test against a recorded tree fixture;
   one live check (read-only) needs Adam's OK.
3. **Actions** – uinput pointer with the closed loop (same fake-screen test as
   Python), keys, paste, AT-SPI actions and text insertion; controller with
   the lock, staleness check and confirmations; audit log.
4. **MCP server** – `rmcp` with the same tools; handshake test like the
   Python one (no desktop).
5. **Local model loop + bench** – `run`, `bench synthetic|grounding|tasks`.
6. **Popup menus** – AT-SPI event listener; new feature, not in Python.
7. **libei** instead of uinput (optional, after measuring).

Switch-over: when parts 1–5 pass and a live run matches the Python numbers,
the README points to the Rust binary and Python moves to `legacy/`.
