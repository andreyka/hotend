"""Seal a first-response cutoff or an interrupted active design, without a retry."""

import argparse
import json
import os
import sqlite3
from pathlib import Path


def seal(queue, results, name, *, timeout=False):
    from generate import ADAPTER, MODEL, REVISION, digest, evals, sha
    from meter import review_metadata

    manifest = json.loads((results / "manifest.json").read_text())
    tasks = json.loads(queue.read_text())
    (task,) = (t for t in tasks["tasks"] if t["id"] == name)
    folder = results / name
    if (
        manifest["queue"] != sha(queue.read_bytes())
        or manifest["revision"] != REVISION
        or manifest["model"] != MODEL
        or "rounds" not in manifest
        or manifest["adapter"] != sha(ADAPTER.encode())
        or task["sha256"] != digest(task["prompt"])
        or folder.resolve().parent != results.resolve()
        or folder.is_symlink()
    ):
        raise ValueError("Prompt or run mismatch")
    if (folder / "final.py").exists() or (folder / "metrics.json").exists():
        raise FileExistsError("An existing submission cannot be replaced")
    stderr = (folder / "private.stderr").read_text()
    rounds = manifest["rounds"]
    review = review_metadata(evals, stderr, rounds)
    usage = evals.USAGE_LINE.search(stderr)
    if review["end"] != ("off" if rounds is None else "not_started"):
        raise ValueError("Unexpected review evidence")
    if timeout:
        if not usage or "the run failed (timeout)" not in stderr:
            raise ValueError("Expected a CLI timeout with partial usage")
    elif "HOTEND_ANSWER_CUT=1" not in stderr.splitlines() or usage:
        raise ValueError("Expected a cutoff before review with no usage report")
    db = sqlite3.connect(
        (folder / "hotend.db").resolve().as_uri() + "?mode=ro", uri=True
    )
    try:
        events = db.execute(
            "SELECT outcome,detail_json FROM audit WHERE kind='agent'"
        ).fetchall()
        requests = db.execute(
            "SELECT name, outcome FROM audit WHERE kind='egress'"
        ).fetchall()
        review_started = db.execute(
            "SELECT 1 FROM audit WHERE kind IN ('review_start', 'review', 'review_cycle')"
        ).fetchone()
        versions = db.execute("SELECT count(*) FROM versions").fetchone()[0]
        if (
            len(events) != 1
            or events[0][0] != ("timeout" if timeout else "error")
            or not requests
            or json.loads(events[0][1])["llm_requests"] != len(requests)
            or any(row != ("anthropic", "ok") for row in requests)
            or review_started is not None
        ):
            raise ValueError("Unexpected agent or request evidence")
        if timeout:
            if not versions or db.execute("SELECT 1 FROM chat_messages").fetchone():
                raise ValueError("Expected a saved version without saved chat usage")
        elif versions or len(requests) != 1:
            raise ValueError("Expected exactly one failed request and no design")
    finally:
        db.close()
    text = task["prompt"].rstrip() + "\n\n" + ADAPTER
    row = {
        "id": name,
        "model": MODEL,
        "instruction_sha256": task["sha256"],
        "prompt_sha256": sha(text.encode()),
        "review": review,
        "seconds": None,
        "usage": {
            "input": None,
            "output": None,
            "read": None,
            "calls": len(requests),
            "estimated_usd": None,
        },
        "error": "The first response reached its token limit before any model was saved. Usage was unavailable.",
        "final_sha256": sha(b""),
    }
    candidate = b""
    if timeout:
        from generate import active_model, render

        if manifest["exporter"] != sha(
            Path(__file__).with_name("portable.py").read_bytes()
        ):
            raise ValueError("Export code changed since generation")
        version, status, source, params = active_model(folder)
        if status != "ok" or not 0 < int(usage[1]) < len(requests):
            raise ValueError("Expected an active build and an incomplete usage record")
        # These are cumulative partial counts, not a priced receipt for the whole task.
        cached = evals.CACHE_LINE.search(stderr)
        candidate = render(source, params).encode()
        row.update(
            version=version,
            status=status,
            source_sha256=sha(source.encode()),
            final_sha256=sha(candidate),
            partial_usage={
                "calls": int(usage[1]),
                "input": int(usage[3]),
                "output": int(usage[4]),
                "read": int(cached[1]) if cached else None,
            },
            error="Hotend timed out before review. The active saved version was submitted. Usage was incomplete.",
        )
    with (folder / "final.py").open("xb") as f:
        f.write(candidate)
    with (folder / "metrics.json").open("x") as f:
        json.dump(row, f, indent=2)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("queue", type=Path)
    parser.add_argument("results", type=Path)
    parser.add_argument("name")
    parser.add_argument("--timeout", action="store_true")
    args = parser.parse_args()
    seal(args.queue, args.results, args.name, timeout=args.timeout)
