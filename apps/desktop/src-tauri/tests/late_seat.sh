#!/usr/bin/env bash
# The window on a display that comes late, and whose mouse and keyboard come later still, as
# on WSL when the window is what starts WSL: it must wait for both (src/seat.rs). Without the
# display it would not open, and without the other two no click would ever reach it.
#
# The display is late_seat.c, built here, on a socket in a throwaway folder: nothing
# appears on a screen. The program runs with throwaway data folders.
#
# Usage: late_seat.sh <hotend-desktop program>
# Exit status: 0 passed, 1 failed, 77 not run (a program or header to build the display is
# not on this machine; says so).

set -u -o pipefail

PROGRAM="$(readlink -f -- "${1:?usage: late_seat.sh <hotend-desktop program>}")"
HERE="$(dirname -- "$(readlink -f -- "${BASH_SOURCE[0]}")")"
XDG_SHELL=/usr/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml

say() { printf 'late_seat: %s\n' "$*" >&2; }

for program in cc pkg-config wayland-scanner; do
  if ! command -v "$program" >/dev/null 2>&1; then
    say "'$program' is not installed, so the test display cannot be built and used here"
    exit 77
  fi
done
if [ ! -f "$XDG_SHELL" ] || ! pkg-config --exists wayland-server; then
  say "the Wayland headers are not installed; they come with libgtk-3-dev"
  exit 77
fi
[ -x "$PROGRAM" ] || { say "$PROGRAM is not a program"; exit 1; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/hotend-late-seat.XXXXXX")" || exit 1
window=""
shown=""
finish() {
  # The window runs in a session of its own, with the helpers it started.
  [ -n "$window" ] && kill -TERM -- "-$window" 2>/dev/null && wait "$window" 2>/dev/null
  [ -n "$shown" ] && kill "$shown" 2>/dev/null && wait "$shown" 2>/dev/null
  rm -rf "$WORK"
}
trap finish EXIT

mkdir -m 700 "$WORK/run" "$WORK/home"
wayland-scanner server-header "$XDG_SHELL" "$WORK/xdg-shell-server.h" \
  && wayland-scanner private-code "$XDG_SHELL" "$WORK/xdg-shell.c" || exit 1
# shellcheck disable=SC2046 # the flags are words
cc -std=gnu11 -O1 -I "$WORK" -o "$WORK/late_seat" "$HERE/late_seat.c" "$WORK/xdg-shell.c" \
  $(pkg-config --cflags --libs wayland-server) || exit 1

# No session bus: a bus would start the desktop's helpers, which mount a folder of their own.
setsid env -i PATH=/usr/bin:/bin HOME="$WORK/home" XDG_RUNTIME_DIR="$WORK/run" \
  GDK_BACKEND=wayland WAYLAND_DISPLAY=late HOTEND_SECRETS=file NO_AT_BRIDGE=1 \
  LIBGL_ALWAYS_SOFTWARE=1 DBUS_SESSION_BUS_ADDRESS=disabled: "$PROGRAM" \
  </dev/null >"$WORK/window.log" 2>&1 &
window=$!

# The display comes one second after the program.
sleep 1
XDG_RUNTIME_DIR="$WORK/run" "$WORK/late_seat" late >"$WORK/display.log" 2>&1 &
shown=$!
wait "$shown"
status=$?
shown=""
waited="$(grep -cE 'there was no display yet; it came after|the display had no mouse or keyboard yet; they came after' "$WORK/window.log")"
cat "$WORK/display.log" >&2
if [ "$status" -ne 0 ] || [ "$waited" -ne 2 ]; then
  say "FAILED: display status $status, $waited of 2 lines about a wait. The program's messages:"
  tail -n 20 "$WORK/window.log" >&2
  exit 1
fi
grep 'came after' "$WORK/window.log" >&2
say "passed"
