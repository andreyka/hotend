#!/usr/bin/env bash
# Builds the payload of Hotend's Windows installer: one archive with everything that goes
# to /opt/hotend inside the Hotend WSL distribution, and its SHA-256.
#
# Usage:   bash scripts/installer/build-payload.sh [--out <folder>]
#
# What it does, in order, from a clean checkout and without the network:
#   1. builds the window's files (pnpm build) and the programs for release:
#      hotend-desktop (the window, with its files built in), hotend (the command line) and
#      every helper program these look for beside themselves. The helpers are not named
#      here: they come from Hotend's own list (helper_programs.py);
#   2. puts them in the layout below, in a staging folder, with the Python environment:
#      a copy of the Python that uv manages (python-build-standalone, which runs from
#      any folder) with the locked packages of python/uv.lock installed into it from
#      uv's cache, without the development tools, and Hotend's own package as a wheel.
#      What Hotend never uses is left out: pip (nothing is installed later) and Tk/IDLE.
#      Nothing in it may name the staging folder or the home folder of the build;
#   3. collects the licence and notice files of everything shipped into licences/
#      (collect_licences.py), and stops if one is missing;
#   4. builds a model in the sandbox with the staged programs and Python, as an installed
#      Hotend would, and checks that no file of the staging folder, programs included,
#      names this computer: its home folder, the checkout, the staging folder or the user
#      name (check_build_paths.py). The programs are built with those folders remapped to
#      neutral names (/build, /hotend), in a target folder of their own
#      (<target directory>/payload-build) so that everyday builds keep theirs;
#   5. writes hotend-payload.json, which says which version this is, last;
#   6. packs the staging folder into hotend-payload-<version>-<commit>.tar.gz, owned by
#      root, with fixed dates and order, and writes its SHA-256 beside it;
#   7. unpacks that archive as Setup would and slices a small part with it and the real
#      Bambu Studio (prove_payload.py). Only then is there a proof beside the archive, and
#      without one the archive is deleted and no Setup can be compiled from it.
#
# The layout, as it lands in /opt/hotend:
#   bin/                        hotend-desktop, hotend and the helper programs
#   lib/Hotend/                 the window's resource folder (Tauri looks in ../lib/Hotend)
#   lib/Hotend/python/          the Python environment; bin/python is its interpreter
#   libexec/first_start.py      run by Setup as root after unpacking (first_start.py says how)
#   libexec/run                 starts hotend or hotend-desktop with the one Python and slicer
#   libexec/fetch-slicer.sh     downloads and unpacks the pinned Bambu Studio, as maker
#   share/packages.txt          the Ubuntu packages Setup installs, from what the programs,
#                               the Python environment and the slicer load
#                               (runtime_packages.py)
#   licences/                   LICENSE, NOTICE and every shipped component's files
#   hotend-payload.json         {"version", "commit", "serial", "release"}; serial orders
#                               two payloads, release is the Ubuntu release it is built for
#
# The slicer is not in the payload, but its libraries go on the package list: set
# HOTEND_SLICER_TREE to Bambu Studio unpacked by fetch-slicer.sh, the version
# first_start.py pins.
#
# The package names and the C library the programs need come from the system that builds
# the payload, so it builds only on the Ubuntu release Setup installs (RELEASE below), and
# first start refuses a distribution of another release.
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

# The one Ubuntu release Setup installs; first_start.py checks the payload against it.
RELEASE="24.04"
BUILD_SYSTEM="$(. /etc/os-release && printf '%s %s' "${ID:-}" "${VERSION_ID:-}")"
if [ "$BUILD_SYSTEM" != "ubuntu $RELEASE" ]; then
  say "build-payload: builds only on Ubuntu $RELEASE, the release Setup installs; this"
  say "system is '${BUILD_SYSTEM}'."
  exit 1
fi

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
BUILD_DIR="$TARGET_DIR/payload-build"
for folder in "$HOME" "$REPO" "$TARGET_DIR"; do
  case "$folder" in
    *[[:space:]]*)
      say "build-payload: '$folder' holds a space; the path remapping cannot name it"
      exit 1
      ;;
  esac
