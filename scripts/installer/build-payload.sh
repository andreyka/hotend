#!/usr/bin/env bash
# Builds the payload of Hotend's Windows installer: one archive with everything that goes
# to /opt/hotend inside the Hotend WSL distribution, and its SHA-256.
#
# Usage:   bash scripts/installer/build-payload.sh [--out <folder>]
#
# What it does, in order, from a clean checkout and without the network:
#   1. builds the window's files (pnpm build) and the three programs for release:
#      hotend-desktop (the window, with its files built in), hotend (the command line) and
#      hotend-sandbox (the launcher every job starts through; it must sit beside them);
#   2. puts them in the layout below, in a staging folder;
#   3. collects the licence and notice files of everything shipped into licences/
#      (collect_licences.py), and stops if one is missing;
#   4. writes hotend-payload.json, which says which version this is, last;
#   5. packs the staging folder into hotend-payload-<version>-<commit>.tar.gz, owned by
#      root, with fixed dates and order, and writes its SHA-256 beside it.
#
# The layout, as it lands in /opt/hotend:
#   bin/hotend-desktop, bin/hotend, bin/hotend-sandbox
#   lib/Hotend/                 the window's resource folder (Tauri looks in ../lib/Hotend)
#   licences/                   LICENSE, NOTICE and every shipped component's files
#   hotend-payload.json         {"version", "commit", "serial"}; serial orders two payloads
#
# Nothing outside the checkout, the cargo target directory and --out is written. The output
# folder defaults to <target directory>/payload.
#
# Environment: CARGO_TARGET_DIR as for any cargo build; CARGO_BUILD_JOBS to limit the load.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
. "$HERE/../lib.sh"

OUT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --out)
      [ $# -ge 2 ] || { say "build-payload: --out needs a folder"; exit 2; }
      OUT="$2"
      shift 2
      ;;
    -h | --help)
      sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      say "build-payload: unknown option '$1'"
      exit 2
      ;;
  esac
done

cd "$REPO"
if [ -n "$(git status --porcelain --untracked-files=normal)" ]; then
  say "build-payload: the checkout has changes that are not committed; a payload is built"
  say "only from a commit, so that its version names exactly what is in it."
  exit 1
fi
COMMIT="$(git rev-parse HEAD)"
SHORT="$(git rev-parse --short=12 HEAD)"
# The commit's own time orders payloads: a later commit of the release line is newer.
SERIAL="$(git show -s --format=%ct HEAD)"
VERSION="$(cargo metadata --format-version 1 --no-deps --locked --offline \
  | python3 -c 'import json, sys; print({p["name"]: p["version"] for p in json.load(sys.stdin)["packages"]}["hotend-desktop"])')"

TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/target}"
OUT="${OUT:-$TARGET_DIR/payload}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd -P)"
STAGE="$OUT/stage"
NAME="hotend-payload-$VERSION-$SHORT"

say "build-payload: Hotend $VERSION, commit $SHORT"

say "== the window's files"
(cd apps/desktop && pnpm install --frozen-lockfile --offline >/dev/null && pnpm build)

say "== the programs (release)"
# The window is built with its files inside it (tauri's custom-protocol); without that
# feature a release window would load its interface from the development server.
cargo build --release --locked --offline -p hotend-desktop --bin hotend-desktop \
  --features tauri/custom-protocol
cargo build --release --locked --offline -p hotend-cli --bin hotend \
  -p hotend-sandbox --bin hotend-sandbox

say "== staging"
rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/lib/Hotend"
for program in hotend-desktop hotend hotend-sandbox; do
  install -m 0755 "$TARGET_DIR/release/$program" "$STAGE/bin/$program"
done

say "== licences"
python3 "$HERE/collect_licences.py" --repo "$REPO" --out "$STAGE/licences"

# Written last: a staging folder without it is not a payload.
python3 - "$STAGE/hotend-payload.json" "$VERSION" "$COMMIT" "$SERIAL" <<'PY'
import json, sys
path, version, commit, serial = sys.argv[1:]
with open(path, "w", encoding="utf-8") as f:
    json.dump({"version": version, "commit": commit, "serial": int(serial)}, f, indent=2)
    f.write("\n")
PY
chmod 0644 "$STAGE/hotend-payload.json"

say "== archive"
find "$STAGE" -type d -exec chmod 0755 {} +
rm -f "$OUT/$NAME.tar.gz" "$OUT/$NAME.tar.gz.sha256"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SERIAL" \
  --format=gnu -C "$STAGE" -cf - . | gzip -n -6 >"$OUT/$NAME.tar.gz"
(cd "$OUT" && sha256sum "$NAME.tar.gz" >"$NAME.tar.gz.sha256")
say "build-payload: $OUT/$NAME.tar.gz ($(du -h "$OUT/$NAME.tar.gz" | cut -f1))"
cat "$OUT/$NAME.tar.gz.sha256"
