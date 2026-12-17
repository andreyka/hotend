"""Preview or run BenchCAD Public privately. Public results are never reportable.

Supply a local, authorized Public download. This launcher does not obtain access.
--simulate uses a dummy API key and a local fixture. Only --execute-paid calls
a model provider, billing the selected trials at their actual usage.
"""

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

if __package__:
    from . import public_tasks as public
    from . import run_core
else:
    import public_tasks as public
    import run_core

HERE = Path(__file__).resolve().parent
METER = run_core.METERS["openai"]


def parse_args(argv=None):
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("benchcad", "bundle", "data", "out"):
        p.add_argument("--" + name, type=Path, required=True)
    p.add_argument("--cases", help="Optional subset: taskN/caseNNN,...")
    p.add_argument(
        "--model", help="openai/MODEL or gemini/MODEL (required for --execute-paid)"
    )
    p.add_argument("--effort", choices=("low", "medium", "high", "xhigh", "max"))
    p.add_argument("--n-concurrent", type=int, default=1)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Preview only (default)")
    mode.add_argument(
        "--simulate", action="store_true", help="Use local scripted responses"
    )
    mode.add_argument(
        "--execute-paid", action="store_true", help="Enable paid model calls"
    )
    args = p.parse_args(argv)
    if args.execute_paid and not args.model:
        p.error("Paid runs require an explicit --model")
    if args.cases is not None:
        items = args.cases.split(",")
        if len(items) != len(set(items)) or not all(
            re.fullmatch(r"task[1-6]/case[0-9]+", item) for item in items
        ):
            p.error("Expected unique Public case selectors")
    args.model = args.model or "openai/gpt-6"
    for name in ("benchcad", "bundle", "data", "out"):
        setattr(args, name, getattr(args, name).resolve())
    if args.out.exists() or args.out.is_relative_to(args.data):
        p.error("Provide a new output directory outside the Public data")
    # Reuse the Core launcher's model, bundle and paid-credential validation.
    # Do not invoke its main function, downloader, case builder or cleanup.
    run_core.parse_args(
        [
            "--benchcad",
            str(args.benchcad),
            "--bundle",
            str(args.bundle),
            "--jobs-dir",
            str(args.out),
            "--model",
            args.model,
            "--n-concurrent",
            str(args.n_concurrent),
            *(["--effort", args.effort] if args.effort else []),
            "--execute-paid" if args.execute_paid else "--dry-run",
        ]
    )
    args.provider = args.model.split("/", 1)[0]
    args.base_var = run_core.AGENT["providers"][args.provider][0]
    args.meter = run_core.METERS[args.provider]
    args.key_var = run_core.AGENT["keys"][args.provider]
    return args


def harbor_command(args):
    cmd = [
        "harbor",
        "run",
        "-p",
        args.out / "tasks",
        *run_core.AGENT["harbor"],
        "-m",
        args.model,
        "-o",
        args.out / "jobs",
        "--job-name",
        "public",
        "-n",
        str(args.n_concurrent),
        "-k",
        "1",
        "--max-retries",
        "0",
        "-y",
        "--ae",
        args.base_var + "=" + args.meter,
    ]
    if args.effort:
        cmd += ["--ak", "reasoning_effort=" + args.effort]
    if args.simulate:
        cmd += [
            "--extra-docker-compose",
            args.benchcad / "own_agent/metertest/stub_compose.yaml",
        ]
    return cmd


def agent_environment(args, env):
    if args.simulate:
        return dict(
            env,
            **{args.key_var: "hotend-offline", args.base_var: args.meter},
            STUB_CONTEXT=str(HERE / "stub"),
            STUB_LOG_DIR=str(args.out / "stub"),
            STUB_METER_BUDGET="500000",
        )
    if not args.execute_paid:
        raise SystemExit("Preview cannot launch an agent")
    return {**env, args.base_var: args.meter, args.key_var: os.environ[args.key_var]}


