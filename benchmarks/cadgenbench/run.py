"""Prepare all public CADGenBench inputs, or use Hotend to make local candidates."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

from case import held_for_checks, review_disabled
from inputs import packet
from pack import DATA_REVISION, fixtures, preflight

HERE = Path(__file__).resolve().parent
FILES_SHA256 = "271b03b9082ac1eade966cf734b111c9f230a7b1b7d81c672ae1c0710a85015b"
METER_SHA256 = "28b90d2282c5179802498203e311305f3f2f40423d88cb389f767a4679cfc6ad"


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write(path, data):
    with path.open("x") as f:
        json.dump(data, f, indent=2, allow_nan=False)


def prepare(data, dest, model, effort, provider="openai", native=False):
    from PIL import Image

    digest = hashlib.sha256()
    for path in sorted(data.glob("[0-9]*/**/*")):
        if path.is_symlink():
            raise ValueError("Linked input")
        if path.is_file():
            digest.update(f"{path.relative_to(data)}:{sha(path)}\n".encode())
    if digest.hexdigest() != FILES_SHA256:
        raise ValueError(f"Expected unmodified CADGenBench inputs at {DATA_REVISION}")
    tasks = fixtures(data)
    n_images = 0
    for name in tasks:
        item = packet(data / name)
        case = dest / name
        case.mkdir(parents=True)
        images = []
        for i, path in enumerate(item["images"]):
            with Image.open(path) as im:
                if im.width * im.height > 40_000_000:
                    raise ValueError("Image too large for Hotend")
                im.verify()
            filename = f"image-{i}.png"
            shutil.copyfile(path, case / filename)
            images.append(f"/input/{filename}")
        if not 1 <= len(images) <= 4 or item["task_type"] != tasks[name]:
            raise ValueError("Invalid packet")
        extra = {"provider": "google"} if provider == "gemini" else {}
        # Only valid bodies may become an editable seed. For malformed solids
        # keep the same complete edit request, measurements and views as the
        # earlier control. Do not repair inputs or drop these cases.
        if native and tasks[name] == "editing" and item["valid_source"]:
            shutil.copyfile(data / name / "input.step", case / "source.step")
            extra["source_step"] = True
        write(
            case / "request.json",
            {
                **extra,
                "model": model,
                "effort": effort,
                "prompt": item["prompt"],
                "images": images,
            },
        )
        n_images += len(images)
    return tasks, n_images


def image(repo, bundle, out):
    # Reuse a clean public sandbox image with no research data. Only the meter
    # source is imported. This is a Hotend run, never a BenchCAD score.
    meter = repo / "own_agent/template/environment/meter/meter.py"
    if (
        sha(meter) != METER_SHA256
        or subprocess.check_output(
            ["git", "-C", repo, "rev-parse", "HEAD"], text=True
        ).strip()
        != "b3e96f65c015d5d83e5163eaf0bfa15197a6db2b"
        or subprocess.check_output(
            ["git", "-C", repo, "status", "--porcelain", "--", "sandbox"]
        )
    ):
        raise ValueError("Expected clean pinned v2.1 sandbox and meter")

    def build(folder, *extra):
        return (
            subprocess.check_output(
                ["docker", "build", "-q", *extra, folder], text=True
            )
            .strip()
            .splitlines()[-1]
        )

    base = build(repo / "sandbox", "-t", "hotend-cadgen-sandbox:b3e96f65")
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        context = Path(tmp)
        for f in (
            HERE / "Dockerfile",
            HERE / "case.py",
            meter,
            HERE.parent / "benchcad/stub/stub_api.py",
        ):
            shutil.copy(f, context)
        shutil.copyfile(bundle, context / "bundle.tar.gz")
        return build(
            context,
            "--build-arg",
            "BASE=hotend-cadgen-sandbox:b3e96f65",
            "--label",
            "hotend.base=" + base,
        )


CASE_CPUS = 2
CASE_GIB = 8


def parallelism(requested, cpus, available_bytes):
    """Leave a core and 2 GiB for the desktop and the Docker daemon."""
    by_cpu = (cpus - 1) // CASE_CPUS
    by_ram = ((available_bytes >> 30) - 2) // CASE_GIB
    return max(1, min(requested, by_cpu, by_ram))


def worker_count(requested):
    if requested == 1:
        return 1
    # The daemon can run in a smaller VM than this client. Use both bounds.
    try:
        info = subprocess.check_output(
            ["docker", "info", "--format", "{{.NCPU}} {{.MemTotal}}"],
            text=True, timeout=15,
        )
        cpus, memory = map(int, info.split())
        if hasattr(os, "sched_getaffinity"):
            cpus = min(cpus, len(os.sched_getaffinity(0)))
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemAvailable:"):
                memory = min(memory, int(line.split()[1]) * 1024)
                break
    except (ValueError, OSError, IndexError, subprocess.SubprocessError):
        return 1
    return parallelism(requested, cpus, memory)


def run_case(image_id, out, name, live, provider="openai"):
    result = out / "run" / name
    result.mkdir()
    command = [
        "docker",
        "run",
        "--rm",
        "-i",
        f"--cpus={CASE_CPUS}",
        f"--memory={CASE_GIB}g",
        "--pids-limit=512",
        "--network",
        "bridge" if live else "none",
        "--add-host",
        "meter:127.0.0.1",
        "--user",
        f"{os.getuid()}:{os.getgid()}",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "-v",
        f"{out}/inputs/{name}:/input:ro",
        "-v",
        f"{result}:/result",
        image_id,
        "live" if live else "stub",
    ]
    key = os.environ[provider.upper() + "_API_KEY"].encode() if live else b""
    with (result / "process.log").open("xb") as log:
        subprocess.run(
            command, input=key, stdout=log, stderr=subprocess.STDOUT, check=True
        )

    # Only a clean container exit can complete a trial. Missing models remain
    # in the denominator even when there is no STEP to hash.
    step = result / "output.step"
    write(
        result / "completed.json",
        {
            "mode": "live" if live else "stub",
            "step_sha256": sha(step) if step.is_file() else None,
        },
    )


def dispatch(selected, concurrency, image_id, out, live, provider="openai"):
    # A provider failure or interruption should leave unstarted trials alone.
    names = iter(selected)
    with ThreadPoolExecutor(concurrency) as pool:
        pending = set()
        while True:
            while len(pending) < concurrency:
                name = next(names, None)
                if name is None:
                    break
                pending.add(pool.submit(run_case, image_id, out, name, live, provider))
            if not pending:
                return
            done, pending = wait(pending, return_when=FIRST_COMPLETED)
            for trial in done:
                trial.result()


def coverage(out, selected, report):
    """Audit the actual delivery, including calls from automatic review."""
    run = out / "run"
    mode = report["mode"]
    totals = Counter(
        completed=0,
        attachments=0,
        requests=0,
        reviewed=0,
        reviews=0,
        partial_face_lists=0,
    )
    for name in selected:
        folder = run / name
        request = json.loads((out / "inputs" / name / "request.json").read_text())
        receipt = json.loads((folder / "completed.json").read_text())
        result = json.loads((folder / "result.json").read_text())
        meter = json.loads((folder / "meter/usage.json").read_text())
        review = (result.get("review") or {}).get("summary", {})
        if (
            receipt
            != {"mode": mode, "step_sha256": report["samples"][name].get("sha256")}
            or result["attachments"] != len(request["images"])
            or meter["usage_unread"]
            or not meter["generation_requests"]
        ):
            raise ValueError(f"Incomplete or inconsistent trial: {name}")
        if request.get("source_step"):
            if result.get("initial_version") != 1 or (
                receipt["step_sha256"] and (result["version"] or 0) <= 1
            ):
                raise ValueError(f"Unedited starting version submitted: {name}")
            totals["native_imports"] += 1
        held = held_for_checks(result, request.get("source_step"))
        if mode == "stub":
            calls = [
                json.loads(line)
                for line in (folder / "stub/requests.jsonl").read_text().splitlines()
            ]
            if (
                meter["upstreams"][
                    "gemini" if request.get("provider") == "google" else "openai"
                ]
                != "http://127.0.0.1:8000"
                or meter["blocked"]
                or meter["refused"]
                or len(calls) != meter["generation_requests"]
                or sum(c["output_tokens"] for c in calls) != meter["output_tokens"]
                or calls[0]["images"] != len(request["images"])
                or any(c["role"] != "designer" for c in calls)
                or not review_disabled(result)
                or (
                    request["effort"]
                    and any(c["effort"] != request["effort"] for c in calls)
                )
            ):
                raise ValueError(f"Inconsistent scripted requests: {name}")
        totals.update(
            completed=1,
            native_review_held_for_checks=int(held),
            attachments=result["attachments"],
            requests=meter["generation_requests"],
            reviews=review.get("reviews", 0),
            reviewed=int(bool(review.get("reviews"))),
            partial_face_lists=int("Smaller faces omitted: " in request["prompt"]),
        )
    return dict(totals)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for option in ("data", "out"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--benchcad", type=Path)
    parser.add_argument("--bundle", type=Path)
    parser.add_argument("--provider", choices=("openai", "gemini"), default="openai")
    parser.add_argument("--model", help="Bare provider model ID, required for paid use")
    parser.add_argument(
        "--source-mode",
        choices=("native", "measurements"),
        default="native",
        help="Give the editor the original solid, or use the earlier measurements-only control",
    )
    parser.add_argument("--effort", choices=("low", "medium", "high", "xhigh", "max"))
    parser.add_argument("--n-concurrent", type=int, choices=range(1, 9), default=1)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--simulate", action="store_true", help="Local scripted provider, all inputs"
    )
    mode.add_argument(
        "--smoke", action="store_true", help="One local scripted trial per task family"
    )
    mode.add_argument(
        "--execute-paid", action="store_true", help="Live provider, all 81 inputs"
    )
    args = parser.parse_args()
    live = args.execute_paid
    if args.provider == "gemini" and args.effort:
        parser.error("Omit --effort to preserve Hotend's Gemini thinking settings")
    key_var = args.provider.upper() + "_API_KEY"
    if live and (
        not args.model
        or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", args.model)
        or not os.getenv(key_var, "").strip()
    ):
        parser.error(f"Specify a model ID and set {key_var} locally")
    active = live or args.simulate or args.smoke
    if active and not (args.bundle and args.bundle.is_file() and args.benchcad):
        parser.error("Execution requires --bundle and --benchcad")
    native = args.source_mode == "native"
    if active and native:
        with tarfile.open(args.bundle, "r:gz") as bundle:
            if (
                json.load(bundle.extractfile("version.json")).get("source_step")
                is not True
            ):
                parser.error(
                    "Native edits need a STEP-capable bundle. Use --source-mode measurements for a control."
                )
    out = args.out.resolve()
    if out.exists() or out.is_relative_to(args.data.resolve()):
        parser.error("Choose a new private output path outside the data folder")
    os.umask(0o077)
    out.mkdir(parents=True)
    model = (
        args.model
        if live
        else ("gemini-4-neon" if args.provider == "gemini" else "gpt-6")
    )
    tasks, n_images = prepare(
        args.data.resolve(), out / "inputs", model, args.effort, args.provider, native
    )
    info = {
        "dataset": DATA_REVISION,
        "provider": args.provider,
        "source_mode": args.source_mode,
        "files_sha256": FILES_SHA256,
        "prepared": len(tasks),
        "images": n_images,
        "native_inputs": sum(1 for _ in (out / "inputs").glob("*/source.step")),
        "measurement_fallbacks": sum(
            1
            for name, kind in tasks.items()
            if native
            and kind == "editing"
            and not (out / "inputs" / name / "source.step").is_file()
        ),
        "tasks": dict(Counter(tasks.values())),
    }
    write(out / "inputs.json", info)
    print(json.dumps(info), flush=True)
    if not active:
        return
    selected = list(tasks)
    if args.smoke:
        selected = [
            next(k for k, v in tasks.items() if v == kind)
            for kind in sorted(set(tasks.values()))
        ]
    (out / "run").mkdir()
    image_id = image(args.benchcad.resolve(), args.bundle.resolve(), out)
    workers = worker_count(args.n_concurrent)
    print(f"Running up to {workers} cases at once (requested {args.n_concurrent})", flush=True)
    write(
        out / "run/run.json",
        dict(
            info,
            mode="live" if live else "stub",
            model=model,
            effort=args.effort,
            attempts=len(selected),
            requested_workers=args.n_concurrent,
            workers=workers,
            bundle_sha256=sha(args.bundle),
            image=image_id,
        ),
    )
    dispatch(selected, workers, image_id, out, live, args.provider)
    report = preflight(out / "run", tasks)
    report["coverage"] = coverage(out, selected, report)
    write(out / "preflight.json", report)
    print(
        f"{len(selected)} attempted, {report['n_valid']} STEP files valid. No server score."
    )
    if not live and report["n_valid"] != len(selected):
        raise SystemExit("A simulated candidate failed validation")


if __name__ == "__main__":
    main()