done
# The folders of this computer appear in the programs (panic messages, C sources' file
# names) only under neutral names. Later entries win, so the narrower folders come last.
SEP=$'\x1f'
REMAP=""
for pair in "$HOME=/build" "${CARGO_HOME:-$HOME/.cargo}=/build/cargo" \
  "${RUSTUP_HOME:-$HOME/.rustup}=/build/rustup" "$REPO=/hotend" "$BUILD_DIR=/build/target"; do
  REMAP="$REMAP${REMAP:+$SEP}--remap-path-prefix=$pair"
  CMAP="${CMAP:-}${CMAP:+ }-ffile-prefix-map=$pair"
done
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
export CARGO_ENCODED_RUSTFLAGS="$REMAP" CFLAGS="$CMAP" CXXFLAGS="$CMAP"
cargo build --release --locked --offline --target-dir "$BUILD_DIR" \
  -p hotend-desktop --bin hotend-desktop --features tauri/custom-protocol
# The helpers, as `<program> <package>` lines.
HELPERS="$(python3 "$HERE/helper_programs.py")"
PROGRAMS=(hotend-desktop hotend)
WANTED=(-p hotend-cli --bin hotend)
while read -r program package; do
  PROGRAMS+=("$program")
  WANTED+=(-p "$package" --bin "$program")
done <<<"$HELPERS"
cargo build --release --locked --offline --target-dir "$BUILD_DIR" "${WANTED[@]}"
unset CARGO_ENCODED_RUSTFLAGS CFLAGS CXXFLAGS

say "== staging"
rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/lib/Hotend" "$STAGE/libexec"
for program in "${PROGRAMS[@]}"; do
  install -m 0755 "$BUILD_DIR/release/$program" "$STAGE/bin/$program"
done
install -m 0644 "$HERE/first_start.py" "$STAGE/libexec/first_start.py"
install -m 0755 "$HERE/run" "$STAGE/libexec/run"
install -m 0755 "$HERE/fetch-slicer.sh" "$STAGE/libexec/fetch-slicer.sh"

say "== the Python environment"
ENV="$STAGE/lib/Hotend/python"
REQUIRES="$(sed -n 's/^requires-python = "\(.*\)"$/\1/p' python/pyproject.toml)"
[ -n "$REQUIRES" ] || { say "build-payload: python/pyproject.toml names no Python version"; exit 1; }
FOUND="$(uv python find --offline --managed-python --no-project "$REQUIRES")"
BASE="$(cd "$(dirname "$(readlink -f "$FOUND")")/.." && pwd -P)"
say "    from $(basename "$BASE")"
cp -a "$BASE" "$ENV"
chmod -R u+w,go-w "$ENV"
rm -rf "$ENV"/bin/pip* "$ENV"/bin/idle* "$ENV"/lib/python3.*/site-packages/pip \
  "$ENV"/lib/python3.*/site-packages/pip-*.dist-info "$ENV"/lib/libtcl* "$ENV"/lib/libtk* \
  "$ENV"/lib/tcl* "$ENV"/lib/tk* "$ENV"/lib/itcl* "$ENV"/lib/thread* \
  "$ENV"/lib/python3.*/tkinter "$ENV"/lib/python3.*/idlelib "$ENV"/lib/python3.*/turtledemo \
  "$ENV"/lib/python3.*/turtle.py "$ENV"/lib/python3.*/lib-dynload/_tkinter.*
ln -sfn python3 "$ENV/bin/python"
# Compiled files of the copy name the folders it was used from; the first start compiles
# them again in place. The build settings uv wrote name uv's folder: they name the
# installed place instead.
find "$ENV" -name __pycache__ -type d -prune -exec rm -rf {} +
python3 - "$ENV" "$BASE" /opt/hotend/lib/Hotend/python <<'PY'
import sys
from pathlib import Path
env, old, new = Path(sys.argv[1]), sys.argv[2].encode(), sys.argv[3].encode()
for path in env.rglob("*"):
    if path.is_file() and not path.is_symlink():
        data = path.read_bytes()
        if old in data and b"\0" not in data[:8192]:
            path.write_bytes(data.replace(old, new))
PY
(cd python && uv export --frozen --offline --no-dev --no-emit-project --no-header \
  --format requirements-txt --output-file "$OUT/requirements.txt" >/dev/null)
