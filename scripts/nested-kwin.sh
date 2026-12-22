#!/bin/sh
# The only way to run a nested KWin for tests: its own D-Bus session, runtime dir and config,
# under a memory cap, and a check afterwards that the real KWin's global shortcuts are still active.
#
# Why (22. 12. 2026): nested `kwin_wayland --virtual` runs on the user's real session bus took
# over the "kwin" component of kglobalaccel; when they exited it stayed inactive and Alt+Tab
# stopped working. Setting XDG_RUNTIME_DIR inside dbus-run-session is not enough either: the
# bus daemon and the services it activates (portals) must get the private dirs too.
#
#   scripts/nested-kwin.sh [--size WxH] [--outputs N] -- COMMAND [ARGS...]
# COMMAND runs with WAYLAND_DISPLAY set to the nested KWin and the private bus. Exit code is
# COMMAND's, or 3 when the real KWin shortcuts are not active afterwards.
set -u
SIZE=1280x800; OUTPUTS=1
while [ $# -gt 0 ]; do
  case "$1" in
    --size) SIZE=$2; shift 2 ;;
    --outputs) OUTPUTS=$2; shift 2 ;;
    --) shift; break ;;
    *) echo "usage: $0 [--size WxH] [--outputs N] -- COMMAND" >&2; exit 2 ;;
  esac
done
[ $# -gt 0 ] || { echo "usage: $0 [--size WxH] [--outputs N] -- COMMAND" >&2; exit 2; }

kwin_active() {   # on the REAL session bus: is the kwin shortcut component active?
  busctl --user call org.kde.kglobalaccel /component/kwin org.kde.kglobalaccel.Component isActive 2>/dev/null | awk '{print $2}'
}
before=$(kwin_active)
if [ "$before" != "true" ]; then
  echo "nested-kwin: the real KWin shortcuts are already inactive (isActive=$before); not starting" >&2
  exit 3
fi

PRIV=$(mktemp -d "${TMPDIR:-/tmp}/nested-kwin.XXXXXX")
mkdir -p "$PRIV/run" "$PRIV/config" "$PRIV/data" "$PRIV/cache"
chmod 700 "$PRIV/run"
W=${SIZE%x*}; H=${SIZE#*x}

# everything below, the bus daemon included, sees only the private dirs
# (systemd-run itself still needs the real runtime dir to reach the user manager)
systemd-run --user --scope --collect -q -p MemoryMax=1500M -p MemorySwapMax=0 \
  env -u DBUS_SESSION_BUS_ADDRESS -u WAYLAND_DISPLAY -u DISPLAY -u NO_AT_BRIDGE \
  XDG_RUNTIME_DIR="$PRIV/run" XDG_CONFIG_HOME="$PRIV/config" XDG_DATA_HOME="$PRIV/data" XDG_CACHE_HOME="$PRIV/cache" \
  GTK_USE_PORTAL=0 QT_NO_XDG_DESKTOP_PORTAL=1 \
  timeout -k 5 300 dbus-run-session -- sh -c '
    kwin_wayland --virtual --width "$1" --height "$2" --output-count "$3" --socket wd-nested >"$4/kwin.log" 2>&1 &
    K=$!
    i=0; while [ ! -S "$XDG_RUNTIME_DIR/wd-nested" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
    shift 4
    WAYLAND_DISPLAY=wd-nested QT_QPA_PLATFORM=wayland "$@"
    rc=$?
    kill $K 2>/dev/null; wait $K 2>/dev/null
    exit $rc' nested "$W" "$H" "$OUTPUTS" "$PRIV" "$@"
rc=$?

after=$(kwin_active)
if [ "$after" != "true" ]; then
  echo "nested-kwin: REAL KWin shortcuts are inactive after the test (isActive=$after); Alt+Tab is broken" >&2
  rc=3
fi
echo "nested-kwin: real kwin shortcuts active before=$before after=$after; log $PRIV/kwin.log" >&2
exit $rc
