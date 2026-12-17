"""Offline CADGenBench preflight and optional archive creation. Never uploads.

RUN/run.json identifies the mode ("stub" or "live"). Only output.step or
output.stp in each RUN/<fixture> can enter an archive. Logs, prompts, source
models and the preflight report stay local. Only the Space can score results.
"""

import argparse
import hashlib
import json
import re
import tempfile
import zipfile
from collections import Counter
from pathlib import Path

# Digest of the sorted public fixture names and description.yaml files at
# HuggingAI4Engineering/cadgenbench-data, independent of solution geometry.
DATA_REVISION = "f76f965585817c621d6ea0d150d745adf670e66e"
DESCRIPTIONS_SHA256 = "71a29cc9b68204c97a1772e052ad6b7378415fff7df2f7e2eb8db12711ddccd5"
META_KEYS = {
    "submitter_name",
    "submission_name",
    "agent_url",
    "notes",
    "agree_to_publish",
}


def _unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError("Duplicate JSON keys")
    return dict(pairs)


def _read(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected a regular file at {path}")
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique)
    if not isinstance(data, dict):
        raise TypeError(f"Expected a JSON object at {path}")
    return data


def metadata(path):
    meta = _read(path)
    if set(meta) != META_KEYS:
        raise ValueError(
            f"meta.json must contain only these fields: {sorted(META_KEYS)}"
        )
    for field in ("submitter_name", "submission_name"):
        if not isinstance(meta[field], str) or not meta[field].strip():
            raise ValueError(f"Expected a non-empty {field}")
    for field in ("agent_url", "notes"):
        if meta[field] is not None and not isinstance(meta[field], str):
            raise ValueError(f"Expected text or null for {field}")
    if type(meta["agree_to_publish"]) is not bool:
        raise ValueError("agree_to_publish must be an explicit boolean")
    if meta["notes"] is not None:
        meta["notes"] = re.sub(r"[\r\n\t]+", " ", meta["notes"]).strip()
        if len(meta["notes"]) > 500:
            raise ValueError("notes exceeds 500 characters")
    return meta


def fixtures(data):
    from inputs import describe

    digest = hashlib.sha256()
    tasks = {}
    for path in sorted(data.glob("[0-9]*/description.yaml")):
        folder = path.parent
        if not folder.name.isdecimal() or folder.is_symlink() or path.is_symlink():
            raise ValueError("Unsafe fixture path")
        digest.update(folder.name.encode() + b"\0" + path.read_bytes() + b"\0")
        tasks[folder.name] = describe(folder)[0]
    if len(tasks) != 81 or digest.hexdigest() != DESCRIPTIONS_SHA256:
        raise ValueError(f"Expected the 81 CADGenBench fixtures at {DATA_REVISION}")
    return tasks


def _candidate(folder):
    if folder.is_symlink() or (folder.exists() and not folder.is_dir()):
        raise ValueError(f"Unsafe fixture directory {folder}")
    paths = []
    for name in ("output.step", "output.stp"):
        path = folder / name
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise ValueError(f"Unsafe candidate {path}")
        if path.is_file():
            paths.append(path)
    if len(paths) > 1:
        raise ValueError(f"Ambiguous STEP candidates in {folder}")
    return paths[0] if paths else None


def validate_step(path):
    # Same API as cadgenbench-data/sanity_check_submission.py. Missing deps
    # and incompatible CAD kernels must fail the check, not become zeroes.
    from cadgenbench.common.validity import analyze_step

    if not path.stat().st_size:
        return {"status": "invalid", "errors": ["Empty STEP file"]}
    try:
        analysis = analyze_step(path)
    except (RuntimeError, ValueError, AssertionError) as exc:
        # build123d may expose a null shape as an assertion on shape.wrapped.
        return {"status": "invalid", "errors": [str(exc) or "Unreadable STEP geometry"]}
    val = analysis.validation
    return {
        "status": "valid" if val.is_valid else "invalid",
        "watertight": bool(val.is_watertight),
        "solids": analysis.measurements.solid_count,
        "faces": analysis.measurements.face_count,
        "errors": list(val.topology_errors),
    }


