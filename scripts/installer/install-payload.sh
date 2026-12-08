#!/bin/bash
# Puts Hotend's payload into /opt/hotend inside the Hotend WSL distribution. Run by Setup as
# root, with the distribution's other programs stopped; never by hand.
#
# Usage:   install-payload.sh --new|--update <archive> <sha256>
#
#   --new      the distribution was made by this run of Setup: there is no Hotend in it yet
#   --update   the distribution was made by an earlier Setup: its marker must be there, and
#              the payload must not be older than the installed one
#
# The archive must have the SHA-256 Setup carries for it. Its entries must all lie inside
# it. It is unpacked beside /opt/hotend and swapped in whole; the marker
# (/etc/hotend/install.json) says `"complete": false` from before the swap until the first
# start has finished, so a half-finished installation is never taken for a finished one.
# The payload's version information goes to /etc/hotend/pending-payload.json for the first
# start, which writes the version file and the marker last.
#
# What an interrupted earlier run left under /opt (its work folder, the old payload moved
# aside, the version file beside them) is removed first, by those exact names only.
#
# HOTEND_INSTALL_ROOT, when set, is a folder that stands for / (the tests use it).

set -euo pipefail

ROOT="${HOTEND_INSTALL_ROOT:-}"
HOTEND="$ROOT/opt/hotend"
STATE="$ROOT/etc/hotend"
MARKER="$STATE/install.json"
PENDING="$STATE/pending-payload.json"

fail() {
  printf 'Hotend payload: %s\n' "$*" >&2
  exit 1
}

[ $# -eq 3 ] || fail "usage: install-payload.sh --new|--update <archive> <sha256>"
MODE="$1"
ARCHIVE="$2"
EXPECTED="$3"
if [ -z "$ROOT" ] && [ "$(id -u)" != 0 ]; then
  fail "runs as root, started by Setup"
fi
[[ "$EXPECTED" =~ ^[0-9a-f]{64}$ ]] || fail "the expected SHA-256 is not 64 hexadecimal digits"
[ -f "$ARCHIVE" ] || fail "no archive at $ARCHIVE"
ACTUAL="$(sha256sum -- "$ARCHIVE" | cut -d ' ' -f 1)"
[ "$ACTUAL" = "$EXPECTED" ] || fail "the archive is not the one Setup carries (SHA-256 differs)"

serial_of() {
  # The "serial" number of a version file; empty if there is none.
  sed -n 's/^ *"serial": *\([0-9][0-9]*\),\{0,1\} *$/\1/p' "$1" | head -n 1
}

case "$MODE" in
  --new)
    [ ! -e "$HOTEND" ] && [ ! -e "$MARKER" ] \
      || fail "this distribution already holds Hotend; Setup updates it instead"
    ;;
  --update)
    [ -f "$MARKER" ] || fail "this distribution was not made by Hotend's Setup (no marker)"
    ;;
  *) fail "the first argument is --new or --update" ;;
esac

# Leftovers of an interrupted run of ours: /opt/.hotend-new.XXXXXX[.old|.info] only.
shopt -s nullglob
for leftover in "$ROOT"/opt/.hotend-new.??????{,.old,.info}; do
  name="${leftover##*/}"
  if [[ "$name" =~ ^\.hotend-new\.[A-Za-z0-9]{6}(\.old|\.info)?$ ]] && [ ! -L "$leftover" ]; then
    rm -rf -- "$leftover"
  fi
done
shopt -u nullglob

# Every entry must be a plain path inside the archive.
while IFS= read -r entry; do
  case "$entry" in
    ./ | ./*) ;;
    *) fail "the archive holds an entry outside its top folder: $entry" ;;
  esac
  case "/$entry/" in
    */../*) fail "the archive holds an entry with ..: $entry" ;;
  esac
done < <(tar -tzf "$ARCHIVE")

WORK="$(mktemp -d "$ROOT/opt/.hotend-new.XXXXXX")"
trap 'rm -rf -- "$WORK"' EXIT
tar -xzOf "$ARCHIVE" ./hotend-payload.json >"$WORK.info" || fail "the archive has no version file"
NEW="$(serial_of "$WORK.info")"
[ -n "$NEW" ] || fail "the archive's version file has no serial number"

if [ "$MODE" = --update ]; then
  OLD="$(serial_of "$MARKER")"
  if [ -n "$OLD" ] && [ "$NEW" -lt "$OLD" ]; then
    rm -f -- "$WORK.info"
    fail "the installed Hotend is newer than this Setup's; nothing was changed"
  fi
fi

mkdir -p "$STATE"
chmod 0755 "$STATE"
if [ -f "$MARKER" ]; then
  sed 's/"complete": *true/"complete": false/' "$MARKER" >"$MARKER.new"
else
  printf '{\n  "complete": false\n}\n' >"$MARKER.new"
fi
chmod 0644 "$MARKER.new"
mv -f -- "$MARKER.new" "$MARKER"

tar -xzf "$ARCHIVE" -C "$WORK" --exclude ./hotend-payload.json --no-same-permissions \
  --delay-directory-restore
chmod 0755 "$WORK"
if [ -e "$HOTEND" ]; then
  mv -- "$HOTEND" "$WORK.old"
fi
mv -- "$WORK" "$HOTEND"
trap - EXIT
rm -rf -- "$WORK.old"
install -m 0644 "$WORK.info" "$PENDING"
rm -f -- "$WORK.info"
printf 'Hotend payload: installed in /opt/hotend\n'
