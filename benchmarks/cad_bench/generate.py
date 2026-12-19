"""One Hotend conversation per prompt. Requires explicit paid opt-in. Never grade here."""

import argparse
import fcntl
import hashlib
import json
import math
import os
import re
import sqlite3
import time
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

from hotend_agent import evals

from portable import render
from prepare import REVISION, digest

MODEL = "claude-fable-5-2"
ADAPTER = """
Submission interface for this task
Use Hotend's normal tools to complete and verify the design now in this one conversation.
The active saved Hotend model is your submission. An automatic exporter creates final.py
from its build(p, ctx) and actual parameter values. Do not write files directly or
return only a code block. Do not slice or print. Use millimetres and the specified
world coordinates, including negative coordinates. Do not move bodies for printing.
Return a dictionary mapping part names to Build123D shapes in the requested pose.
Use a literal PARAMS dictionary and normal Hotend metadata. Use explicit imports.
Make build self-contained, with no ctx helpers, external files, research, or Hotend
library imports. The target verifier allows imports from build123d, math and numpy
and the following builtins only: abs all any bool dict enumerate float int len list
max min pow print range round set str sum tuple zip. Avoid classes and annotations.
Use your judgement where the specification leaves design choices open.
""".strip()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def active_model(folder):
    db = sqlite3.connect(
        (folder / "hotend.db").resolve().as_uri() + "?mode=ro", uri=True
    )
    try:
        rows = db.execute(
            "SELECT p.id,v.number,v.status,v.params_json FROM projects p JOIN versions v "
            "ON v.project_id=p.id AND v.number=p.current_version"
        ).fetchall()
    finally:
        db.close()
    if len(rows) != 1:
        return None
    project, version, status, values = rows[0]
    if not re.fullmatch("[a-zA-Z0-9-]+", project) or type(version) is not int:
        raise ValueError("Invalid version path")
    source = folder / "projects" / project / "versions" / str(version) / "model.py"
    return version, status, source.read_text(), json.loads(values)


def meter(folder, stderr, rounds):
    from meter import read_db, review_metadata, value

    d, v, _, requests = read_db(folder / "hotend.db", review_enabled=rounds is not None)
    combined = value(d + v)
    review = review_metadata(evals, stderr, rounds)
    line = evals.USAGE_LINE.search(stderr)
    if not line or review["end"] == "invalid_summary":
        raise RuntimeError("Missing usage metadata, check before continuing")
    calls, _, inputs, outputs = map(int, line.groups())
    charged = (
        inputs + review.get("input_tokens", 0),
        outputs + review.get("output_tokens", 0),
    )
    if (
        charged != (combined["input"], combined["output"])
        or combined["calls"] != requests
    ):
        raise RuntimeError("Usage mismatch, check before continuing")
    return {
        "review": review,
        "design_requests": calls,
        "usage": combined,
        "reviewer": value(v),
    }


def run(task, args):
    name = task["id"]
    folder = args.out / name
    folder.mkdir(mode=0o700)
    print("START", name, flush=True)
    agent = evals.Hotend(args.binary, folder)
    text = task["prompt"].rstrip() + "\n\n" + ADAPTER
    rounds = args.review_rounds
    review_args = [] if rounds is None else ["--review-rounds", str(rounds)]
    start = time.monotonic()
    result = agent.run(
        "chat",
        "Design",
        text,
        "--provider",
        "anthropic",
        "--model",
        MODEL,
        "--secrets",
        args.secrets,
        "--max-turns",
        "24",
        *review_args,
        timeout=evals.CHAT_TIMEOUT + (evals.REVIEW_TIMEOUT if review_args else 0),
    )
    (folder / "private.stderr").write_text(result.stderr)
    row = dict(
        id=name,
        model=MODEL,
        instruction_sha256=task["sha256"],
        prompt_sha256=sha(text.encode()),
        seconds=round(time.monotonic() - start, 3),
        exit_code=result.returncode,
        **meter(folder, result.stderr, rounds),
    )
    active = active_model(folder)
    candidate = ""
    if active:
        version, status, source, params = active
        row.update(version=version, status=status, source_sha256=sha(source.encode()))
        try:
            candidate = render(source, params)
        except ValueError:
            row["error"] = "Hotend source could not be packaged for the verifier"
    else:
        row["error"] = "No saved model"
    # Even a missing model goes to the verifier. Never retry or select another version.
    (folder / "final.py").write_text(candidate)
    row["final_sha256"] = sha(candidate.encode())
    if result.returncode:
        row["error"] = "CLI ended with an error"
    tmp = folder / "metrics.tmp"
    tmp.write_text(json.dumps(row, indent=2))
    tmp.replace(folder / "metrics.json")
    print(
        "END",
        name,
        row["review"]["end"],
        row.get("version"),
        row["usage"]["estimated_usd"],
        flush=True,
    )
    if result.returncode:
        raise RuntimeError("Check provider before starting more tasks")