def preflight(run, tasks):
    mode = _read(run / "run.json").get("mode")
    if mode not in ("stub", "live"):
        raise ValueError("run.json needs mode stub or live")
    extra = {p.name for p in run.iterdir() if p.name.isdecimal()} - tasks.keys()
    if extra:
        raise ValueError(f"Unexpected fixture IDs: {sorted(extra)}")
    samples = {}
    for name, kind in tasks.items():
        folder = run / name
        candidate = _candidate(folder)
        row = {"task_type": kind, "attempted": folder.is_dir(), "status": "missing"}
        if candidate:
            with candidate.open("rb") as step:
                digest = hashlib.file_digest(step, "sha256").hexdigest()
            row.update(file=candidate.name, sha256=digest)
            row.update(validate_step(candidate))
        samples[name] = row
    counts = Counter(row["status"] for row in samples.values())
    return {
        "dataset_revision": DATA_REVISION,
        "mode": mode,
        "check": "validity_only",
        "n_samples": len(samples),
        "n_valid": counts["valid"],
        "n_invalid": counts["invalid"],
        "n_missing": counts["missing"],
        "n_distinct": len({r["sha256"] for r in samples.values() if "sha256" in r}),
        "samples": samples,
    }


def _live_evidence(folder, expected_sha256, provider):
    # The simulation also runs the full engine and writes a real STEP.
    # Require the meter's independent record before publishing those bytes.
    meter = folder / "meter"
    if (folder / "stub").exists() or meter.is_symlink():
        raise ValueError(f"Simulated or untrusted case: {folder.name}")
    # A failed container can leave a plausible STEP or an empty folder.
    # The host seals both successful outcomes only after the runner exits.
    completion = _read(folder / "completed.json")
    if completion != {"mode": "live", "step_sha256": expected_sha256}:
        raise ValueError(f"Missing or mismatched live completion: {folder.name}")
    usage = _read(meter / "usage.json")
    calls = usage.get("generation_requests")
    upstreams = usage.get("upstreams")
    if (
        not isinstance(upstreams, dict)
        or upstreams.get(provider)
        != {
            "gemini": "https://generativelanguage.googleapis.com",
            "openai": "https://api.openai.com",
        }[provider]
        or type(calls) is not int
        or calls < 1
        or usage.get("usage_unread") != 0
    ):
        raise ValueError(f"No live Hotend usage evidence: {folder.name}")


def package(run, report, meta_path, out):
    info = _read(run / "run.json")
    provider = info.get("provider", "openai")
    if (
        provider not in {"openai", "gemini"}
        or report["mode"] != "live"
        or info.get("mode") != "live"
    ):
        raise ValueError("Simulated runs are for offline validation only")
    if len(report["samples"]) != 81 or not all(
        row["attempted"] for row in report["samples"].values()
    ):
        raise ValueError(
            "Every fixture needs a run directory, even for a missing output"
        )
    if report["n_distinct"] < 2:
        raise ValueError(
            "No distinct candidates. Refusing a repeated calibration output"
        )
    meta = metadata(meta_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        archive = Path(tmp) / "submission.zip"
        with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as z:
            z.writestr("meta.json", json.dumps(meta, indent=2) + "\n")
            for name, row in report["samples"].items():
                # Preserve failed attempts in the denominator as empty folders.
                z.writestr(name + "/", b"")
                candidate = _candidate(run / name)
                _live_evidence(run / name, row.get("sha256"), provider)
                if candidate is None and row["status"] == "missing":
                    continue
                if candidate is None or candidate.name != row.get("file"):
                    raise ValueError(f"Candidate changed after validation: {name}")
                digest = hashlib.sha256()
                with (
                    candidate.open("rb") as src,
                    z.open(f"{name}/{candidate.name}", "w") as dst,
                ):
                    while chunk := src.read(1024 * 1024):
                        digest.update(chunk)
                        dst.write(chunk)
                if digest.hexdigest() != row["sha256"]:
                    raise ValueError(f"Candidate changed after validation: {name}")
        out.hardlink_to(archive)
    return meta["agree_to_publish"]


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--data", required=True, type=Path)
    cli.add_argument("--run", required=True, type=Path)
    cli.add_argument("--report", required=True, type=Path)
    cli.add_argument("--meta", type=Path, help="Explicit local submission metadata")
    cli.add_argument("--out", type=Path, help="New local submission.zip path")
    args = cli.parse_args()
    if bool(args.meta) != bool(args.out):
        cli.error("Provide --meta and --out together")
    try:
        report = preflight(args.run, fixtures(args.data))
        args.report.parent.mkdir(parents=True, exist_ok=True)
        with args.report.open("x", encoding="utf-8") as out:
            out.write(json.dumps(report, indent=2) + "\n")
        print(
            f"{report['mode']} validity only: {report['n_valid']} valid, "
            f"{report['n_invalid']} invalid, {report['n_missing']} missing. No CAD score."
        )
        if args.out:
            consent = package(args.run, report, args.meta, args.out)
            print(
                "Local archive created."
                if consent
                else "Draft archive only. Consent is false."
            )
    except (ValueError, TypeError, OSError, ImportError) as exc:
        cli.error(str(exc))
    return int(bool(report["n_invalid"] or report["n_missing"]))


if __name__ == "__main__":
    raise SystemExit(main())
