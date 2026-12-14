"""Read only completed Harbor trials. Grade every manifest row in its original order."""

import argparse
import hashlib
import json
import math
import subprocess
import sys
import tempfile
from pathlib import Path

from prepare import REVISION, tasks

KNOWN = {
    "flange_40_24_h20_bolt4",
    "ring_50_30_h12_6_bolt4_pcd40",
    "step_block_60_40_30_4_hole",
    "plate_100x60x12_slot_8_hole",
}
WEIGHTS = {"easy": 1, "medium": 2, "hard": 3, "insane": 4}


def read(path):
    return json.loads(path.read_text())


def checksum(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tier_scores(rows):
    means = {}
    for tier in WEIGHTS:
        scores = [r["overall_score"] or 0.0 for r in rows if r["difficulty"] == tier]
        if not scores:
            raise ValueError("No cases for " + tier)
        means[tier + "_score"] = sum(scores) / len(scores)
    means["benchmark_score"] = sum(
        w * means[k + "_score"] for k, w in WEIGHTS.items()
    ) / sum(WEIGHTS.values())
    return means


def index_trials(job):
    result = {}
    for file in job.glob("*/result.json"):
        trial = read(file)
        name = trial["task_name"].removeprefix("cad-bench/")
        if name in result:
            raise ValueError("Multiple attempts for " + name)
        if trial["agent_info"]["name"] != "hotend":
            raise ValueError(
                "Expected Hotend trial, got " + trial["agent_info"]["name"]
            )
        result[name] = file.parent
    return result


def read_trial(task, folder, submissions):
    name = task["id"]
    meta = read(submissions / name / "metrics.json")
    trial = read(folder / "result.json")
    if (
        meta["instruction_sha256"] != task["sha256"]
        or meta["id"] != name
        or meta["final_sha256"] != checksum(submissions / name / "final.py")
        or trial["agent_result"]["metadata"] != meta
    ):
        raise ValueError("Mismatched agent data for " + name)
    artifact = folder / "artifacts/workspace/final.py"
    if checksum(artifact) != meta["final_sha256"]:
        raise ValueError("Submission changed for " + name)
    verifier = folder / "verifier"
    error = meta.get("error")
    if not (verifier / "reward.json").exists():
        reward = None
        error = "No verifier reward. Counted as zero."
    else:
        reward = read(verifier / "reward.json")
        grading = read(verifier / "grading.json")
        if (
            grading["task_id"] != name
            or reward != trial["verifier_result"]["rewards"]
            or any(grade != grading["metrics"][k] for k, grade in reward.items())
        ):
            raise ValueError("Inconsistent verifier evidence for " + name)
        for field in ("overall_score", "build_success", "task_score"):
            number = reward[field]
            if type(number) not in (int, float) or not 0 <= number <= 1:
                raise ValueError("Invalid " + field + " for " + name)
        if not error and not reward["build_success"]:
            error = "The submission did not build in the verifier."
    rev = meta["review"]
    row = {
        "id": name,
        "difficulty": task["difficulty"],
        "known_development_case": name in KNOWN,
        "final_sha256": meta["final_sha256"],
        "requests": meta["usage"]["calls"],
        "estimated_usd": meta["usage"]["estimated_usd"],
        "reviews": rev.get("reviews", 0),
        "fixes": rev.get("fixes", 0),
        "review_end": rev["end"],
        "hotend_status": meta.get("status"),
        "seconds": meta["seconds"],
    }
    for field in ("overall_score", "task_score", "build_success"):
        row[field] = reward[field] if reward else None
    if meta.get("partial_usage"):
        row["partial_usage"] = meta["partial_usage"]
    if error:
        row["error"] = error
    return row, reward


def score(repo, job, submissions):
    records = tasks(repo)["tasks"]
    index = index_trials(job)
    if set(index) != {item["id"] for item in records}:
        raise ValueError("Require exactly one finished trial per public task")
    rows, rewards = [], []
    for item in records:
        row, reward = read_trial(item, index[item["id"]], submissions)
        rows.append(row)
        rewards.append(reward)
    with tempfile.TemporaryDirectory() as directory:
        source, dest = (
            Path(directory) / "ordered.jsonl",
            Path(directory) / "scores.json",
        )
        source.write_text("".join(json.dumps(r) + "\n" for r in rewards))
        subprocess.run(
            [
                sys.executable,
                "-I",
                repo / "dataset/metric.py",
                "-i",
                source,
                "-o",
                dest,
            ],
            check=True,
        )
        official = read(dest)
    for key, number in tier_scores(rows).items():
        if not math.isclose(number, official[key], abs_tol=1e-10):
            raise ValueError("Metric disagrees with independent cross-check")
    return dict(
        revision=REVISION,
        harbor="0.19.0",
        build123d="0.10.0",
        ocp_gordon="0.1.18",
        cases=rows,
        requests_in_unpriced_cases=sum(
            r["requests"] for r in rows if r["estimated_usd"] is None
        ),
        unmetered_requests=sum(
            r["requests"] - r.get("partial_usage", {}).get("calls", 0)
            for r in rows if r["estimated_usd"] is None
        ),
        requests=sum(r["requests"] for r in rows),
        estimated_usd=round(sum(r["estimated_usd"] or 0 for r in rows), 7),
        excluding_four_development_examples=tier_scores(
            [r for r in rows if r["id"] not in KNOWN]
        ),
        **official,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo", type=Path)
    parser.add_argument("job", type=Path)
    parser.add_argument("submissions", type=Path)
    args = parser.parse_args()
    print(json.dumps(score(args.repo, args.job, args.submissions), indent=2))
