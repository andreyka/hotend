"""Snapshot Hotend and link the test-only bridge in a fresh staging directory."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def fixture_hashes():
    return {f: sha((HERE / f).read_bytes()) for f in ("designs.py", "measure.py", "bridge.rs")}


def stage(out):
    frozen = out / "snapshot"
    frozen.mkdir(parents=True)
    cwd = frozen / "crates/hotend-core"
    for name in ("Cargo.toml", "Cargo.lock", "apps/desktop/src-tauri/Cargo.toml"):
        path = frozen / name
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, path)
    for name in ("crates", "apps/desktop/src-tauri/src", "python/hotend_agent",
                 "python/hotend_engine", "python/hotend_fit", "python/tests/engine/data"):
        shutil.copytree(ROOT / name, frozen / name,
                        ignore=shutil.ignore_patterns("__pycache__", "target", ".ruff_cache"))
    files = sorted(p for p in frozen.rglob("*") if p.is_file())
    sources = {str(p.relative_to(frozen)): sha(p.read_bytes()) for p in files}
    (out / "sources.json").write_text(json.dumps(sources, indent=1))
    (out / "fixtures.json").write_text(json.dumps(fixture_hashes(), indent=1))
    # Only in the throwaway source tree. The checkout and shipping binary
    # cannot route model requests to the stand-in server.
    shutil.copyfile(HERE / "bridge.rs", cwd / "src/review_pilot.rs")
    with (cwd / "src/lib.rs").open("a") as f:
        f.write("\n#[cfg(test)]\nmod review_pilot;\n")
    # Give the sandbox a Python package tree without the exercise or checker.
    # Never replace a stub through an existing symlink or hard link.
    env = out / "venv"
    shutil.copytree(ROOT / "python/.venv", env, symlinks=True,
                    ignore=shutil.ignore_patterns("hotend_python.pth", "__pycache__"))
    site, = (env / "lib").glob("python*/site-packages")
    with (site / "hotend_python.pth").open("x") as f:
        f.write(str(frozen / "python") + "\n")
    subprocess.run([env / "bin/python", "-IB", "-c",
                    ("import hotend_agent,hotend_engine,hotend_fit,sys,pathlib;"
                    "assert all(pathlib.Path(m.__file__).is_relative_to(sys.argv[1]) "
                    "for m in (hotend_agent,hotend_engine,hotend_fit))"), str(frozen)],
                   check=True)
    # The snapshot adds a test module and preserves the original source
    # timestamps. A shared target directory can supply a newer binary from
    # a different checkout with the same crate name. Isolate each candidate.
    with (out / "build.jsonl").open("wb") as log:
        subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "hotend-core",
                        "--target-dir", str(out / "target"),
                        "--lib", "--no-run", "--message-format=json"], cwd=frozen,
                       check=True, stdout=log)
    with (out / "build.jsonl").open() as log:
        exe, = [m["executable"] for m in map(json.loads, log)
                if m.get("executable") and m["target"]["name"] == "hotend_core"]
    shutil.copy2(exe, out / "offline-core")
    tests = subprocess.check_output([out / "offline-core", "--list", "review_pilot::conversation"])
    if b"review_pilot::conversation: test" not in tests:
        raise RuntimeError("incorrect offline test binary")
    launcher = Path(os.environ["HOTEND_SANDBOX_BIN"])
    shutil.copy2(launcher, out / launcher.name)
    (out / "candidate.json").write_text(json.dumps({
        "sha256": sha((out / "sources.json").read_bytes()),
        "core": sha((out / "offline-core").read_bytes()),
        "sandbox": sha((out / launcher.name).read_bytes()),
        "fixtures": fixture_hashes(),
    }, indent=1))
    print("Frozen candidate", out / "candidate.json", flush=True)
