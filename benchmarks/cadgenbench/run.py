"""Prepare all public CADGenBench inputs, or use Hotend to make local candidates."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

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


def prepare(data, dest, model, effort):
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
        write(
            case / "request.json",
            {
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


def run_case(image_id, out, name, live):
    result = out / "run" / name
    result.mkdir()
    command = [
        "docker",
        "run",
        "--rm",
        "-i",
        "--cpus=2",
        "--memory=8g",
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
    key = os.environ["OPENAI_API_KEY"].encode() if live else b""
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


def dispatch(selected, concurrency, image_id, out, live):
    # A provider failure or interruption should leave unstarted trials alone.
    names = iter(selected)
    with ThreadPoolExecutor(concurrency) as pool:
        pending = set()
        while True:
            while len(pending) < concurrency:
                name = next(names, None)
                if name is None:
                    break
                pending.add(pool.submit(run_case, image_id, out, name, live))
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
        if mode == "stub":
            calls = [
                json.loads(line)
                for line in (folder / "stub/requests.jsonl").read_text().splitlines()
            ]
            if (
                meter["upstreams"]["openai"] != "http://127.0.0.1:8000"
                or meter["blocked"]
                or meter["refused"]
                or len(calls) != meter["generation_requests"]
                or sum(c["output_tokens"] for c in calls) != meter["output_tokens"]
                or calls[0]["images"] != len(request["images"])
                or sum(c["role"] == "reviewer" for c in calls) != 1
                or review.get("reviews") != 1
                or (
                    request["effort"]
                    and any(c["effort"] != request["effort"] for c in calls)
                )
            ):
                raise ValueError(f"Inconsistent scripted requests: {name}")
        totals.update(
            completed=1,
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
    parser.add_argument("--model", help="OpenAI model ID, required for paid use")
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
    if live and (
        not args.model
        or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", args.model)
        or not os.getenv("OPENAI_API_KEY", "").strip()
    ):
        parser.error("Specify an OpenAI model ID and set OPENAI_API_KEY locally")
    active = live or args.simulate or args.smoke
    if active and not (args.bundle and args.bundle.is_file() and args.benchcad):
        parser.error("Execution requires --bundle and --benchcad")
    out = args.out.resolve()
    if out.exists() or out.is_relative_to(args.data.resolve()):
        parser.error("Choose a new private output path outside the data folder")
    os.umask(0o077)
    out.mkdir(parents=True)
    model = args.model if live else "gpt-6"
    tasks, n_images = prepare(args.data.resolve(), out / "inputs", model, args.effort)
    info = {
        "dataset": DATA_REVISION,
        "files_sha256": FILES_SHA256,
        "prepared": len(tasks),
        "images": n_images,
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
    write(
        out / "run/run.json",
        dict(
            info,
            mode="live" if live else "stub",
            model=model,
            effort=args.effort,
            attempts=len(selected),
            bundle_sha256=sha(args.bundle),
            image=image_id,
        ),
    )
    dispatch(selected, args.n_concurrent, image_id, out, live)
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
