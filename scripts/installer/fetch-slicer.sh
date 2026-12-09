#!/bin/bash
# Downloads Bambu Studio's AppImage and unpacks it, without running anything from it.
#
# Usage:   fetch-slicer.sh <address> <size> <sha256> <folder>
#
# Run by first_start.py as the user maker, never as root, with the version first_start.py
# pins. <folder> is a new, empty folder of maker's. It:
#   1. downloads the AppImage over HTTPS only (a file:// address is taken for tests), and
#      stops if it is not exactly <size> bytes with SHA-256 <sha256>; a connection that
#      does not open within 30 seconds, or that stays under 20 kB/s for a minute, ends the
#      download, so Setup never waits on a dead connection; every two seconds it prints
#      "progress <bytes so far> <size>", which Setup shows as a bar;
#   2. reads where the AppImage's file system starts from its ELF header (the AppImage is
#      never started, so no FUSE is needed) and unpacks it with unsquashfs into
#      <folder>/tree, which must not exist yet.
# A failed step removes what it wrote. first_start.py, as root, then makes the tree root's,
# drops set-user-id bits and write rights of others, checks every link stays inside, and
# only then moves it into place.

set -euo pipefail

fail() {
  printf 'Bambu Studio: %s\n' "$*" >&2
  exit 1
}

[ "$#" = 4 ] || fail "usage: fetch-slicer.sh <address> <size> <sha256> <folder>"
URL="$1" SIZE="$2" SHA256="$3" FOLDER="$4"
[ "$(id -u)" != 0 ] || fail "runs as the user maker, not as root"
[[ "$SIZE" =~ ^[1-9][0-9]*$ ]] || fail "the size is not a number: $SIZE"
[[ "$SHA256" =~ ^[0-9a-f]{64}$ ]] || fail "not a SHA-256: $SHA256"
[[ "$FOLDER" == /* ]] && [ -d "$FOLDER" ] && [ ! -L "$FOLDER" ] && [ -O "$FOLDER" ] \
  || fail "not a folder of this user's: $FOLDER"
[ -z "$(ls -A -- "$FOLDER")" ] || fail "the folder is not empty: $FOLDER"

IMAGE="$FOLDER/download.AppImage"
TREE="$FOLDER/tree"
trap 'status=$?; [ "$status" = 0 ] || rm -rf -- "$IMAGE" "$TREE"' EXIT

case "$URL" in
  https://*)
    curl --fail --location --silent --show-error --proto '=https' --proto-redir '=https' \
      --tlsv1.2 --max-filesize "$SIZE" --connect-timeout 30 \
      --speed-limit 20000 --speed-time 60 --output "$IMAGE" -- "$URL" &
    download=$!
    while kill -0 "$download" 2>/dev/null; do
      printf 'progress %s %s\n' "$(stat -c %s -- "$IMAGE" 2>/dev/null || echo 0)" "$SIZE"
      sleep 2
    done
    wait "$download" \
      || fail "the download did not finish, so nothing was kept; run Setup again to try once more"
    ;;
  file:///*) cp -- "${URL#file://}" "$IMAGE" || fail "copying $URL failed" ;;
  *) fail "not an https address: $URL" ;;
esac
printf 'progress %s %s\n' "$SIZE" "$SIZE"
[ "$(stat -c %s -- "$IMAGE")" = "$SIZE" ] || fail "the download is not $SIZE bytes; nothing was kept"
ACTUAL="$(sha256sum -- "$IMAGE" | cut -d ' ' -f 1)"
[ "$ACTUAL" = "$SHA256" ] \
  || fail "the download's SHA-256 is not the one Hotend expects; nothing was kept"
printf 'Bambu Studio: %s bytes with SHA-256 %s, as Hotend expects\n' "$SIZE" "$ACTUAL"

# The file system starts where the ELF runtime in front of it ends: after its section
# headers (e_shoff + e_shentsize * e_shnum of a 64-bit little-endian ELF header).
MAGIC="$(od -An -tx1 -N6 -- "$IMAGE" | tr -d ' \n')"
[ "$MAGIC" = "7f454c460201" ] || fail "the download is not a 64-bit AppImage; nothing was kept"
SHOFF="$(od -An -tu8 --endian=little -j40 -N8 -- "$IMAGE" | tr -d ' ')"
read -r SHENTSIZE SHNUM < <(od -An -tu2 --endian=little -j58 -N4 -- "$IMAGE")
OFFSET=$((SHOFF + SHENTSIZE * SHNUM))
[ "$OFFSET" -gt 64 ] && [ "$OFFSET" -lt "$SIZE" ] \
  || fail "the download is not an AppImage; nothing was kept"

unsquashfs -quiet -no-progress -no-xattrs -offset "$OFFSET" -dest "$TREE" "$IMAGE" \
  >/dev/null || fail "unpacking failed; nothing was kept"
rm -f -- "$IMAGE"
[ -x "$TREE/AppRun" ] && [ -x "$TREE/bin/bambu-studio" ] \
  || fail "the unpacked program is not laid out as Bambu Studio's AppImage; nothing was kept"
printf 'Bambu Studio: unpacked\n'
