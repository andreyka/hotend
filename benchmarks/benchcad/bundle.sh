#!/usr/bin/env bash
# Assemble the dedicated Linux executable with the release's relocatable Python.
set -euo pipefail
umask 077
stage=$(realpath "${1:?pass a Hotend payload stage folder}")
out=$(realpath -m "${2:?pass output.tar.gz}")
cd "$(dirname "$0")/../.."
test -f "$stage/lib/Hotend/python/bin/python"
"$stage/lib/Hotend/python/bin/python" -IB -c 'from hotend_engine.context import BuildContext; from hotend_engine.source_step import fresh_shape; assert callable(BuildContext.source_step)'
test ! -e "$out" || { echo "Choose a new output file" >&2; exit 1; }
cargo build --locked --example benchcad -p hotend-core --features benchcad
cargo build --locked -p hotend-sandbox --bin hotend-sandbox
bin="${CARGO_TARGET_DIR:-target}/debug"
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
install -s "$bin/examples/benchcad" "$bin/hotend-sandbox" "$dir"
install -m 644 benchmarks/benchcad/{artifacts,worker}.py "$dir"
python3 - "$stage" "$dir" <<'PY'
import json, pathlib, subprocess, sys, tomllib
stage, dest = map(pathlib.Path, sys.argv[1:])
payload = json.loads((stage/"hotend-payload.json").read_text())
if payload["version"] != tomllib.loads(pathlib.Path("Cargo.toml").read_text())["workspace"]["package"]["version"]:
    sys.exit("Runtime and Hotend source version differ")
revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
if subprocess.check_output(["git","status","--porcelain","--","crates","benchmarks/benchcad","python"]):
    revision += "-dirty"
(dest/"version.json").write_text(json.dumps(dict(payload, source=revision, source_step=True)))
PY
tar --exclude='__pycache__' -cf - -C "$dir" version.json benchcad hotend-sandbox artifacts.py worker.py -C "$stage/lib/Hotend" python | gzip -1 >"$out"
sha256sum "$out"