def check(args, job):
    def read(path):
        return json.loads(path.read_text())

    index = read(args.out / "tasks/dataset.json")
    expected = {item["name"] for item in index["tasks"]}
    rows = [
        json.loads(line) for line in (job / "results.jsonl").read_text().splitlines()
    ]
    summary = read(job / "summary.json")
    count = len(args.cases.split(",")) if args.cases else 100
    if (
        len(expected) != count
        or index["data_repo"] != public.PUBLIC_REPO
        or index["dataset"] != public.DATASET
        or index["reportable"]
        or index["data_commit"] != public.PUBLIC_COMMIT
        or len(summary) != 1
        or summary[0]["label"] != "NOT REPORTABLE"
        or summary[0]["pending"]
        or len(rows) != len(expected)
        or len({r["agent_version"] for r in rows}) != 1
        or {r["case"] for r in rows} != expected
    ):
        raise SystemExit("Invalid Public collection. Inspect private records.")
    totals = {
        "dataset": public.DATASET,
        "reportable": False,
        "cases": len(rows),
        "requests": 0,
        "reviews": 0,
        "output_tokens": 0,
        "no_submission": 0,
        "inference": "scripted" if args.simulate else "paid",
    }
    for row in rows:
        if (
            row["reportable"]
            or row["pins"].get("data_commit") != public.PUBLIC_COMMIT
            or row["status"] not in {"scored", "no_submission"}
            or row["exception"]
            or row["agent"] != "hotend"
            or row["model"] != args.model
            or row["effort"] != args.effort
            or row["usage_unread"]
            or row["scorer_failed"]
            or not row["model_requests"]
            or row["budget"] != 500000
        ):
            raise SystemExit("Invalid Public trial. Inspect private records.")
        trial = job / row["trial"]
        pins = read(trial / "verifier/detail.json")["pins"]
        if (
            pins.get("dataset") != public.DATASET
            or pins.get("reportable") is not False
            or pins.get("data_repo") != public.PUBLIC_REPO
            or pins.get("data_commit") != public.PUBLIC_COMMIT
            or pins.get("data_revision") != "v2.1"
            or pins.get("harness_commit") != public.REVISION
        ):
            raise SystemExit("Unexpected verifier identity for Public evaluation")
        meta = read(trial / "agent/accounting.json")
        meter = read(trial / "artifacts/meter/usage.json")
        upstream = (
            "http://stubapi:8000"
            if args.simulate
            else run_core.UPSTREAMS[args.provider]
        )
        if meter["upstreams"][args.provider] != upstream or meter["blocked"]:
            raise SystemExit("Unexpected Public meter routing")
        if args.simulate and (
            row["status"] != "scored"
            or not meta["submitted"]
            or meta["review_calls"] != 1
            or meta["review_end"] != "nothing_more"
            or row["output_tokens"] != meta["output_tokens"]
            or row["output_tokens"] != 1000 * row["model_requests"]
        ):
            raise SystemExit("Scripted Public workflow did not complete")
        totals["requests"] += row["model_requests"]
        totals["output_tokens"] += row["output_tokens"]
        totals["reviews"] += meta["review_calls"]
        totals["no_submission"] += int(row["status"] == "no_submission")
    if not args.simulate:
        totals["mean"] = summary[0]["mean"]
    return totals


def main():
    args = parse_args()
    digest = public.check_release(args.benchcad)
    preview = not (args.execute_paid or args.simulate)
    if preview:
        print("BenchCAD Public dry run (not reportable). No downloads or model calls.")
        print("Dataset revision", public.PUBLIC_COMMIT)
        if not args.data.exists() or (
            args.data.is_dir() and not any(args.data.iterdir())
        ):
            print(
                "No local Public snapshot. Access is unverified. An authorized download is needed."
            )
            return
        names = public.select_cases(public.verify_public(args.data, digest), args.cases)
        print(
            f"Verified the Public snapshot. Selected {len(names)} trials through {args.meter}."
        )
        return
    if not (args.data / "dataset.json").is_file():
        raise SystemExit("Provide an authorized local Public snapshot")
    os.umask(0o077)
    env = {
        key: os.environ[key]
        for key in ("PATH", "HOME", "USER", "LANG", "DOCKER_HOST", "XDG_RUNTIME_DIR")
        if key in os.environ
    }
    env.update(
        HARBOR_TELEMETRY="0",
        LITELLM_LOCAL_MODEL_COST_MAP="True",
        PYTHONDONTWRITEBYTECODE="1",
        PYTHONPATH=str(HERE),
        HOTEND_BENCHCAD_BUNDLE=str(args.bundle),
    )
    if (
        subprocess.check_output(["harbor", "--version"], env=env, text=True).strip()
        != "0.20.0"
    ):
        raise SystemExit("Install harbor==0.20.0")
    args.out.mkdir(parents=True)
    (args.out / "tmp").mkdir()
    env["TMPDIR"] = str(args.out / "tmp")
    if args.simulate:
        (args.out / "stub").mkdir()
    build = [
        args.benchcad / ".venv/bin/python",
        HERE / "public_tasks.py",
        "--benchcad",
        args.benchcad,
        "--out",
        args.out / "tasks",
        "--data",
        args.data,
    ]
    if args.cases:
        build += ["--cases", args.cases]
    job = args.out / "jobs/public"
    collect = [
        sys.executable,
        args.benchcad / "own_agent/collect.py",
        job,
        "--out",
        job / "results.jsonl",
        "--summary",
        job / "summary.json",
    ]
    # Keep trial names and any diagnostic details in the private job directory.
    with (args.out / "private.log").open("x") as log:
        for cmd in (build, harbor_command(args), collect):
            run_env = agent_environment(args, env) if cmd[0] == "harbor" else env
            if subprocess.run(
                cmd, env=run_env, stdout=log, stderr=subprocess.STDOUT, check=False
            ).returncode:
                raise SystemExit(
                    "Public run failed. Inspect private.log in the output directory."
                )
    info = check(args, job)
    public.write_json(args.out / "checks.json", info)
    print(json.dumps(info))


if __name__ == "__main__":
    main()
