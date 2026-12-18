"""Recheck actual slice placements and publish only the metrics and numeric poses."""

import argparse
import hashlib
import json
import re
from pathlib import Path

from pilot import verify
from run import BASE, CASES, MATERIAL, OVERSIZE

REVISION = "a2bca91102149aaa2b92155071cc3733e18ead04"
TASKS = "aebab74ca9a1341d04d483da6e36bff5393d2e292b54ff0ae54f53c9e852949f"


def submission(row):
    result = {"task_id": row["case"], "status": "blocked"}
    if row["outcome"] == "sliced":
        m = row["transform"]
        assert len(m) == 12
        result.update(
            status="placed",
            rotation=[m[i : i + 3] for i in (0, 4, 8)],
            translation_mm=m[3::4],
        )
    return result


def evaluate(path, destination, pilot):
    rows = json.loads(path.read_text())
    assert [r["case"] for r in rows] == list(CASES)
    for row in rows:
        assert row["outcome"] in {"blocked", "layout_blocked", "sliced"}
        assert row["expected"] == ("block" if row["case"] in OVERSIZE else "slice")
    destination.write_text("".join(json.dumps(submission(r)) + "\n" for r in rows))
    score = verify.grade(pilot, destination)
    details = []
    for r in rows:
        status = score["results"][r["case"]]
        evidence = r.get("toolpath")
        item = {"task_id": r["case"], "outcome": r["outcome"], "geometry": status}
        if r["outcome"] == "sliced":
            item.update(
                layers=r["layers"],
                estimated_seconds=r["time_s"],
                plate_rotation_degrees=r["spin_deg"] or 0,
            )
        if evidence:
            item["path_assessment"] = {
                k: [round(v, 4) for v in value]
                if isinstance(value, list)
                else round(value, 4)
                if isinstance(value, float)
                else value
                for k, value in evidence.items()
            }
            item["advisories"] = r["notices"]
        details.append(item)
    return {
        "poses": destination.name,
        "sha256": hashlib.sha256(destination.read_bytes()).hexdigest(),
        "passed": score["passed"],
        "sliced": sum(
            r["outcome"] == "sliced" and r["case"] not in OVERSIZE for r in rows
        ),
        "correct_blocks": sum(
            score["results"][name] == "pass" and row["outcome"] == "blocked"
            for row in rows
            if (name := row["case"]) in OVERSIZE
        ),
        "cases": details,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pilot", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("commit")
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    assert re.fullmatch("[0-9a-f]{40}", args.commit)
    assert (
        hashlib.sha256((args.pilot / "tasks.jsonl").read_bytes()).hexdigest() == TASKS
    )
    assert (args.pilot / "verify.py").read_bytes() == Path(verify.__file__).read_bytes()
    args.destination.mkdir(parents=True, exist_ok=True)
    report = {
        "date": "2026-12-17",
        "dataset": "Avkov/FDM-Placement-12",
        "revision": REVISION,
        "tasks_sha256": TASKS,
        "physical_prints": 0,
        "official_submission": False,
        "scope": "Public regression pilot. Scores include one already-rotated control, related shapes and two impossible parts.",
        "method": "One build and slice per task. Submit the actual plate transform for a verified slice and blocked otherwise. No manual retries or rescaling.",
        "printer": "bambu-x2d",
        "plate": "textured-pei",
        "material": MATERIAL,
        "slicer": "Bambu Studio 02.09.01.70",
        "release_payload_sha256": BASE,
        "builds": [],
    }
    for label, commit, source in [
        ("0.1.4", "218468c90d8da2a797f20a5352f17688017efd0a", args.baseline),
        ("development", args.commit, args.candidate),
    ]:
        results = evaluate(
            source, args.destination / f"poses-{label}.jsonl", args.pilot
        )
        report["builds"].append({"label": label, "commit": commit, **results})
        print(
            label, results["passed"], "of 12 points,", results["sliced"], "of 10 sliced"
        )
    (args.destination / "manufacturing-2026-12-17.json").write_text(
        json.dumps(report, indent=2) + "\n"
    )


if __name__ == "__main__":
    main()
