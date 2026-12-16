"""Build, run and check a nine-case, no-inference Harbor integration test."""

import argparse
import json
import os
import shutil
import subprocess
import sys
from collections import Counter
from pathlib import Path

from sample_tasks import REVISION, check_checkout

HERE = Path(__file__).resolve().parent
MODEL = "openai/gpt-6"  # SDK shape only. Always served by the local stub.
METER = "http://meter:8080/openai/v1"


def read(path):
    return json.loads(path.read_text())


def lines(path):
    return [json.loads(s) for s in path.read_text().splitlines()]


def example_status(row, detail):
    """Preserve the publisher's position-only gate, including for valid legacy graphs."""
    if row["status"] == "scored" and detail["status"] == "scored":
        return "scored"
    pins = detail.get("pins", {})
    score = detail.get("score", {})
    if (
        row["kind"] == "ecad"
        and row["status"] == detail["status"] == "pending"
        and row["why"] == detail["why"] == "T6 not in position mode (legacy)"
        and pins.get("data_repo") == "BenchCAD-org/benchcad-2-main/examples"
        and pins.get("data_commit") == REVISION
        and detail.get("artifact") == "pred_graph.json"
        and detail.get("answer_rc") == 0
        and score.get("correspondence_mode") == "legacy"
        and score.get("status") == "ok"
    ):
        return "pending_legacy"
    raise ValueError(f"{row['case']}: no valid verifier result")


def check(job, requests, dataset):
    """Fail even if Harbor itself exits 0 on a failed, missing or unmetered trial."""
    rows = lines(job / "results.jsonl")
    expected = {item["name"]: item["kind"] for item in read(dataset)["tasks"]}
    summary = read(job / "summary.json")
    if (
        len(rows) != 9
        or len(expected) != 9
        or {r["case"] for r in rows} != set(expected)
    ):
        raise ValueError("Expected one trial for each bundled example")
    if len(summary) != 1 or summary[0]["label"] != "NOT REPORTABLE":
        raise ValueError("Unexpected reportability for the scripted provider")
    totals = Counter()
    for row in rows:
        case = row["case"]
        trial = job / row["trial"]
        totals[example_status(row, read(trial / "verifier/detail.json"))] += 1
        if (
            row["exception"]
            or row["reportable"]
            or row["usage_unread"]
            or row["scorer_failed"]
            or row["agent"] != "hotend"
            or row["kind"] != expected[case]
            or row["model"] != MODEL
            or row["effort"] != "high"
        ):
            raise ValueError(f"{case}: invalid trial, check the private Harbor logs")
        meta = read(trial / "agent/accounting.json")
        meter = read(trial / "artifacts/meter/usage.json")
        if (
            meter["upstreams"]["openai"] != "http://stubapi:8000"
            or meter["blocked"]
            or meter["refused"]
            or meter["budget"] != 500000
            or row["output_tokens"] != meta["output_tokens"]
            or row["output_tokens"] != row["tokens"]["output"]
            or row["output_tokens"] != 1000 * row["model_requests"]
        ):
            raise ValueError(f"{case}: unexpected meter or token count")
        if (
            not meta["submitted"]
            or meta["review_calls"] != 1
            or meta["review_end"] != "nothing_more"
            or meta["version"] != 1
            or row["tool_calls"] != meta["tool_calls"]
            or not 1 <= meta["attachments"] <= 4
        ):
            raise ValueError(f"{case}: incomplete Hotend workflow")
        totals.update(
            cases=1,
            requests=row["model_requests"],
            reviews=meta["review_calls"],
            images=meta["seed_images"],
            attachments=meta["attachments"],
        )
    calls = lines(requests)
    counts = Counter(c["action"] for c in calls)
    if (
        len(calls) != totals["requests"]
        or counts["review"] != 9
        or counts["save"] != 9
        or sum(c["images"] for c in calls if c["action"] == "save")
        != totals["attachments"]
        or any(c["effort"] != "high" or c["images"] < 1 for c in calls)
    ):
        raise ValueError("Stub evidence does not match agent usage")
    return dict(totals, reportable=False, inference="scripted")


def example_stub(out):
    # The bundled examples predate positional correspondence. Keep the
    # official Compose overlay intact and configure only our local test image.
    folder = out / "tmp" / "example-stub"
    folder.mkdir()
    shutil.copyfile(HERE / "stub/stub_api.py", folder / "stub_api.py")
    base = (HERE / "stub/Dockerfile").read_text()
    (folder / "Dockerfile").write_text(
        base.rstrip() + "\nENV STUB_GRAPH_FORMAT=legacy\n"
    )
    return folder


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--benchcad", required=True, type=Path)
    parser.add_argument("--bundle", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--n-concurrent", type=int, choices=range(1, 5), default=1)
    args = parser.parse_args()
    root = args.benchcad.resolve()
    check_checkout(root)
    out = args.out.resolve()
    if out.is_relative_to(root) or out.exists() or not args.bundle.is_file():
        parser.error(
            "Provide an existing bundle and a new output directory outside BenchCAD"
        )
    os.umask(0o077)
    out.mkdir(parents=True)
    for folder in ("stub", "tmp"):
        (out / folder).mkdir()
    # Docker installed via Snap cannot read Harbor's host-private /tmp.
    env = {
        k: os.environ[k]
        for k in ("PATH", "HOME", "USER", "LANG", "DOCKER_HOST", "XDG_RUNTIME_DIR")
        if k in os.environ
    }
    env.update(
        TMPDIR=str(out / "tmp"),
        HARBOR_TELEMETRY="0",
        LITELLM_LOCAL_MODEL_COST_MAP="True",
        OPENAI_API_KEY="hotend-offline",
        OPENAI_BASE_URL=METER,
        PYTHONPATH=str(HERE),
        HOTEND_BENCHCAD_BUNDLE=str(args.bundle.resolve()),
        STUB_CONTEXT=str(example_stub(out)),
        STUB_LOG_DIR=str(out / "stub"),
        STUB_METER_BUDGET="500000",
        PYTHONDONTWRITEBYTECODE="1",
    )
    if (
        subprocess.check_output(["harbor", "--version"], env=env, text=True).strip()
        != "0.20.0"
    ):
        sys.exit("Install harbor==0.20.0")
    tasks = out / "tasks"
    job = out / "jobs/examples"
    runner = root / "own_agent"
    subprocess.run(
        [
            root / ".venv/bin/python",
            HERE / "sample_tasks.py",
            "--benchcad",
            root,
            "--out",
            tasks,
        ],
        check=True,
        env=env,
    )
    subprocess.run(
        [
            "harbor",
            "run",
            "-p",
            tasks,
            "--agent",
            "hotend_harbor:HotendAgent",
            "-m",
            MODEL,
            "-o",
            job.parent,
            "--job-name",
            job.name,
            "-n",
            str(args.n_concurrent),
            "-k",
            "1",
            "--max-retries",
            "0",
            "-y",
            "--ak",
            "reasoning_effort=high",
            "--ae",
            "OPENAI_BASE_URL=" + METER,
            "--extra-docker-compose",
            runner / "metertest/stub_compose.yaml",
        ],
        check=True,
        env=env,
    )
    subprocess.run(
        [
            sys.executable,
            runner / "collect.py",
            job,
            "--out",
            job / "results.jsonl",
            "--summary",
            job / "summary.json",
        ],
        env=env,
        check=True,
    )
    report(out)


def report(out):
    result = check(
        out / "jobs/examples", out / "stub/requests.jsonl", out / "tasks/dataset.json"
    )
    (out / "checks.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
