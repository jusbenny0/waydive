# Live tests of the Rust rewrite

Everything here moves the real mouse and keyboard, so it runs only with
Adam's OK, in one go, on the laptop screen (eDP-1, 0,0 2048×1280). Unit tests
(`cd rust && cargo test`) need no desktop and run any time.

```bash
scripts/live-tests.sh --live                  # parity popup a11y pointer paste bench
scripts/live-tests.sh --live confirm model    # needs a human click / Ollama
```

Without `--live` the script refuses to start. It asks "ano" once more, builds
the release binary, restores the accessibility switch on exit and writes
everything to `live-results/<time>/` (`summary.txt` first).

Before: move the mouse to the laptop screen, close nothing of yours in the
sandbox `~/waydive-bench` (it is recreated), do not touch mouse or keyboard
while it runs (about 2 minutes without `model`).

## Checklist

| # | Section | What is checked | Pass when |
|---|---|---|---|
| 1 | parity | Rust `observe` (via `waydive mcp`, dry run) vs Python `Desktop.observe()` on the same Dolphin window | `parity.diff` empty |
| 2 | popup | Menu key in Dolphin opens the context menu; `observe` lists it first; screenshot saved | header `popup open: [1]..[n]` present. Then by eye: are the `@(x,y)` of the menu items on the menu in `shot-3.png`? If yes, popup elements may get pointer clicks (remove the AT-SPI-only rule in `controller.rs`, `in_popup`). If the header is missing, note the menu's real AT-SPI role and add it to `POPUP_ROLES` |
| 3 | a11y | Accessibility switch after the server ends by stdin close and by SIGTERM | both equal the value before the test |
| 4 | pointer | Closed-loop uinput pointer to 5 targets on eDP-1, including corners | each target within ±1 px, ≤ 30 ms; (2000,1250) near the edge does not hang |
| 5 | paste | `dolphin-new-folder` types the name by paste; clipboard marker restored | task ✓ and clipboard back to `waydive-clipboard-marker` |
| 6 | bench | All 5 scripted sandbox tasks (`waydive bench tasks --decider scripted --live`) | 5/5 ✓; compare times with `docs/benchmark.md` (Python) |
| 7 | confirm | `type_text` into Konsole opens the zenity dialog; human clicks Deny | `NOT DONE: denied by user`, nothing typed. Optionally rerun and wait 60 s: timeout must also deny |
| 8 | model | `bench synthetic` and two tasks with the local model (only if Ollama runs) | numbers comparable with Python in `docs/local-models.md` |
| 9 | MCP in Claude Code | manual: `claude mcp add waydive-rs -- ~/Desktop/claude/waydive/rust/target/release/waydive mcp`, new session, ask it to observe and click something harmless in Dolphin | tools listed, observe text same as Python server, click works, a11y off again after the session |
| 10 | hand on the mouse | manual: ask the MCP client to click a Dolphin button and move the mouse during the move | the click is refused (`pointer was moved by someone else`), nothing clicked elsewhere |
| 11 | libei | deferred, see [libei.md](libei.md) | – |

## After the run
- Send `summary.txt` (and `popup.txt` + `shot-3.png`) to the main session.
- Fix what failed on the work branch; write results into `docs/rust-plan.md`.
- Merge to `main` only after Adam's yes in the main session.
