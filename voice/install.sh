#!/bin/sh
# One-step install of the Waydive voice bar for this user.
#   voice/install.sh                  install, shortcut Meta+Alt+V
#   voice/install.sh --shortcut KEY   another shortcut (e.g. Meta+Shift+Space)
#   voice/install.sh --no-shortcut    no shortcut
# It checks what the system must provide, builds the waydive binary if it is
# missing, makes a venv with faster-whisper and piper, downloads the speech
# model (base.en, 145 MB) and the English voice (114 MB), links
# ~/.local/bin/waydive-voice and adds the menu entry with the shortcut.
# Nothing is installed with sudo: missing system packages are only listed.
set -eu
d=$(dirname "$(readlink -f "$0")")
root=$(dirname "$d")
key="Meta+Alt+V"
case "${1:-}" in
    --shortcut) key="${2:?--shortcut needs a key, e.g. Meta+Alt+V}" ;;
    --no-shortcut) key="" ;;
esac

# ---- what the system must provide (Arch package names) ----
missing=""
need() { command -v "$1" >/dev/null 2>&1 || missing="$missing $1($2)"; }
need pw-record pipewire
need pw-play pipewire
need kdotool kdotool
need zenity zenity
need busctl systemd
need bwrap bubblewrap
need curl curl
need claude "Claude Code CLI"
python3 -c "import PyQt6.QtSvg" 2>/dev/null || missing="$missing PyQt6(python-pyqt6)"
ls /usr/lib/libLayerShellQtInterface.so.6 /usr/lib64/libLayerShellQtInterface.so.6 >/dev/null 2>&1 \
    || [ -n "$(ldconfig -p 2>/dev/null | grep -F libLayerShellQtInterface.so.6)" ] || missing="$missing layer-shell-qt(layer-shell-qt)"
if [ -n "$missing" ]; then
    echo "Missing:$missing"
    echo "Install them (e.g. sudo pacman -S ...) and run this again."
    exit 1
fi
id -nG | tr ' ' '\n' | grep -qx input || echo "Note: you are not in the 'input' group, so Waydive cannot pause when you move the mouse (sudo usermod -aG input \$USER, then log in again)."
fc-list | grep -q "Inter" || echo "Note: the Inter font is missing (pacman: inter-font); the bar falls back to the default font."
claude auth status 2>/dev/null | grep -q '"loggedIn": true' || echo "Note: Claude Code is not logged in yet: run 'claude auth login' once."

# ---- waydive binary ----
bin="${WAYDIVE_BIN:-$root/rust/target/release/waydive}"
if [ ! -x "$bin" ]; then
    command -v cargo >/dev/null 2>&1 || { echo "Missing: cargo (rust) to build $bin"; exit 1; }
    echo "Building waydive (a few minutes)..."
    (cd "$root/rust" && cargo build --release -q)
fi

# ---- python side ----
[ -d "$d/.venv" ] || python3 -m venv --system-site-packages "$d/.venv"
"$d/.venv/bin/pip" install -q --disable-pip-version-check faster-whisper piper-tts
echo "Speech model (base.en)..."
HF_HUB_DISABLE_TELEMETRY=1 "$d/.venv/bin/python" -c \
    "from faster_whisper import WhisperModel; WhisperModel('${WAYDIVE_STT_MODEL:-base.en}', device='cpu', compute_type='int8')" \
    >/dev/null 2>&1 || echo "Note: the speech model could not be downloaded now; it is fetched on first use."
v="${XDG_DATA_HOME:-$HOME/.local/share}/waydive-voice/piper"
mkdir -p "$v"
for f in en_US-lessac-high.onnx en_US-lessac-high.onnx.json; do
    # into .part first: a cut download is never kept as the voice
    [ -s "$v/$f" ] || { curl -fsSL --retry 5 -o "$v/$f.part" \
        "https://huggingface.co/rhasspy/piper-voices/resolve/main/en/en_US/lessac/high/$f" && mv "$v/$f.part" "$v/$f"; }
done

# ---- command, menu entry, shortcut ----
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$HOME/.local/bin" "$apps"
ln -sf "$d/waydive-voice" "$HOME/.local/bin/waydive-voice"
{
    echo "[Desktop Entry]"
    echo "Type=Application"
    echo "Name=Waydive Voice"
    echo "Comment=Control the desktop by voice (Claude Haiku + waydive)"
    echo "Exec=$d/waydive-voice --toggle"
    echo "Icon=audio-input-microphone"
    echo "Terminal=false"
    echo "Categories=Utility;Accessibility;"
    echo "StartupWMClass=waydive-voice"
    if [ -n "$key" ]; then echo "X-KDE-Shortcuts=$key"; fi
} > "$apps/waydive-voice.desktop"
if command -v kbuildsycoca6 >/dev/null 2>&1; then kbuildsycoca6 >/dev/null 2>&1 || true; fi
if [ -n "$key" ]; then
    # the menu entry only gives the default; set the active key now (works on a re-run with another key too)
    code=$(python3 -c "import sys; from PyQt6.QtGui import QKeySequence as K; k=K(sys.argv[1]); print(k[0].toCombined() if k.count() else '')" "$key" 2>/dev/null || true)
    if [ -n "$code" ]; then
        sleep 1
        busctl --user call org.kde.kglobalaccel /kglobalaccel org.kde.KGlobalAccel setForeignShortcutKeys \
            "asa(ai)" 4 waydive-voice.desktop _launch "Waydive Voice" "Waydive Voice" 1 1 "$code" >/dev/null 2>&1 \
            || echo "Note: could not set the shortcut now; set it in System Settings > Shortcuts > Waydive Voice."
    else
        echo "Note: '$key' is not a valid key (e.g. Meta+Alt+V); set it in System Settings > Shortcuts."
    fi
    echo "Shortcut: $key (press it to talk; press again to stop). Change it in System Settings > Shortcuts > Waydive Voice."
fi
echo "Installed. Start: waydive-voice, the menu entry 'Waydive Voice' or the shortcut."
