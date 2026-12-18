"""Paired slices on the complete original OpenGCode v1.0.0 source set."""

import argparse
import csv
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

import numpy as np

from hotend_engine.reference_io import read_reference_file
from hotend_engine.plate3mf import Piece, write_plate

SOURCE_MANIFEST = "dba92075d07af9845407b5f6c9d95840d91d7fd981757e5867479f39174809ca"
ARMS = ["stock", "centered", "pose", "planned"]


def run(driver, folder, arm, vertices, facts=None):
    request = dict(
        arm=arm,
        min=vertices.min(axis=0).tolist(),
        max=vertices.max(axis=0).tolist(),
        facts=facts,
    )
    (folder / "request.json").write_text(json.dumps(request, allow_nan=False))
    p = subprocess.run(
        [driver],
        cwd=folder,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=900,
    )
    (folder / "run.log").write_text(p.stderr)
    if p.returncode:
        raise RuntimeError(f"{folder}: {p.stderr[-500:]}")
    result = json.loads(p.stdout)
    if result["status"] == "sliced":
        sliced = result["slice"]
        output = folder / sliced["output"]
        with output.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != sliced["sha256"]:
                raise ValueError("slice digest mismatch")
        report = json.loads((folder / "profiles/flatten-report.json").read_text())
        keys = [a["key"] for i in report["items"] for a in i["applied"]]
        if arm != "planned" and keys != ["curr_bed_type"]:
            raise ValueError(f"Nonstock settings {keys}")
        result["profiles"] = {i["role"]: i["name"] for i in report["items"]}
        result["overrides"] = keys
    (folder / "measured.json").write_text(json.dumps(result, indent=2) + "\n")
    print(
        folder.parent.name,
        arm,
        result["status"],
        result.get("code", ""),
        result.get("slice", {}).get("time_s"),
        flush=True,
    )


def evaluate(args, row):
    model = row["model_id"]
    source = (args.corpus / row["local_file"]).resolve()
    if (
        source.parent != args.corpus.resolve() / "source-models"
        or not model.isidentifier()
    ):
        raise ValueError("invalid input path")
    ref = read_reference_file(source)
    if ref.sha256 != row["sha256"]:
        raise ValueError(f"{model}: source digest mismatch")
    part = ref.objects[0].geometry()[0]
    folder = args.out / model
    folder.mkdir(parents=True, exist_ok=True)
    if "stock" in args.arms:
        target = folder / "stock"
        target.mkdir()
        shutil.copyfile(source, target / "model.stl")
        run(args.driver, target, "stock", part.vertices)
    if "centered" in args.arms:
        target = folder / "centered"
        target.mkdir()
        size = np.ptp(part.vertices, axis=0)
        points = (
            part.vertices - part.vertices.min(axis=0) + np.r_[(256 - size[:2]) / 2, 0.0]
        )
        if np.any(size > [256, 256, 260]):
            (target / "measured.json").write_text(
                json.dumps(dict(status="blocked", reason="placement_exceeds_reach"))
            )
        else:
            write_plate([Piece("model", points, part.triangles)], target / "plate.3mf")
            run(args.driver, target, "centered", points)
    if set(args.arms) & {"pose", "planned"}:
        oriented(args, folder, part, ref.notes)


def oriented(args, folder, part, notes):
    from orient import LIMIT, place

    vertices, info = place(part)
    info["reader_notes"] = notes
    plate = folder / "plate.3mf"
    if plate.exists():
        previous = json.loads((folder / "orientation.json").read_text())
        if previous != info or previous.get("fits") is not True:
            raise ValueError("inconsistent placement across arms")
    else:
        (folder / "orientation.json").write_text(json.dumps(info, indent=2) + "\n")
        if info["fits"]:
            write_plate([Piece("model", vertices, part.triangles)], plate)
    for arm in ("pose", "planned"):
        if arm not in args.arms:
            continue
        target = folder / arm
        target.mkdir()
        if not info["fits"]:
            (target / "measured.json").write_text(
                json.dumps(dict(status="blocked", reason="placement_exceeds_reach"))
            )
            print(folder.name, arm, "does not fit", flush=True)
            continue
        shutil.copyfile(plate, target / "plate.3mf")
        facts = None
        if arm == "planned":
            from mesh_facts import plate_facts

            facts = plate_facts(vertices, part.triangles, info["measures"], LIMIT)
        run(args.driver, target, arm, vertices, facts)
        if arm == "planned" and args.compare:
            choose(args.driver, folder, part, info)


