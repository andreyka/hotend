"""Build private Harbor tasks from an already authorized BenchCAD Public download.

No network or credentials. Even a complete evaluation of the Public set is
non-reportable. Keep the task folders and all trial artifacts private.
"""

import argparse
import hashlib
import json
import re
import sys
import tempfile
from pathlib import Path

if __package__:
    from .sample_tasks import REVISION, check_checkout, write_json
else:
    from sample_tasks import REVISION, check_checkout, write_json

PUBLIC_REPO = "BenchCAD/benchcad-2.0-public"
PUBLIC_COMMIT = "1ef73a9bb7410977c40bebf182c6016127982b3c"
DATASET = "benchcad-2.1-public"
# Git blob IDs from the pinned release's public Hugging Face metadata
# (/api/datasets/{repo}/revision/{commit}?blobs=true). No trust in local cache
# names or sidecars. The authenticated manifest itself uses SHA-256 for files.
BLOBS = {
    "dataset.json": "b710732719c454e5518bf3caed6a81686c53ce19",
    "MANIFEST.sha256": "e8c5316cab64fd2c50d14b09fb639484f2354001",
}


def _blob(data, name):
    path = data / name
    if path.is_symlink() or not path.is_file():
        raise SystemExit(f"Missing regular Public file {name}")
    raw = path.read_bytes()
    header = f"blob {len(raw)}\0".encode()
    if hashlib.sha1(header + raw, usedforsecurity=False).hexdigest() != BLOBS[name]:
        raise SystemExit(f"{name} does not match the pinned v2.1 Public release")
    return raw


def _verify_files(data, manifest):
    listed = set()
    for line in manifest.splitlines():
        digest, name = line.split(None, 1)
        rel = Path(name)
        if rel.is_absolute() or ".." in rel.parts or rel in listed:
            raise SystemExit("Unsafe or duplicate Public manifest path")
        path = data / rel
        if (
            any((data / p).is_symlink() for p in [rel, *rel.parents])
            or not path.is_file()
        ):
            raise SystemExit("Missing or linked Public file")
        with path.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise SystemExit("Public file failed SHA-256 verification")
        listed.add(rel)

    # Unlisted files could otherwise affect the brief, be staged by the
    # sandbox or become part of the verifier's case tree.
    for folder in data.glob("task[1-6]"):
        for path in folder.rglob("*"):
            if path.is_symlink() or (
                not path.is_dir() and path.relative_to(data) not in listed
            ):
                raise SystemExit("Unexpected file in the Public task tree")
    return sorted(
        f"{p.parts[0]}/{p.parent.name}"
        for p in listed
        if re.fullmatch(r"task[1-6]/cases/case[0-9]+/case\.json", p.as_posix())
    )


def verify_public(data, scorer_digest):
    ds = json.loads(_blob(data, "dataset.json"))
    if (
        ds.get("name"),
        ds.get("version"),
        ds.get("n_cases"),
        ds.get("scorer_digest"),
    ) != (PUBLIC_REPO.split("/")[1], "1.0", 100, scorer_digest):
        raise SystemExit("Expected the complete v2.1 Public set with matching scorer")
    names = _verify_files(data, _blob(data, "MANIFEST.sha256").decode())
    if len(names) != 100 or len({n.split("/")[0] for n in names}) != 6:
        raise SystemExit("Expected 100 Public cases across six tasks")
    return names


def select_cases(names, cases):
    if cases is None:
        return names
    chosen = cases.split(",")
    if len(set(chosen)) != len(chosen) or not set(chosen) <= set(names):
        raise SystemExit("Unknown or duplicate Public case")
    return chosen


def _label(task, build):
    # build_case always stamps Core. Correct both the verifier pins used by
    # collect.py and all Harbor task labels before the staged tree is visible.
    path = task / "tests/pins.json"
    pins = json.loads(path.read_text())
    pins.update(
        data_repo=PUBLIC_REPO,
        data_commit=PUBLIC_COMMIT,
        data_revision="v2.1",
        dataset=DATASET,
        reportable=False,
    )
    write_json(path, pins)
    config = task / "task.toml"
    config.write_text(
        config.read_text()
        .replace("benchcad-2.1-core", DATASET)
        .replace("BenchCAD 2.1 Core", "BenchCAD 2.1 Public")
        .replace("one Core case", "one Public case (not reportable)")
    )

    case = task / "tests/case"
    private = {
        build.sha256(p)
        for p in case.rglob("*")
        if p.is_file() and not p.is_relative_to(case / "input")
    }
    for p in (task / "environment").rglob("*"):
        if (
            p.is_symlink()
            or p.name in {"gt", "_oracle", "case.json", "expected.json"}
            or (p.is_file() and build.sha256(p) in private)
        ):
            raise SystemExit("Public reference data in agent environment")


def check_release(root):
    check_checkout(root)
    release = json.loads((root / "releases/benchcad-2.1.json").read_text())
    if release["datasets"]["public"] != {
        "repo": PUBLIC_REPO,
        "revision": "v2.1",
        "commit": PUBLIC_COMMIT,
        "dataset_version": "1.0",
    }:
        raise SystemExit("Expected the pinned Public v2.1 release")
    return release["scorer_digest"]


def prepare(root, data, out, cases=None):
    root, data, out = root.resolve(), data.resolve(), out.resolve()
    if (
        out.is_relative_to(root)
        or out.is_relative_to(data)
        or (out.exists() and (not out.is_dir() or any(out.iterdir())))
    ):
        raise SystemExit(
            "--out must be an empty directory outside the data and checkout"
        )
    digest = check_release(root)
    sys.path.insert(0, str(root))
    from envs.common.ecad_graph.spatial_reference import scorer_digest
    from own_agent import build

    if (
        build.ROOT != root
        or build.harness_rev() != (REVISION, "v2.1")
        or digest != build.SCORER_DIGEST
        or scorer_digest() != build.SCORER_DIGEST
    ):
        raise SystemExit("Expected a clean pinned v2.1 checkout and scorer")
    names = select_cases(verify_public(data, build.SCORER_DIGEST), cases)
    meta = {
        "harness_commit": REVISION,
        "harness_tag": "v2.1",
        "scorer_child": build.run_py_constants()["SCORER_CHILD"],
        "verifier_memory_mb": {"default": 8192},
    }
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        staging = Path(tmp) / "tasks"
        staging.mkdir(mode=0o700)
        rows = []
        for name in names:
            task, cid = name.split("/")
            row = build.build_case(data, task, cid, staging, meta)
            folder = staging / row["name"]
            _label(folder, build)
            row["sha256"] = build.tree_sha256(folder)
            rows.append(row)
        info = {
            "dataset": DATASET,
            "reportable": False,
            "n_tasks": len(rows),
            "token_budget": build.TOKEN_BUDGET,
            "data_repo": PUBLIC_REPO,
            "data_commit": PUBLIC_COMMIT,
            "data_revision": "v2.1",
            "harness_commit": REVISION,
            "harness_tag": "v2.1",
            "scorer_digest": build.SCORER_DIGEST,
            "tasks": rows,
        }
        write_json(staging / "dataset.json", info)
        staging.rename(out)
    return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--benchcad", type=Path, required=True)
    parser.add_argument(
        "--data", type=Path, required=True, help="Complete local Public snapshot"
    )
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cases", help="Optional subset: taskN/caseNNN,...")
    args = parser.parse_args()
    index = prepare(args.benchcad, args.data, args.out, args.cases)
    print(f"Prepared {index['n_tasks']} Public tasks (not reportable)")