uv pip install --offline --no-config --python "$ENV/bin/python" --break-system-packages \
  --require-hashes --no-deps -r "$OUT/requirements.txt"
rm -rf "$OUT/wheel"
(cd python && uv build --offline --no-config --wheel --out-dir "$OUT/wheel" >/dev/null)
uv pip install --offline --no-config --python "$ENV/bin/python" --break-system-packages \
  --no-deps "$OUT"/wheel/hotend_python-*.whl
# The record of where the wheel was installed from names a folder of the build.
rm -f "$ENV"/lib/python3.*/site-packages/hotend_python-*.dist-info/direct_url.json
# Programs the wheels installed name the staging folder in their first line; Hotend
# starts none of them (its workers run as `python -I -m ...`), so they are not shipped.
find "$ENV/bin" -type f -exec grep -l -s -F "$STAGE" {} + | xargs -r rm -f
find "$ENV" -name __pycache__ -type d -prune -exec rm -rf {} +
"$ENV/bin/python" -I -B -c 'import hotend_engine, hotend_agent, hotend_fit, build123d'

say "== runtime packages"
if [ -z "${HOTEND_SLICER_TREE:-}" ] || [ ! -x "$HOTEND_SLICER_TREE/bin/bambu-studio" ]; then
  say "build-payload: set HOTEND_SLICER_TREE to Bambu Studio unpacked by fetch-slicer.sh"
  exit 1
fi
mkdir -p "$STAGE/share"
python3 "$HERE/runtime_packages.py" --out "$STAGE/share/packages.txt" \
  --slicer "$HOTEND_SLICER_TREE" "$STAGE/bin" "$ENV"
chmod 0644 "$STAGE/share/packages.txt"

say "== licences"
python3 "$HERE/collect_licences.py" --repo "$REPO" --out "$STAGE/licences" --python-env "$ENV"

say "== a model built with the staged layout"
SMOKE="$OUT/smoke"
rm -rf "$SMOKE"
mkdir -p "$SMOKE"
HOTEND_PYTHON="$ENV/bin/python" PYTHONDONTWRITEBYTECODE=1 \
  "$STAGE/bin/hotend" --data-dir "$SMOKE/data" build python/tests/models/box.py
find "$ENV" -name __pycache__ -type d -prune -exec rm -rf {} +
rm -rf "$SMOKE"

say "== nothing names this computer"
python3 "$HERE/check_build_paths.py" "$STAGE" --text "$HOME" --text "$REPO" \
  --text "$TARGET_DIR" --text "$OUT" --word "$(id -un)"

# Written last: a staging folder without it is not a payload.
python3 - "$STAGE/hotend-payload.json" "$VERSION" "$COMMIT" "$SERIAL" "$RELEASE" <<'PY'
import json, sys
path, version, commit, serial, release = sys.argv[1:]
info = {"version": version, "commit": commit, "serial": int(serial), "release": release}
with open(path, "w", encoding="utf-8") as f:
    json.dump(info, f, indent=2)
    f.write("\n")
PY
chmod 0644 "$STAGE/hotend-payload.json"

say "== archive"
find "$STAGE" -type d -exec chmod 0755 {} +
python3 "$HERE/check_payload_tree.py" "$STAGE"
rm -f "$OUT/$NAME.tar.gz" "$OUT/$NAME.tar.gz.sha256" "$OUT/$NAME.tar.gz.proof"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SERIAL" \
  --format=gnu -C "$STAGE" -cf - . | gzip -n -6 >"$OUT/$NAME.tar.gz"
(cd "$OUT" && sha256sum "$NAME.tar.gz" >"$NAME.tar.gz.sha256")

say "== a real slice through the payload"
if ! python3 "$HERE/prove_payload.py" "$OUT/$NAME.tar.gz" --slicer "$HOTEND_SLICER_TREE" \
  --counter-proof; then
  rm -f "$OUT/$NAME.tar.gz" "$OUT/$NAME.tar.gz.sha256" "$OUT/$NAME.tar.gz.proof"
  say "build-payload: this payload cannot slice; its archive is deleted"
  exit 1
fi
say "build-payload: $OUT/$NAME.tar.gz ($(du -h "$OUT/$NAME.tar.gz" | cut -f1))"
cat "$OUT/$NAME.tar.gz.sha256"
