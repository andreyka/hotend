"""Build the nine bundled BenchCAD v2.1 examples as offline Harbor fixtures.

Run with the official checkout's Python environment. No Core download, provider
key, Docker daemon or inference is needed. Only instruction.md and the agent
environment are for Hotend. tests/ and solution/ contain private verifier data.
"""

import argparse
import json
import subprocess
import sys
import tempfile
from pathlib import Path

REVISION = "b3e96f65c015d5d83e5163eaf0bfa15197a6db2b"
DATASET = "benchcad-2.1-examples"


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def check_checkout(root):
    def git(*args):
        return subprocess.check_output(["git", "-C", root, *args], text=True).strip()

    if git("rev-parse", "HEAD") != REVISION:
        raise SystemExit(f"Expected BenchCAD v2.1 at {REVISION}")
    if git(
        "status",
        "--porcelain",
        "--",
        "own_agent",
        "examples",
        "envs",
        "sandbox",
        "tools",
        "harness",
        "pyproject.toml",
        "uv.lock",
    ):
        raise SystemExit("Use a clean BenchCAD checkout")
    cases = sorted((root / "examples").glob("task[1-6]/cases/case*/case.json"))
    if len(cases) != 9:
        raise SystemExit("Expected the nine bundled examples")
    return [c.parent for c in cases]


def label_example(task, build):
    # The upstream builder always emits Core metadata. Replace the dataset
    # identity before exposing fixtures, so collect.py refuses a Core score.
    path = task / "tests/pins.json"
    pins = json.loads(path.read_text())
    pins.update(data_repo="BenchCAD-org/benchcad-2-main/examples", data_commit=REVISION)
    write_json(path, pins)
    config = task / "task.toml"
    config.write_text(
        config.read_text()
        .replace("benchcad-2.1-core", DATASET)
        .replace("BenchCAD 2.1 Core", "BenchCAD 2.1 example")
        .replace("one Core case", "one example")
    )

    # Reject a reference, even under a different filename, anywhere in the
    # context Docker can copy into the agent image.
    private = task / "tests/case"
    refs = {build.sha256(p) for p in (private / "gt").rglob("*") if p.is_file()}
    refs.update(build.sha256(private / n) for n in ("case.json", "expected.json"))
    for path in (task / "environment").rglob("*"):
        if path.is_symlink() or (path.is_file() and build.sha256(path) in refs):
            raise SystemExit(f"Unsafe file in agent environment: {path}")


def prepare(root, out):
    if out.is_relative_to(root) or (
        out.exists() and (not out.is_dir() or any(out.iterdir()))
    ):
        raise SystemExit(
            "--out must be an empty destination outside the official checkout"
        )
    cases = check_checkout(root)
    sys.path.insert(0, str(root))
    from own_agent import build

    rev, tag = build.harness_rev()
    if (rev, tag) != (REVISION, "v2.1"):
        raise SystemExit("Expected a clean checkout tagged v2.1")
    meta = {
        "harness_commit": rev,
        "harness_tag": tag,
        "scorer_child": build.run_py_constants()["SCORER_CHILD"],
        "verifier_memory_mb": json.loads(
            (build.HERE / "verifier_memory.json").read_text()
        ),
    }
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        staging = Path(tmp) / "tasks"
        rows = []
        for case in cases:
            row = build.build_case(
                root / "examples", case.parent.parent.name, case.name, staging, meta
            )
            task = staging / row["name"]
            label_example(task, build)
            row["sha256"] = build.tree_sha256(task)
            rows.append(row)
        write_json(
            staging / "dataset.json",
            {
                "dataset": DATASET,
                "reportable": False,
                "n_tasks": len(rows),
                "token_budget": build.TOKEN_BUDGET,
                "data_commit": rev,
                "harness_commit": rev,
                "harness_tag": tag,
                "scorer_digest": build.SCORER_DIGEST,
                "tasks": rows,
            },
        )
        staging.rename(out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--benchcad", required=True, type=Path, help="Official v2.1 checkout"
    )
    parser.add_argument(
        "--out", required=True, type=Path, help="Empty Harbor task directory"
    )
    args = parser.parse_args()
    prepare(args.benchcad.resolve(), args.out.resolve())
    print(f"Prepared 9 BenchCAD examples in {args.out} (not reportable)")
