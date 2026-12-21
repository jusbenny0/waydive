#!/bin/sh
# Install the voice window for this user: venv with faster-whisper, a
# `waydive-voice` command in ~/.local/bin and a menu entry. The KDE shortcut
# is set only with --shortcut KEY (e.g. --shortcut Meta+Alt+V).
# Needs: PipeWire (pw-record), kdotool, PyQt6 (python-pyqt6), Claude Code CLI
# logged in, and the waydive binary (cargo build --release in rust/).
set -eu
d=$(dirname "$(readlink -f "$0")")
[ -d "$d/.venv" ] || python3 -m venv --system-site-packages "$d/.venv"
"$d/.venv/bin/pip" install -q faster-whisper
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
ln -sf "$d/waydive-voice" "$HOME/.local/bin/waydive-voice"
cat > "$HOME/.local/share/applications/waydive-voice.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Waydive hlas
Comment=Ovládání plochy hlasem (Claude Haiku + waydive)
Exec=$d/waydive-voice --toggle
Icon=audio-input-microphone
Terminal=false
Categories=Utility;Accessibility;
StartupWMClass=waydive-voice
DESK
if [ "${1:-}" = "--shortcut" ] && [ -n "${2:-}" ]; then
    kwriteconfig6 --file kglobalshortcutsrc --group services --group waydive-voice.desktop --key _launch "$2"
    echo "Shortcut $2 written; it applies after re-login (or: System Settings > Shortcuts)."
fi
echo "Installed. Start: waydive-voice (or the menu entry 'Waydive hlas')."
