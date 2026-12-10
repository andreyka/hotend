#!/usr/bin/env bash
# The window on a display that comes late, and whose mouse and keyboard come later still, as
# on WSL when the window is what starts WSL: it must wait for both (src/seat.rs). Without the
# display it would not open, and without the other two no click would ever reach it.
# Then the window on a display that takes mouse and keyboard away: its title and the log must
# say so, and the program must still end when the window is closed.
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

wayland-scanner server-header "$XDG_SHELL" "$WORK/xdg-shell-server.h" \
  && wayland-scanner private-code "$XDG_SHELL" "$WORK/xdg-shell.c" || exit 1
# shellcheck disable=SC2046 # the flags are words
cc -std=gnu11 -O1 -I "$WORK" -o "$WORK/late_seat" "$HERE/late_seat.c" "$WORK/xdg-shell.c" \
  $(pkg-config --cflags --libs wayland-server) || exit 1

# start_window <case>: the program, for the display of that name.
start_window() {
  mkdir -m 700 "$WORK/$1" "$WORK/$1/run" "$WORK/$1/home"
  # No session bus: a bus would start the desktop's helpers, which mount a folder of their
  # own.
  setsid env -i PATH=/usr/bin:/bin HOME="$WORK/$1/home" XDG_RUNTIME_DIR="$WORK/$1/run" \
    GDK_BACKEND=wayland WAYLAND_DISPLAY="$1" HOTEND_SECRETS=file NO_AT_BRIDGE=1 \
    LIBGL_ALWAYS_SOFTWARE=1 DBUS_SESSION_BUS_ADDRESS=disabled: "$PROGRAM" \
    </dev/null >"$WORK/$1/window.log" 2>&1 &
  window=$!
}

start_display() {
  XDG_RUNTIME_DIR="$WORK/$1/run" "$WORK/late_seat" "$1" "$1" >"$WORK/$1/display.log" 2>&1 &
  shown=$!
}

# verdict <case> <lines> <pattern>: the display is content, and the log has those lines.
verdict() {
  local status lines
  wait "$shown"
  status=$?
  shown=""
  lines="$(grep -cE "$3" "$WORK/$1/window.log")"
  cat "$WORK/$1/display.log" >&2
  if [ "$status" -ne 0 ] || [ "$lines" -ne "$2" ]; then
    say "$1: FAILED: display status $status, $lines of $2 lines in the log. The program's messages:"
    tail -n 20 "$WORK/$1/window.log" >&2
    exit 1
  fi
  grep -E "$3" "$WORK/$1/window.log" >&2
  kill -TERM -- "-$window" 2>/dev/null
  wait "$window" 2>/dev/null
  window=""
  say "$1: passed"
}

# The display comes one second after the program.
start_window late
sleep 1
start_display late
verdict late 2 'there was no display yet; it came after|the display had no mouse or keyboard yet; they came after'

start_window taken
start_display taken
verdict taken 1 'the display took its mouse and keyboard away'
