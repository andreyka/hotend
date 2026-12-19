"""Run frozen CAD exercises without a service, model, or network connection."""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import random
import sys
from collections import Counter
from copy import deepcopy
from importlib.metadata import version
from pathlib import Path

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

from briefs import requests
from controls import cases, control
from oracle import inspect


def digest(data):
    return hashlib.sha256(data).hexdigest()


def fingerprints(briefs):
    return {
        "sources": {name: digest((ROOT/name).read_bytes()) for name in
                    ("briefs.py", "controls.py", "oracle.py", "evaluate.py")},
        "briefs": {key: digest(json.dumps(brief, sort_keys=True, separators=(",", ":")).encode())
                   for key, brief in briefs.items()},
    }


def preflight(briefs, index):
    frozen = (ROOT/"freeze.json").read_bytes()
    if fingerprints(briefs) != json.loads(frozen):
        raise SystemExit("Frozen sources or public briefs differ from freeze.json. Evaluation stopped.")
    if len(briefs) != 30 or briefs.keys() != index.keys():
        raise SystemExit("Case index mismatch")
    for key, brief in briefs.items():
        if (set(brief["locks"]) & set(brief["changes"]) or
                not (set(brief["locks"]) | set(brief["changes"])) <= brief["parameters"].keys()):
            raise SystemExit(f"Inconsistent edit in {key}")
    return digest(frozen)


def load_adapter(path):
    path = path.resolve()
    # Local trusted code only. This process is intentionally not a security sandbox.
    sys.path[:0] = [str(path.parent), str(Path.cwd())]
    spec = importlib.util.spec_from_file_location("cad_adapter", path)
    if not spec or not spec.loader:
        raise SystemExit(f"Cannot load adapter {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def baseline(brief):
    result = deepcopy(brief)
    result["text"] = result["text"].split(" Then change ")[0]
    result["changes"] = {}
    for key in brief["changes"]:
        if key in result["interfaces"][0]["requirements"]:
            result["interfaces"][0]["requirements"][key] = brief["parameters"][key]
    return result


def verify_controls(brief):
    valid = control(brief)
    faulty = control(brief, faulty=True)
    positive = inspect(brief, valid)
    negative = inspect(brief, faulty)
    if positive or not negative or "invalid_solid" in negative or "part_names" in negative:
        raise RuntimeError(f"Control validation failed in {brief['id']}")
    if brief["changes"] and inspect(brief, control(brief, initial=True), initial=True):
        raise RuntimeError(f"Initial control failed in {brief['id']}")
    return valid, faulty


def control_report(rows):
    for brief in rows:
        verify_controls(brief)
    return {
        "correct_controls_accepted": len(rows),
        "faulty_controls_rejected": len(rows),
        "initial_states_accepted": sum(bool(b["changes"]) for b in rows),
    }


def checker_report(rows, adapter, debug):
    # Shuffle the entire collection. There is no label, case-order flag, or
    # positive/negative part name in either adapter argument.
    samples = []
    for brief in rows:
        good, bad = verify_controls(brief)
        samples.extend([(brief, good, "valid"), (brief, bad, "faulty")])
    random.Random(74037).shuffle(samples)
    counts = {label: dict.fromkeys(("pass", "fail", "unverified", "error"), 0)
              for label in ("valid", "faulty")}
    details = []
    for brief, parts, label in samples:
        reason = None
        try:
            status = adapter.check(deepcopy(brief), parts)
            if status not in ("pass", "fail", "unverified"):
                raise ValueError("Expected pass, fail or unverified")
        except Exception as exc:
            status, reason = "error", type(exc).__name__
        counts[label][status] += 1
        if debug:
            details.append(dict(id=brief["id"], control=label, decision=status, exception=reason))
    valid, faulty = counts["valid"], counts["faulty"]
    result = {
        "outcomes": counts,
        "false_passes": faulty["pass"],
        "false_failures": valid["fail"],
        "abstentions": valid["unverified"] + faulty["unverified"],
        "errors": valid["error"] + faulty["error"],
        "correct_decisions": valid["pass"] + faulty["fail"],
        "total_decisions": len(samples),
    }
    if debug:
        result["details"] = details
    return result


def generator_report(rows, adapter, debug):
    counts = Counter()
    details = []
    for brief in rows:
        failures = []
        stage = "build"
        try:
            parts = adapter.build(baseline(brief))
            stage = "initial_geometry"
            failures = inspect(brief, parts, initial=True)
            if not failures and brief["changes"]:
                if not callable(getattr(adapter, "edit", None)):
                    counts["unsupported_edit"] += 1
                    if debug:
                        details.append(dict(id=brief["id"], stage="edit", failures=["unsupported"]))
                    continue
                stage = "edit"
                parts = adapter.edit(deepcopy(brief), parts, deepcopy(brief["changes"]))
                stage = "edited_geometry"
                failures = inspect(brief, parts)
            counts["fail" if failures else "pass"] += 1
        except Exception as exc:
            counts["error"] += 1
            failures = [type(exc).__name__]
        if debug and failures:
            details.append(dict(id=brief["id"], stage=stage, failures=failures))
    result = {"outcomes": {k: counts[k] for k in ("pass", "fail", "unsupported_edit", "error")},
              "fully_solved": counts["pass"], "total_briefs": len(rows)}
    if debug:
        result["details"] = details
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--controls", action="store_true", help="validate the fixtures and oracle")
    mode.add_argument("--check-adapter", type=Path, help="Python file defining check(brief, parts)")
    mode.add_argument("--adapter", type=Path, help="Python file defining build and optional edit")
    parser.add_argument("--split", choices=("development", "heldout", "all"))
    parser.add_argument("--json", type=Path, help="also save a new JSON file")
    args = parser.parse_args()
    split = args.split or ("all" if args.controls else "development")
    briefs, index = requests(), cases()
    report = {
        "freeze_sha256": preflight(briefs, index),
        "build123d": version("build123d"),
        "mode": "controls" if args.controls else "checker" if args.check_adapter else "generator",
        "splits": {},
    }
    if not args.controls:
        path = args.check_adapter or args.adapter
        report["adapter_sha256"] = digest(path.read_bytes())
        adapter = load_adapter(path)
        required = "check" if args.check_adapter else "build"
        if not callable(getattr(adapter, required, None)):
            parser.error(f"Adapter must define {required}()")
    for group in ("development", "heldout"):
        if split not in ("all", group):
            continue
        rows = [b for key, b in briefs.items() if index[key][1] == group]
        summary = {
            "briefs": len(rows),
            "families": len({index[b["id"]][0] for b in rows}),
        }
        if args.controls:
            summary.update(control_report(rows))
        elif args.check_adapter:
            summary.update(checker_report(rows, adapter, group == "development"))
        else:
            summary.update(generator_report(rows, adapter, group == "development"))
        report["splits"][group] = summary
    data = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.json:
        with args.json.open("x", encoding="utf-8") as output:
            output.write(data)
    print(data, end="")


if __name__ == "__main__":
    main()
