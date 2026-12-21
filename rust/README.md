# Waydive in Rust

One binary, `waydive`, replacing the Python package: same safety rules, the
same low-level tools and task-level tools on top. Status and plan:
[../docs/rust-plan.md](../docs/rust-plan.md); what is checked live:
[../docs/live-tests.md](../docs/live-tests.md).

## Build

```bash
cd rust
cargo test                 # no desktop needed
cargo build --release      # -> target/release/waydive
```

Runtime tools, as for Python except ydotool: `kdotool`, `spectacle`,
`wl-clipboard`, `zenity`, `kstart`, `kioclient`, and write access to
`/dev/uinput` (group `input`). `waydive bench check` lists what is missing.

## Use

| Command | What it does |
|---|---|
| `waydive mcp` | MCP server for Claude Code over stdio: 17 tools (10 low-level as in Python + `list_apps`, `find`, `click_text`, `wait_for`, `app_actions`, `app_action`, `guide`) and the prompt `do`. `WAYDIVE_DRY_RUN=1`: sees the desktop, changes nothing |
| `waydive apps [query]` | installed apps and user folders, as `list_apps` sees them (touches nothing) |
| `waydive run "task"` | one task with a local model (Ollama by default; only `http://` on this machine is accepted). `--mode tree\|vision`, `--profile qwen-vl\|ui-tars`, `--dry-run` |
| `waydive bench check\|synthetic\|tasks\|grounding` | benchmark; nothing touches the desktop without `--live` |

Register with Claude Code:

```bash
claude mcp add --scope user waydive -- <path-to-waydive>/rust/target/release/waydive mcp
```

## What differs from Python
- Task-level tools so one sentence is enough ("otevři v Dolphinu Stažené a
  najdi poslední PDF"): `list_apps`, `find`/`click_text` by visible label
  (case and diacritics ignored), `wait_for`, `guide` with per-app recipes,
  `open_path` that understands user-folder names, MCP prompt `do`.
- Open popup menus (context menus) are listed first in `observe`.
- A click is refused when someone else moves the mouse during the pointer
  move (Python then clicked wherever the pointer ended up).
- A screenshot is refused when the active window changes during it.
- No `ydotoold`: input goes through an own uinput device.

## Windows

```bash
# type check for Windows from Linux (needs the Windows std for the same rustc)
rustup target add x86_64-pc-windows-gnu
cargo check --target x86_64-pc-windows-gnu --all-targets
```

On Windows itself: `cargo build --release`, then [../docs/windows.md](../docs/windows.md).

## Crates
- `waydive-core`: platform-independent logic (geometry, safety rules, keys,
  tree filter, pointer loop, controller, audit); all unit tested.
- `waydive-desktop`: the desktop side, chosen at compile time behind one
  facade (`desktop.rs`). Linux/KDE: AT-SPI over D-Bus, KWin via kdotool,
  uinput, Spectacle, zenity, KDE menu actions over D-Bus. Windows (`win/`):
  UI Automation on a worker thread, SendInput, GDI capture, Win32 windows,
  `WTSSendMessageW` confirmation; type-checked only, see
  [../docs/windows.md](../docs/windows.md).
- `waydive`: the binary (MCP server, local model loop, benchmark).