def trial_pose(part, info, up):
    """Rigidly center one additional pose and remeasure its actual bed footprint."""
    from hotend_engine.prepare import overhang_threshold, rotation_to_up
    from orient import LIMIT, REACH, MARGIN, Surface

    if up == [0, 0, 1]:
        arm, points, measures = "original", part.vertices, info["as_received"]
    else:
        axis = np.asarray(up, dtype=float)
        rotation = rotation_to_up(axis)
        if (
            not np.allclose(rotation.T @ rotation, np.eye(3), atol=1e-10)
            or abs(np.linalg.det(rotation) - 1) > 1e-10
        ):
            raise ValueError("trial placement is not rigid")
        arm, points = "candidate", part.vertices @ rotation.T
        measures = Surface(part).measure(axis, overhang_threshold(LIMIT))
    size = np.ptp(points, axis=0)
    if np.any(size > np.asarray(REACH) - [2 * MARGIN, 2 * MARGIN, 0]):
        return None
    placed = (
        points - points.min(axis=0) + np.r_[(np.asarray(REACH[:2]) - size[:2]) / 2, 0.0]
    )
    return arm, placed, measures


def choose(driver, folder, part, info):
    """A rejected or unmeasured alternate never wins."""
    from mesh_facts import plate_facts
    from orient import LIMIT

    up = json.loads(
        subprocess.check_output([driver, "--trial"], cwd=folder, timeout=30)
    )
    if up is None:
        return
    trial = trial_pose(part, info, up)
    if trial is None:
        return
    arm, points, measures = trial
    target = folder / arm
    target.mkdir()
    write_plate([Piece("model", points, part.triangles)], target / "plate.3mf")
    facts = plate_facts(points, part.triangles, measures, LIMIT)
    run(driver, target, "planned", points, facts)
    decision = json.loads(
        subprocess.check_output([driver, "--choose"], cwd=folder, timeout=30)
    )
    if decision["trial"] != arm or decision["up"] != up:
        raise ValueError("inconsistent trial selection")
    (folder / "selection.json").write_text(json.dumps(decision, allow_nan=False) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("driver", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--arms", nargs="+", choices=ARMS, default=ARMS)
    parser.add_argument(
        "--compare",
        action="store_true",
        help="also slice the product-selected alternative if eligible",
    )
    parser.add_argument("--jobs", type=int, default=2)
    args = parser.parse_args()
    args.driver = args.driver.resolve(strict=True)
    manifest = args.corpus / "source-models.csv"
    if hashlib.sha256(manifest.read_bytes()).hexdigest() != SOURCE_MANIFEST:
        raise ValueError("expected OpenGCode v1.0.0 source manifest")
    with manifest.open(encoding="utf-8-sig") as f:
        rows = list(csv.DictReader(f))
    if len(rows) != 20 or len({r["model_id"] for r in rows}) != 20:
        raise ValueError("expected all 20 unique inputs")
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        tasks = [pool.submit(evaluate, args, row) for row in rows]
        errors = []
        for task in tasks:
            try:
                task.result()
            except Exception as e:
                errors.append(e)
                print(repr(e), flush=True)
        if errors:
            raise RuntimeError(f"{len(errors)} benchmark errors") from errors[0]


if __name__ == "__main__":
    main()
