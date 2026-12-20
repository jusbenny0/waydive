# libei instead of uinput (part 7): deferred

Status 20. 12. 2026: not implemented. uinput works (±1 px, 19–28 ms) and
stays the input backend. This note keeps what was checked so the work can
start from here.

## What libei would give
- No write access to `/dev/uinput` (no group `input`): input goes through
  the compositor, which asks the user once via the XDG RemoteDesktop portal.
  KDE shows a permission dialog – a good safety property.
- Absolute pointer motion in the compositor's coordinates (device regions),
  so the closed loop with read-back would not be needed.

## What it does not give
- Unicode typing. The keymap travels from the compositor to the client
  (`ei_keyboard.keymap` event, see `reis` example `type-text.rs`); the client
  cannot upload its own. Characters missing from the user's layout still need
  the clipboard, as now.

## Checked
- Crates: `reis` 0.7.1 (protocol), `ashpd` (portal: `RemoteDesktop`,
  `select_devices`, `start`, `connect_to_eis`).
- Every current `ashpd` (0.11, 0.12, 0.14) depends on `zbus` 6, while
  `atspi` 0.30 uses `zbus` 5: two D-Bus stacks in one binary. Options: wait
  for `atspi` on zbus 6, or call the portal with plain `zbus` 5 (four calls
  plus the Request/Response signal pattern).

## Plan when resumed
1. Cargo feature `libei` (off by default) and `WAYDIVE_INPUT=libei` at run
   time; uinput stays the default.
2. Portal session without a persisted restore token by default (a prompt each
   start). Persisting the token is a question for Adam (queue).
3. Pure, unit-tested parts: mapping of global logical points into device
   regions; action → ei request sequence (button, key, scroll, frame).
4. Live test: one portal prompt, then the same pointer and key checks as
   `scripts/live-tests.sh pointer`.