def schedule(args):
    data = json.loads(args.queue.read_text())
    tasks = data["tasks"]
    if (
        data["revision"] != REVISION
        or len(tasks) != 17
        or len({r["id"] for r in tasks}) != 17
        or any(
            not re.fullmatch("[a-z0-9_]+", r["id"])
            or digest(r["prompt"]) != r["sha256"]
            for r in tasks
        )
    ):
        raise ValueError("Invalid queue")
    if not args.paid:
        mode = (
            "off"
            if args.review_rounds is None
            else f"on, up to {args.review_rounds} fixes"
        )
        print(f"Dry run, {len(tasks)} prompts. Review {mode}. No provider requests.")
        return
    if not (0 < args.reserve <= args.ceiling and math.isfinite(args.ceiling)):
        raise ValueError("Set an estimated ceiling and a positive per-task reserve")
    args.out.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (args.out / "run.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        _schedule_locked(args, tasks)


def _schedule_locked(args, tasks):
    settings = {
        "revision": REVISION,
        "model": MODEL,
        "rounds": args.review_rounds,
        "adapter": sha(ADAPTER.encode()),
        "queue": sha(args.queue.read_bytes()),
        "binary": sha(args.binary.read_bytes()),
        "exporter": sha(Path(__file__).with_name("portable.py").read_bytes()),
    }
    manifest = args.out / "manifest.json"
    if manifest.exists():
        previous = json.loads(manifest.read_text())
        if previous != settings or type(previous["rounds"]) is not type(
            args.review_rounds
        ):
            raise ValueError("Protocol changed during run")
    else:
        manifest.write_text(json.dumps(settings, indent=2))
    remaining = []
    for task in tasks:
        folder = args.out / task["id"]
        if not folder.exists():
            remaining.append(task)
        elif not (folder / "metrics.json").exists():
            raise RuntimeError(
                "Inspect incomplete case before continuing: " + task["id"]
            )
    remaining = remaining[: args.limit]
    running = set()
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        while remaining or running:
            spent = sum(
                (
                    cost
                    if (cost := json.loads(f.read_text())["usage"]["estimated_usd"])
                    is not None
                    else args.reserve
                )
                for f in args.out.glob("*/metrics.json")
            )
            print("Estimated USD", round(spent, 4), flush=True)
            while (
                remaining
                and len(running) < args.workers
                and not (args.out / "STOP").exists()
                and spent + (len(running) + 1) * args.reserve <= args.ceiling
            ):
                running.add(pool.submit(run, remaining.pop(0), args))
            if not running:
                if remaining:
                    raise SystemExit("Stopped before another paid task")
                break
            done, running = wait(running, return_when=FIRST_COMPLETED)
            for future in done:
                future.result()


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("queue", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--secrets", choices=["env", "file", "keyring"], default="env")
    parser.add_argument("--workers", type=int, choices=range(1, 6), default=1)
    parser.add_argument("--limit", type=int, choices=range(1, 18), default=17)
    parser.add_argument(
        "--review-rounds",
        type=int,
        choices=range(6),
        help="Enable review (default off). 0 reports only, 1-5 allow corrections.",
    )
    parser.add_argument("--paid", action="store_true")
    parser.add_argument("--ceiling", type=float, default=0)
    parser.add_argument("--reserve", type=float, default=10)
    schedule(parser.parse_args())
