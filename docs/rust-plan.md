# Rust rewrite: plan

Status 21. 12. 2026: parts 1–6 and 8–10 written, part 7 (libei) deferred,
92 unit tests (core 57, desktop 16, binary 19), no desktop needed for any
of them. Part 10 (Windows) type-checks but has never run on Windows.
Checked live earlier the same day (before live testing was paused): the
AT-SPI reader gives output identical to Python on Dolphin (36 elements,
48–64 ms vs 55–82 ms), the closed-loop uinput pointer reaches ±1 px in
19–28 ms (Python 70–100 ms). Not yet checked live: the controller actions,
`waydive mcp` against a real client, `waydive run`, `waydive bench --live`,
popups, clipboard restore. All of that is in `scripts/live-tests.sh` and
[live-tests.md](live-tests.md), to run in one go with the owner's OK.
Part 7 (libei) is deferred, see [libei.md](libei.md).
The Python version stays the reference until the Rust one does everything it does.

## Why Rust (what actually improves)

| | Python today | Rust target |
|---|---|---|
| Install | venv with `--system-site-packages` (PyGObject from the system), 2 pip deps | one static-ish binary, no Python, no GObject |
| AT-SPI | PyGObject `Atspi` (C library via introspection), blocking | `atspi` crate over `zbus`, async, direct D-Bus; tree walk can be parallel per subtree |
| Popup menus | not visible (`snapshot` only walks the active window's frame) | done by polling: each `observe` also reads showing `popup menu`/`menu` toplevels of the same app and lists them first (no event listener needed for the same app; menus of other processes, e.g. the panel, are still not seen) |
| Input | spawns `ydotool` per move (≈5–10 ms each, closed loop = 3–4 spawns) | write uinput events directly (`evdev`/`input-linux`), later libei (`reis`) with the RemoteDesktop portal, so no `ydotoold` and no group `input` |
| Pointer feedback | spawns `kdotool getmouselocation` per step | KWin D-Bus scripting via `zbus` kept in one connection |
| MCP | `mcp` Python SDK 2.x | `rmcp` (official Rust SDK) |
| Typing | correct, via AT-SPI or clipboard | same (libei does not help here: the keymap comes from the compositor, the client cannot upload one) |

Speed: the decision step (model) dominates (0.2–1 s); Rust mainly cuts
perception (0.18 s → expected tens of ms, to be measured) and pointer
latency (no process spawns). The bigger wins are one binary, popup menus via
events and no ydotool daemon.

## Crates

| Area | Crate | Notes |
|---|---|---|
| AT-SPI | `atspi` 0.30 (+ `zbus` 5) | pure Rust, async (tokio feature) |
| KWin window geometry, pointer | `zbus` + KWin scripting (`org.kde.KWin /Scripting`) | replaces `kdotool` calls |
| Input | `evdev` 0.13 (uinput) first; `reis` 0.7 (libei) later | libei needs the XDG RemoteDesktop portal, which shows a one-time KDE prompt — good for safety |
| Screenshot | `spectacle` subprocess at first; later XDG Screenshot portal via `ashpd` | same behaviour as now |
| Image | `image` 0.25 | resize, PNG |
| MCP server | own stdio JSON-RPC (≈250 lines) instead of `rmcp` | same 10 tools, same names; fewer dependencies, protocol path fully unit tested |
| Local model | own HTTP/1.1 client over `std::net` + `serde_json` | only `http://` on loopback is accepted, so no TLS stack is needed |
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
   one live check (read-only) needs the owner's OK.
3. **Actions** – uinput pointer with the closed loop (same fake-screen test as
   Python), keys, paste, AT-SPI actions and text insertion; controller with
   the lock, staleness check and confirmations; audit log.
4. **MCP server** – `rmcp` with the same tools; handshake test like the
   Python one (no desktop).
5. **Local model loop + bench** – `run`, `bench synthetic|grounding|tasks`.
6. **Popup menus** – polling of popup toplevels (see table); new feature,
   not in Python. Popup elements are acted on through AT-SPI actions only
   until their coordinates are confirmed live.
7. **libei** instead of uinput – deferred, see [libei.md](libei.md): every
   `ashpd` release needs zbus 6 while `atspi` is on zbus 5 (two D-Bus stacks
   in one binary), the portal asks the user on every start until a restore
   token is stored, and libei does not help typing (the keymap comes from the
   compositor). uinput already gives ±1 px in under 30 ms, so the switch has
   no user-visible gain today.
8. **"Just say it"** – task-level MCP tools on top of observe/act:
   `list_apps`, `find`, `click_text`, `wait_for`, `guide`, user-folder names
   in `open_path`, `launch_app` that shows a running tray-only app over D-Bus
   (`org.freedesktop.Application.Activate`), MCP prompt `do`, longer server instructions (in the style
   of the Blender MCP server). Pure logic in `waydive-core/src/find.rs`.

9. **App actions** – KDE apps export every menu/toolbar action over D-Bus
   (`/<app>/<Window>_<n>/actions/<name>`, `org.qtproject.Qt.QAction.trigger`;
   Dolphin: 132). MCP tools `app_actions` / `app_action`, destructive ones
   (delete, trash, quit, close …) ask the human. The bench task
   `dolphin-new-folder` uses `create_dir` instead of F10, which never opened the
   dialog. Code: `waydive-desktop/src/kde_actions.rs`.

10. **Windows** – same MCP tools on Windows 10/11, platform chosen with
    `cfg(target_os)` behind `waydive-desktop/src/desktop.rs`. UI Automation
    (one cached subtree per observe, on a worker thread because COM pointers
    are not `Send`), SendInput (absolute moves in the shared closed loop,
    unicode text), GDI capture, Win32 windows, message-box confirmation with
    timeout = No. Pure mappings (virtual keys, UIA control types and states,
    text events, app ids, executables, Windows safety rules) live in
    `waydive-core/src/win.rs` and `safety.rs` with tests. `bench` and
    `app_actions` stay KDE only. Checked: `cargo check --target
    x86_64-pc-windows-gnu --all-targets`, clean. Not checked: linking,
    running, anything live. Details: [windows.md](windows.md).

Kept on purpose: window geometry and pointer position still come from
`kdotool` (one short process per call). KWin scripting over D-Bus would save
a few ms per call but needs a script loaded into KWin; not worth it while the
model step takes 0.2–1 s.

Done: 1–6 (commits `79da97a`, `0e55ddd`, `4c5a9e4`, `7e3ffda`, `198acc2` and
earlier on `rust-perception` / `rust-actions`).

Switch-over (decided 21. 12.): the README already recommends the Rust binary
as the MCP server; the Python package stays where it is as the reference for
the parity test (moving it to `legacy/` would only break paths in docs and
scripts). It gets bug fixes, no new features.
