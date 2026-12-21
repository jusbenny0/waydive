# Rust rewrite: plan

Status 21. 12. 2026: **all parts done except 7 (libei, deferred on purpose)**.
94 unit tests (core 59, desktop 16, binary 19), none needs a desktop.

Checked live on Linux (run of 21. 12., commit `4d4ae3e`, see
[live-tests.md](live-tests.md)): `observe` identical to Python on Dolphin,
the uinput pointer ±1 px in 35–106 ms, the accessibility switch restored
after the server ends, the task-level tools in Dolphin, 3 of 5 scripted
benchmark tasks. Fixed after that run and waiting for the second one: popup
menus, paste, `dolphin-new-folder` (now via a D-Bus menu action),
`settings-search`. Never checked live: `waydive mcp` registered in Claude
Code, `waydive run` with a local model, the confirmation dialog with a human,
the hand-on-the-mouse check. Windows (part 10): type-checked only.

The Python version is the reference for the parity test; new features go to
Rust only (see "Switch-over" at the end).

## Why Rust (what actually improves)

| | Python today | Rust target |
|---|---|---|
| Install | venv with `--system-site-packages` (PyGObject from the system), 2 pip deps | one static-ish binary, no Python, no GObject |
| AT-SPI | PyGObject `Atspi` (C library via introspection), blocking | `atspi` crate over `zbus`, async, direct D-Bus; tree walk can be parallel per subtree |
| Popup menus | not visible (`snapshot` only walks the active window's frame) | Qt leaves popups out of the app's children, so a thread listens to AT-SPI `showing` events and remembers shown menus (`MenuWatch`); each `observe` lists the ones still showing first; an open menu is never taken for the window (fix after the first live run). Menus of other processes (the panel) are still not seen |
| Input | spawns `ydotool` per move (≈5–10 ms each, closed loop = 3–4 spawns) | uinput events written directly (`evdev`), no `ydotoold`; libei deferred (part 7) |
| Pointer feedback | spawns `kdotool getmouselocation` per step | still `kdotool` per step (kept on purpose, see below) |
| MCP | `mcp` Python SDK 2.x | own stdio JSON-RPC, 17 tools + prompt `do` |
| Platforms | KDE Plasma (Wayland) | KDE Plasma (Wayland) and Windows 10/11 from one code base |
| Typing | correct, via AT-SPI or clipboard | same (libei does not help here: the keymap comes from the compositor, the client cannot upload one) |

Speed: the decision step (model) dominates (0.2–1 s); Rust mainly cuts
perception (0.18 s → expected tens of ms, to be measured) and pointer
latency (no process spawns). The bigger wins are one binary, popup menus,
no ydotool daemon and the Windows port.

## Crates (as built)

| Area | Crate | Notes |
|---|---|---|
| AT-SPI (Linux) | `atspi` 0.30 (+ `zbus` 5, `tokio`) | pure Rust, async |
| KWin window geometry, pointer (Linux) | `kdotool` subprocess | kept on purpose |
| KDE menu actions (Linux) | `busctl` subprocess | `org.qtproject.Qt.QAction` objects of KXmlGui apps |
| Input (Linux) | `evdev` 0.13 (uinput) | libei deferred |
| Screenshot (Linux) | `spectacle` subprocess | KWin ScreenShot2 is restricted to authorised apps |
| Windows | `windows` 0.61 | UI Automation, SendInput, GDI, Win32, `WTSSendMessageW` |
| Image | `image` 0.25 | resize, PNG |
| MCP server | own stdio JSON-RPC instead of `rmcp` | fewer dependencies, protocol path fully unit tested |
| Local model | own HTTP/1.1 client over `std::net` + `serde_json` | only `http://` on loopback is accepted, so no TLS stack is needed |
| Safety | `regex` | Python rules plus Windows ones, all tested |
| Confirm dialog | `zenity` (Linux), system message box (Windows) | default No, timeout = No |
| CLI | hand-written argument parsing | `waydive mcp | apps | run | bench` |

## Layout

Cargo workspace in `rust/` next to the Python package:

```
rust/
  waydive-core/     geometry, safety, keys, tree filter, pointer loop, controller,
                    find/apps logic, Windows mappings (win.rs)          (no I/O, unit tests)
  waydive-desktop/  desktop.rs facade; Linux: AT-SPI, KWin, uinput, Spectacle,
                    KDE actions; Windows: win/ (UIA, SendInput, GDI)   (I/O, chosen by cfg)
  waydive/          binary: mcp | apps | run | bench, local VLM client
```

## Parts

1. **Core** (done) – port `geometry.py`, `safety.py` (assess, Luhn, regexes), key
   combo parsing, `parse_json_action`, `parse_ui_tars`. Port the matching
   Python tests. No desktop.
2. **Perception** (done, parity checked live) – AT-SPI snapshot with the
   same node filter and render format; KWin geometry via `kdotool`.
3. **Actions** (done; pointer and a11y checked live, paste waits for the second run) – uinput pointer with the closed loop (same fake-screen test as
   Python), keys, paste, AT-SPI actions and text insertion; controller with
   the lock, staleness check and confirmations; audit log.
4. **MCP server** (done) – own stdio JSON-RPC with the Python tools and
   names; handshake and tool tests without a desktop. Registration in Claude
   Code is done by the owner (live-tests row 9).
5. **Local model loop + bench** (done; `run` with a model not yet live) –
   `run`, `bench synthetic|grounding|tasks`; the benchmark is Linux only.
6. **Popup menus** (done; menus found through AT-SPI events since the full run of 21. 12., live rerun pending) – see table; new feature,
   not in Python. Popup elements are acted on through AT-SPI actions only
   until their coordinates are confirmed live.
7. **libei** instead of uinput (deferred on purpose) – see [libei.md](libei.md): every
   `ashpd` release needs zbus 6 while `atspi` is on zbus 5 (two D-Bus stacks
   in one binary), the portal asks the user on every start until a restore
   token is stored, and libei does not help typing (the keymap comes from the
   compositor). uinput already gives ±1 px in under 30 ms, so the switch has
   no user-visible gain today.
8. **"Just say it"** (done, checked live in Dolphin) – task-level MCP tools on top of observe/act:
   `list_apps`, `find`, `click_text`, `wait_for`, `guide`, user-folder names
   in `open_path`, `launch_app` that shows a running tray-only app over D-Bus
   (`org.freedesktop.Application.Activate`), MCP prompt `do`, longer server instructions (in the style
   of the Blender MCP server). Pure logic in `waydive-core/src/find.rs`.
9. **App actions** (done, D-Bus trigger checked on a hidden Dolphin) – KDE apps export every menu/toolbar action over D-Bus
   (`/<app>/<Window>_<n>/actions/<name>`, `org.qtproject.Qt.QAction.trigger`;
   Dolphin: 132). MCP tools `app_actions` / `app_action`, destructive ones
   (delete, trash, quit, close …) ask the human. The bench task
   `dolphin-new-folder` uses `create_dir` instead of F10, which never opened the
   dialog. Code: `waydive-desktop/src/kde_actions.rs`.

10. **Windows** (written, type-checked, never run) – same MCP tools on Windows 10/11, platform chosen with
    `cfg(target_os)` behind `waydive-desktop/src/desktop.rs`. UI Automation
    (one cached subtree per observe, on a worker thread because COM pointers
    are not `Send`), SendInput (absolute moves in the shared closed loop,
    unicode text), GDI capture, Win32 windows, message-box confirmation with
    timeout = No. Pure mappings (virtual keys, UIA control types and states,
    text events, app ids, executables, Windows safety rules) live in
    `waydive-core/src/win.rs` and `safety.rs` with tests. `bench` and
    `app_actions` stay KDE only. Checked: `cargo check --target
    x86_64-pc-windows-gnu --all-targets`, clean (this machine has no
    rustup: the check used the official rustc 1.100.1 with the
    windows-gnu std via `RUSTC=`, because Arch's rustc rejects the
    official std). Not checked: linking, running, anything live.
    Details and the first-run checklist: [windows.md](windows.md).

Kept on purpose: window geometry and pointer position still come from
`kdotool` (one short process per call). KWin scripting over D-Bus would save
a few ms per call but needs a script loaded into KWin; not worth it while the
model step takes 0.2–1 s.

Commits: parts 1–6 `79da97a`, `0e55ddd`, `4c5a9e4`, `7e3ffda`, `198acc2` and
earlier on `rust-perception` / `rust-actions`; parts 8–9 and the live-run
fixes on `rust-actions` up to `1f55f2a`; part 10 on branch `windows`.

Switch-over (decided 21. 12.): the README already recommends the Rust binary
as the MCP server; the Python package stays where it is as the reference for
the parity test (moving it to `legacy/` would only break paths in docs and
scripts). It gets bug fixes, no new features.
