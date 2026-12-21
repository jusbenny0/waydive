#!/usr/bin/env bash
# Live tests of the Rust rewrite on the real KDE desktop. They move the real
# mouse and keyboard: run only with the owner's OK, on the laptop screen (eDP-1).
#
#   scripts/live-tests.sh --live [section ...]
#   sections: parity popup a11y pointer paste bench say settings confirm model (default: all but settings, confirm, model)
#   WAYDIVE_YES=1 skips the 'ano' prompt (the idle check still runs)
#
# Results: live-results/<time>/ (outputs, screenshots, summary.txt).
# Checklist and what to look for: docs/live-tests.md
set -u
# The whole script is one { ... } block, so bash reads it completely before
# running anything: editing this file during a run cannot break the run
# (seen 21. 12.: a mid-run edit gave "syntax error near unexpected token").
{
cd "$(dirname "$0")/.."
ROOT=$PWD
if [[ "${1:-}" != "--live" ]]; then
    echo "Refusing to run: these tests take over the mouse and keyboard."
    echo "Usage: $0 --live [parity popup a11y pointer paste bench say confirm model]"
    exit 2
fi
shift
SECTIONS=("$@")
[[ ${#SECTIONS[@]} -eq 0 ]] && SECTIONS=(parity popup a11y pointer paste bench say)
OUT="$ROOT/live-results/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT"
BIN="$ROOT/rust/target/release/waydive"
PY="${PYTHON:-$ROOT/.venv/bin/python}"
SANDBOX="$HOME/waydive-bench"
SUMMARY="$OUT/summary.txt"

a11y() { busctl --user get-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled | awk '{print $2}'; }
A11Y_BEFORE=$(a11y)
restore() {
    if [[ "$(a11y)" != "$A11Y_BEFORE" ]]; then
        busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b "$A11Y_BEFORE"
        echo "a11y restored to $A11Y_BEFORE"
    fi
}
trap restore EXIT
result() { echo "$1: $2${3:+ – $3}" | tee -a "$SUMMARY"; }
mcp() { "$PY" "$ROOT/scripts/mcp_call.py" "$OUT" "$BIN" mcp -- "$@"; }
# Put the active window on the laptop screen (eDP-1, logical 0,0 1536x864 at scale 1.25).
to_laptop() { local w; w=$(kdotool getactivewindow) && kdotool windowmove "$w" 120 80 >/dev/null; }
dolphin_windows() { kdotool search --class dolphin 2>/dev/null | sort; }
# Close Dolphin windows that are not in the list given as $1 (ids before the test).
close_new_dolphins() { local w; for w in $(comm -13 <(echo "$1") <(dolphin_windows)); do kdotool windowclose "$w"; done; }
open_dolphin() {
    DOLPHIN_BEFORE=$(dolphin_windows)
    dolphin --new-window "$1" >/dev/null 2>&1 &
    local new=""
    for _ in $(seq 50); do new=$(comm -13 <(echo "$DOLPHIN_BEFORE") <(dolphin_windows) | head -1); [[ -n "$new" ]] && break; sleep 0.2; done
    [[ -n "$new" ]] || { echo "Dolphin window did not appear"; return 1; }
    sleep 0.8; kdotool windowactivate "$new"; kdotool windowmove "$new" 120 80 >/dev/null; sleep 0.3
}
close_active_dolphin() { close_new_dolphins "${DOLPHIN_BEFORE:-}"; }   # only windows this script opened
reset_sandbox() { rm -rf "$SANDBOX"; mkdir -p "$SANDBOX/projekty/web" "$SANDBOX/dokumenty"; : > "$SANDBOX/dokumenty/poznamka.txt"; }

# Nobody may be working: the pointer must stand still for 15 s.
idle_check() {
    local first now
    first=$(kdotool getmouselocation 2>/dev/null | cut -d' ' -f1-2)
    for _ in 1 2 3 4 5; do
        sleep 3; now=$(kdotool getmouselocation 2>/dev/null | cut -d' ' -f1-2)
        [[ "$now" == "$first" ]] || { echo "Someone is using the mouse ($first -> $now): not starting."; return 1; }
    done
}

echo "Waydive live tests -> $OUT"
echo "Move the mouse to the laptop screen and do not touch mouse or keyboard until the end."
if [[ "${WAYDIVE_YES:-}" != "1" ]]; then
    read -r -p "Start? (ano/ne) " ok
    [[ "$ok" == "ano" ]] || exit 1
fi
idle_check || exit 3
(cd rust && cargo build -q --release -p waydive --examples -p waydive-desktop) || { echo "build failed"; exit 1; }
echo "a11y before: $A11Y_BEFORE" > "$SUMMARY"

for s in "${SECTIONS[@]}"; do
case "$s" in
parity)  # Rust and Python list the same elements for the same window
    reset_sandbox; open_dolphin "$SANDBOX"
    "$PY" -c 'import sys; sys.path.insert(0, "src")
from waydive.atspi import A11yBus; from waydive.controller import Desktop
with A11yBus(): print(Desktop(dry_run=True).observe().render(150))' > "$OUT/parity-python.txt" 2>&1
    WAYDIVE_DRY_RUN=1 mcp '{"name":"observe","arguments":{}}' | sed 1d > "$OUT/parity-rust.txt"
    if diff -u "$OUT/parity-python.txt" "$OUT/parity-rust.txt" > "$OUT/parity.diff"; then result parity OK "$(wc -l < "$OUT/parity-rust.txt") lines identical"
    else result parity DIFF "see parity.diff"; fi
    close_active_dolphin ;;
popup)  # context menu appears first in observe; screenshot to compare positions by eye
    reset_sandbox; open_dolphin "$SANDBOX"
    TOPS="$ROOT/rust/target/release/examples/toplevels"
    # observe first (Dolphin registers on the a11y bus), then right-click the first
    # folder with the real pointer and read again. The Menu key opened no menu in
    # the 4th run (21. 12.: nothing in the screenshot nor among the app's toplevels).
    # Keep the a11y bus on for the whole section: each process that turns it on
    # and off again could make Qt drop the menu's accessible (6th run: no popup
    # among the toplevels after the server had switched the bus off).
    busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true; sleep 1
    # WAYDIVE_DEBUG_MENUS: the server prints the menus its event watch saw
    # (role, states, extents) on stderr, which ends up at the end of popup.txt
    WAYDIVE_DEBUG_MENUS=1 mcp '{"name":"observe","arguments":{"max_elements":3}}' '{"name":"click","arguments":{"element":1,"button":"right"}}' '{"name":"observe","arguments":{}}' '{"name":"observe","arguments":{}}' > "$OUT/popup.txt" 2>&1
    # whole laptop screen (the window screenshot leaves popups out): is a menu open at all?
    spectacle -b -n -m -o "$OUT/popup-monitor.png" >/dev/null 2>&1
    # app children only: a new process starts its own event watch after the
    # menu opened, so it cannot list the menu (see the menuwatch lines in popup.txt)
    "$TOPS" > "$OUT/popup-toplevels.txt" 2>&1
    mcp '{"name":"screenshot","arguments":{}}' >> "$OUT/popup.txt" 2>&1   # (the screenshot may close the menu)
    mv -f "$OUT/shot-1.png" "$OUT/popup-shot.png" 2>/dev/null
    if grep -q "^popup open:" "$OUT/popup.txt"; then result popup OK "header present; check popup coordinates in popup.txt vs popup-shot.png"
    else result popup MISSING "no popup header; app windows in popup-toplevels.txt, screen in popup-monitor.png (menu open or not)"; fi
    restore
    mcp '{"name":"press_key","arguments":{"combo":"escape"}}' >/dev/null 2>&1
    # why F10 (New Folder) never opens a dialog: what does the app show after it?
    mcp '{"name":"press_key","arguments":{"combo":"f10"}}' > "$OUT/f10.txt" 2>&1; sleep 1.5
    "$TOPS" >> "$OUT/f10.txt" 2>&1
    mcp '{"name":"press_key","arguments":{"combo":"escape"}}' >/dev/null 2>&1
    close_active_dolphin ;;
a11y)  # the switch is restored on stdin close and on SIGTERM
    reset_sandbox; open_dolphin "$SANDBOX"
    WAYDIVE_DRY_RUN=1 mcp '{"name":"observe","arguments":{"max_elements":3}}' >/dev/null
    r1=$(a11y)
    (sleep 1; printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"observe","arguments":{}}}'; sleep 3) | WAYDIVE_DRY_RUN=1 "$BIN" mcp >/dev/null 2>&1 &
    sleep 2.5; kill -TERM $! 2>/dev/null; sleep 1   # only the server started here, not a registered one
    r2=$(a11y)
    [[ "$r1" == "$A11Y_BEFORE" && "$r2" == "$A11Y_BEFORE" ]] && result a11y OK "restored after stdin close and SIGTERM" || result a11y FAIL "after close=$r1 after SIGTERM=$r2 (before $A11Y_BEFORE)"
    close_active_dolphin ;;
