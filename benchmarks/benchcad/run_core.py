"""Run Hotend through the unmodified BenchCAD v2.1 customized-harness launcher.

Defaults to an offline command preview. Only --execute-paid starts the full Core
run, which requires approved Core access and incurs provider charges.
"""

import argparse
import json
import os
import re
import runpy
import subprocess
import sys
import tarfile
from datetime import UTC, datetime
from pathlib import Path

if __package__:
    from .sample_tasks import REVISION, check_checkout
else:
    from sample_tasks import REVISION, check_checkout

AGENT = {
    "harbor": ["--agent", "hotend_harbor:HotendAgent"],
    "providers": {"openai": ["OPENAI_BASE_URL"], "gemini": ["GOOGLE_GEMINI_BASE_URL"]},
    "keys": {"openai": "OPENAI_API_KEY", "gemini": "GEMINI_API_KEY"},
    "effort": "reasoning_effort",
}


METERS = {"openai": "http://meter:8080/openai/v1", "gemini": "http://meter:8080/gemini"}
UPSTREAMS = {
    "openai": "https://api.openai.com",
    "gemini": "https://generativelanguage.googleapis.com",
}


def parse_args(argv=None):
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    p.add_argument("--benchcad", type=Path, required=True, help="Clean v2.1 checkout")
    p.add_argument("--bundle", type=Path, required=True, help="Hotend .tar.gz bundle")
    p.add_argument("--model", required=True, help="openai/MODEL or gemini/MODEL")
    p.add_argument("--effort", choices=["low", "medium", "high", "xhigh", "max"])
    p.add_argument("--jobs-dir", type=Path, required=True)
    p.add_argument(
        "--job-name",
        default=datetime.now(UTC).strftime("hotend-%Y%m%d-%H%M%S"),
    )
    p.add_argument("--n-concurrent", type=int, default=1)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Preview only (default)")
    mode.add_argument(
        "--execute-paid", action="store_true", help="Start all 100 paid cases"
    )
    args = p.parse_args(argv)
    if not re.fullmatch(r"(?:openai|gemini)/[A-Za-z0-9][A-Za-z0-9._-]*", args.model):
        p.error("Expected openai/MODEL or gemini/MODEL")
    provider = args.model.split("/", 1)[0]
    if provider == "gemini" and args.effort:
        p.error("Omit --effort to preserve Hotend's native Gemini thinking settings")
    credential = AGENT["keys"][provider]
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", args.job_name):
        p.error("Expected a simple job name")
    if not 1 <= args.n_concurrent <= 100:
        p.error("--n-concurrent must be between 1 and 100")
    args.benchcad = args.benchcad.resolve()
    args.bundle = args.bundle.resolve()
    args.jobs_dir = args.jobs_dir.resolve()
    if args.jobs_dir.is_relative_to(args.benchcad):
        p.error("Store private job artifacts outside the official checkout")
    if args.execute_paid and not os.environ.get(credential, "").strip():
        p.error(f"--execute-paid requires {credential}")
    if not args.bundle.is_file():
        p.error("Missing --bundle file")
    try:
        with tarfile.open(args.bundle, "r:gz") as archive:
            manifest = archive.next()
            if (
                not manifest
                or manifest.name != "version.json"
                or not manifest.isfile()
                or manifest.size > 4096
            ):
                p.error("Missing Hotend bundle manifest")
            info = json.load(archive.extractfile(manifest))
            if not isinstance(info, dict) or not all(
                info.get(k) for k in ("version", "commit", "source")
            ):
                p.error("Invalid Hotend bundle manifest")
            if args.execute_paid:
                required = {
                    "benchcad",
                    "hotend-sandbox",
                    "worker.py",
                    "artifacts.py",
                    "python/bin/python",
                }
                if not required.issubset(archive.getnames()):
                    p.error("Incomplete Hotend bundle")
    except (OSError, ValueError, tarfile.TarError):
        p.error("Expected a Hotend bundle from bundle.sh")
    return args


def main():
    args = parse_args()
    os.environ.update(HARBOR_TELEMETRY="0", LITELLM_LOCAL_MODEL_COST_MAP="True")
    check_checkout(args.benchcad)
    tag = subprocess.check_output(
        ["git", "-C", args.benchcad, "rev-parse", "v2.1^{commit}"], text=True
    ).strip()
    if tag != REVISION:
        raise SystemExit("Expected the pinned BenchCAD v2.1 tag")

    # Upstream deletes its build directory and prunes /work in the job. Never
    # point either operation at a previous run, even if a cache is configured.
    job = args.jobs_dir / args.job_name
    cache = args.jobs_dir / f"{args.job_name}.build"
    if any(p.exists() or p.is_symlink() for p in (job, cache)):
        raise SystemExit("Choose a fresh job name")
    if args.execute_paid:
        if (
            subprocess.check_output(["harbor", "--version"], text=True).strip()
            != "0.20.0"
        ):
            raise SystemExit("BenchCAD requires Harbor 0.20.0 for this launcher")
        os.umask(0o077)
        cache.mkdir(mode=0o700, parents=True)
        # Host /tmp is not shared by Docker's Snap build on Ubuntu.
        (cache / "tmp").mkdir()
        os.environ["TMPDIR"] = str(cache / "tmp")
    else:
        print("Dry run only. No downloads, model requests, builds or cleanup.")
        for key in AGENT["keys"].values():
            os.environ.pop(key, None)
        os.environ.pop("HF_TOKEN", None)

    for key in (
        "BENCHCAD_HARBOR",
        "BENCHCAD_DATA",
        "OPENAI_BASE_URL",
        "GOOGLE_GEMINI_BASE_URL",
    ):
        os.environ.pop(key, None)
    os.environ.update(
        BENCHCAD_CACHE=str(cache),
        BENCHCAD_DATA=str(cache / "core-data"),
        HOTEND_BENCHCAD_BUNDLE=str(args.bundle),
        PYTHONPATH=str(Path(__file__).resolve().parent),
    )
    # Register just the agent. Upstream owns the budget, meter routing, Harbor
    # invocation, task isolation, scoring, audit records and data cleanup.
    launcher = args.benchcad / "own_agent" / "benchcad.py"
    official = runpy.run_path(str(launcher))
    official["AGENTS"]["hotend"] = AGENT
    sys.argv = [
        str(launcher),
        "run",
        "--agent",
        "hotend",
        "--model",
        args.model,
        "--jobs-dir",
        str(args.jobs_dir),
        "--job-name",
        args.job_name,
        "--n-concurrent",
        str(args.n_concurrent),
    ]
    if args.effort:
        sys.argv += ["--effort", args.effort]
    if not args.execute_paid:
        sys.argv.append("--dry-run")
    official["main"]()
    if args.execute_paid:
        check_report(job)


def check_report(job):
    """A successful exit alone does not mean the publisher can use this run."""
    summary = json.loads((job / "summary.json").read_text())
    rows = [json.loads(s) for s in (job / "results.jsonl").read_text().splitlines()]
    if (
        len(summary) != 1
        or summary[0]["label"] != "CORE"
        or len(rows) != 100
        or len({r["case"] for r in rows}) != 100
        or len({r["agent_version"] for r in rows}) != 1
        or any(
            not r["reportable"] or r["agent"] != "hotend" or r["exception"]
            for r in rows
        )
    ):
        raise SystemExit(
            "Inspect the run before reporting. Keep all original records, including failures."
        )
    print(
        "Core completed. Inspect summary.json and results.jsonl privately before reporting."
    )


if __name__ == "__main__":
    main()
