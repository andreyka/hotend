"""Materialize only the ordered CAD-bench prompts. No solutions enter the work queue."""

import hashlib
import json
import subprocess
import sys
import tomllib
from pathlib import Path

REVISION = "f1084c3d345f859ba48a4bd9d5c95bccca7dcb46"


def digest(text):
    return hashlib.sha256(text.strip().encode()).hexdigest()


def tasks(repo):
    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args], text=True).strip()

    if git("rev-parse", "HEAD") != REVISION or git(
        "status", "--porcelain", "--", "dataset", "images", "verifier"
    ):
        raise ValueError("Expected clean CAD-bench release " + REVISION)
    dataset = Path(repo) / "dataset"
    rows = []
    for index, entry in enumerate(
        tomllib.loads((dataset / "dataset.toml").read_text())["tasks"], 1
    ):
        name = entry["name"].removeprefix("cad-bench/")
        task = dataset / name
        info = tomllib.loads((task / "task.toml").read_text())
        if info["metadata"]["order"] != index or info["task"]["name"] != entry["name"]:
            raise ValueError("Task order or identity mismatch")
        text = (task / "instruction.md").read_text()
        rows.append(
            {
                "id": name,
                "difficulty": info["metadata"]["difficulty"],
                "prompt": text,
                "sha256": digest(text),
                "digest": entry["digest"],
            }
        )
    if len(rows) != 17 or len({r["sha256"] for r in rows}) != 17:
        raise ValueError("Expected 17 unique public prompts")
    return {"revision": REVISION, "tasks": rows}


if __name__ == "__main__":
    print(json.dumps(tasks(sys.argv[1]), indent=2))