pointer)  # closed-loop pointer accuracy on eDP-1 (prints error per target)
    (cd rust && ./target/release/examples/pointer 200,200 1400,800 768,432 30,30 1530,860) > "$OUT/pointer.txt" 2>&1 && result pointer DONE "see pointer.txt (expect ±1 px)" || result pointer FAIL "see pointer.txt" ;;
paste)  # dolphin-paste-path pastes a path into the location bar; the clipboard must come back unchanged
    printf 'waydive-clipboard-marker' | wl-copy
    "$BIN" bench tasks --decider scripted --tasks dolphin-paste-path --live > "$OUT/paste.txt" 2>&1
    clip=$(wl-paste --no-newline 2>/dev/null)
    grep -q "| ✓ |" "$OUT/paste.txt" && [[ "$clip" == "waydive-clipboard-marker" ]] && result paste OK || result paste FAIL "clipboard='$clip', see paste.txt" ;;
bench)  # all scripted tasks: the control layer without a model
    "$BIN" bench tasks --decider scripted --live > "$OUT/bench.txt" 2>&1
    result bench "$(grep -c '| ✓ |' "$OUT/bench.txt")/6 OK" "see bench.txt; compare with docs/benchmark.md" ;;
say)  # "just say it" tools: list_apps, open_path, wait_for, find, click_text
    reset_sandbox; : > "$SANDBOX/dokumenty/zprava-2026.pdf.txt"
    BEFORE=$(dolphin_windows)
    if [[ -n "$BEFORE" ]]; then   # open_path could add a tab to the user's own Dolphin: use a new window instead
        open_dolphin "$SANDBOX/dokumenty"
        mcp '{"name":"list_apps","arguments":{"query":"dolphin"}}' '{"name":"wait_for","arguments":{"text":"dokumenty","timeout_s":10}}' > "$OUT/say-1.txt" 2>&1
        echo "(open_path skipped: a Dolphin window was already open)" >> "$OUT/say-1.txt"
    else
        mcp '{"name":"list_apps","arguments":{"query":"dolphin"}}' '{"name":"open_path","arguments":{"path":"'"$SANDBOX"'/dokumenty"}}' \
            '{"name":"wait_for","arguments":{"text":"dokumenty","timeout_s":10}}' > "$OUT/say-1.txt" 2>&1
        sleep 0.5; to_laptop; sleep 0.3
    fi
    mcp '{"name":"find","arguments":{"text":"poznamka"}}' '{"name":"click_text","arguments":{"text":"poznamka.txt"}}' \
        '{"name":"guide","arguments":{"app":"dolphin"}}' > "$OUT/say-2.txt" 2>&1
    if grep -q "org.kde.dolphin" "$OUT/say-1.txt" && grep -q "^found 'dokumenty'" "$OUT/say-1.txt" \
       && grep -q "poznamka.txt" "$OUT/say-2.txt" && ! grep -q "NOT DONE" "$OUT/say-2.txt"; then
        result say OK "app listed, folder opened, file found and clicked (see say-*.txt)"
    else result say FAIL "see say-1.txt, say-2.txt"; fi
    close_new_dolphins "$BEFORE" ;;
settings)  # diagnostics: does typed text reach System Settings' search field, and can AT-SPI read it?
    SS_BEFORE=$(kdotool search --class systemsettings 2>/dev/null | sort)
    systemsettings >/dev/null 2>&1 &
    for _ in $(seq 40); do kdotool getactivewindow getwindowclassname 2>/dev/null | grep -qi systemsettings && break; sleep 0.25; done
    sleep 2; to_laptop; sleep 0.5
    (cd rust && ./target/release/examples/snapshot --fields) > "$OUT/settings-fields.txt" 2>&1
    # the search field has the focus when the window opens: type into the focused widget
    mcp '{"name":"type_text","arguments":{"text":"mouse"}}' > "$OUT/settings.txt" 2>&1; sleep 1
    echo "=== after typing" >> "$OUT/settings-fields.txt"
    (cd rust && ./target/release/examples/snapshot --fields) >> "$OUT/settings-fields.txt" 2>&1
    mcp '{"name":"screenshot","arguments":{}}' >> "$OUT/settings.txt" 2>&1
    mv -f "$OUT/shot-1.png" "$OUT/settings-shot.png" 2>/dev/null
    grep -q "^field .*mouse" "$OUT/settings-fields.txt" && result settings OK "AT-SPI reads 'mouse' from a field" || result settings FAIL "see settings-fields.txt (count vs text to end) and the screenshot"
    for w in $(comm -13 <(echo "$SS_BEFORE") <(kdotool search --class systemsettings 2>/dev/null | sort)); do kdotool windowclose "$w"; done ;;
confirm)  # zenity: Deny and timeout must both refuse (needs a human click)
    konsole >/dev/null 2>&1 & sleep 2; to_laptop
    echo "A confirmation dialog will open: click DENY." 
    mcp '{"name":"type_text","arguments":{"text":"echo waydive-confirm-test"}}' > "$OUT/confirm.txt" 2>&1
    grep -q "NOT DONE" "$OUT/confirm.txt" && result confirm OK "denied, nothing typed (check the Konsole line is empty)" || result confirm FAIL "see confirm.txt"
    echo "Close the Konsole window yourself." ;;
model)  # local model, only when Ollama is up
    if "$BIN" bench check --base-url http://127.0.0.1:11434/v1 | grep -q "^ok   endpoint"; then
        "$BIN" bench synthetic > "$OUT/model-synthetic.txt" 2>&1
        "$BIN" bench tasks --decider local --tasks switch-window,dolphin-open-folder --live > "$OUT/model-tasks.txt" 2>&1
        result model DONE "$(grep -c '| ✓ |' "$OUT/model-tasks.txt")/2 tasks with the model; see model-*.txt"
    else result model SKIP "Ollama not running"; fi ;;
*) echo "unknown section $s" ;;
esac
done
echo "a11y after: $(a11y)" >> "$SUMMARY"
echo; cat "$SUMMARY"
exit
}
