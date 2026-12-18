"""Offline placement and real-slicing regression suite. Never submits a print."""

from __future__ import annotations

import argparse
import json
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/installer"))
from prove_payload import Installed, check_slice, choose, sha256  # noqa: E402 - installer helper path above

BASE = "1d92d061848cda81db48cfc074676341de9adbd85cf7636171a4a49e09a41f37"
# Fixed inputs, in mm, on the same printer profile. Includes an already rotated control.
CASES = {
    "rail": "Box(280,30,8)",
    "rail_rotated": "Rot(0,0,45)*Box(280,30,8)",
    "drilled_strip": "Box(300,16,4)-Pos(135,0,0)*Cylinder(3,8)-Pos(-135,0,0)*Cylinder(3,8)",
    "flat_link": "Box(263,50,5)-Box(230,30,9)",
    "long_rod": "Rot(0,90,0)*Cylinder(8,310)",
    "ordinary_box": "Box(42,37,12)",
    "washer": "Cylinder(18,4)-Cylinder(7,10)",
    "tray": "Box(70,45,18)-Pos(0,0,2)*Box(66,41,18)",
    "arch": "Box(52,12,30)-Pos(0,0,-3)*Box(38,16,30)",
    "cross_bore": "Box(30,30,30)-Rot(90,0,0)*Cylinder(8,40)-Rot(0,90,0)*Cylinder(8,40)",
    "oversize_rail": "Box(410,18,8)",
    "oversize_cube": "Box(270,270,270)",
}
OVERSIZE = {"oversize_rail", "oversize_cube"}
MATERIAL = "pla-generic"


def evaluate(app: Installed, name: str, body: str) -> dict:
    path = app.home / f"{name}.py"
    path.write_text(
        "from build123d import Box, Cylinder, Pos, Rot\nPARAMS = {}\n"
        f"def build(p,ctx):\n    return {body}\n"
    )
    pattern = "projects/*/versions/1/result.json"
    before = set(app.data.glob(pattern))
    built = app.run("build", str(path), "--project", name)
    saved = set(app.data.glob(pattern)) - before
    if len(saved) != 1:
        raise RuntimeError(
            f"{name}: no saved design. {built.stdout[-500:]} {built.stderr[-300:]}"
        )
    design = json.loads(saved.pop().read_text())
    failed = sorted({c["id"] for c in design["checks"] if c["status"] == "fail"})
    result = app.run("slice", "--project", name, "--json")
    row = {
        "case": name,
        "expected": "block" if name in OVERSIZE else "slice",
        "failed_checks": failed,
    }
    if result.returncode:
        if failed == ["fits_build_volume"] and "failed its checks" in result.stderr:
            row["outcome"] = "blocked"
        elif (
            "nothing could be placed" in result.stderr and "clearance" in result.stderr
        ):
            row["outcome"] = "layout_blocked"
        else:
            row["outcome"] = "error"
        print(name, (result.stdout + result.stderr)[-400:], file=sys.stderr)
    else:
        outcome = json.loads(result.stdout)
        check_slice(outcome, MATERIAL, 0)
        summary = outcome["summary"]
        items = outcome["preparation"]["plates"][0]["items"]
        assert len(items) == len(outcome["preparation"]["plates"]) == 1
        assert not outcome["preparation"]["unplaced"]
        assert "print_settings_proven" in [w["code"] for w in summary["warnings"]]
        row.update(
            outcome="sliced",
            layers=summary["layers"],
            time_s=summary["time_s"],
            transform=items[0]["transform"],
            spin_deg=items[0].get("spin_deg", 90 if items[0]["quarter_turn"] else 0),
            toolpath=summary.get("toolpath"),
            notices=[
                w["code"]
                for w in summary["warnings"]
                if w["code"].startswith("toolpath_")
            ],
        )
    return row


def check_orientations(app: Installed) -> list[dict]:
    """Real CAD and slicer probes kept separate from the frozen twelve inputs."""
    results = []
    for name, body, expected in [
        ("collar", "Cylinder(18,30)+Pos(0,0,9)*Cylinder(25,4)", "face"),
        ("short_spool", "Cylinder(18,22)+Pos(0,0,5)*Cylinder(27,5)", "face"),
        ("tunnel", "Box(72,38,6)-Rot(90,0,0)*Cylinder(1.6,55)", "as_modelled"),
        ("upright", "Box(18,35,65)", "face"),
        ("thin", "Box(60,16,6)-Rot(0,90,0)*Cylinder(2.4,70)", "min_wall"),
    ]:
        path = app.home / f"{name}.py"
        path.write_text(
            "from build123d import Box, Cylinder, Pos, Rot\nPARAMS = {}\n"
            f"def build(p,ctx):\n    return {body}\n"
        )
        if expected == "min_wall":
            pattern = "projects/*/versions/1/result.json"
            before = set(app.data.glob(pattern))
            app.run("build", str(path), "--project", name)
            [saved] = set(app.data.glob(pattern)) - before
            failed = {
                c["id"]
                for c in json.loads(saved.read_text())["checks"]
                if c["status"] == "fail"
            }
            blocked = app.run("slice", "--project", name, "--json")
            assert failed == {"min_wall"}
            assert blocked.returncode and "failed its checks" in blocked.stderr
            results.append(dict(case=name, blocked_by="min_wall"))
            continue
        app.must("build", str(path), "--project", name)
        command = ("slice", "--project", name, "--json")
        first = json.loads(app.must(*command))
        check_slice(first, MATERIAL, 0)
        layout = first["preparation"]
        [pose] = layout["orientations"]
        [comparison] = [
            w["message"]
            for w in first["summary"]["warnings"]
            if w["code"] == "orientation_compared"
        ]
        assert pose["source"] == expected and not layout["options"]["orientations"]
        economized = name in {"collar", "short_spool"}
        if economized:
            assert pose["up"] == [0, 0, -1], comparison
        if expected == "as_modelled" or economized:
            again = json.loads(app.must(*command))
            check_slice(again, MATERIAL, 0)
            assert again["preparation"]["created_at_ms"] == layout["created_at_ms"]
            assert (
                again["record"]["job"]["plan_sha256"]
                == first["record"]["job"]["plan_sha256"]
            )
            assert all(
                w["code"] != "orientation_compared"
                for w in again["summary"]["warnings"]
            )
        app.must("prepare", "--project", name, "--up", pose["part"] + "=+z", "--json")
        manual = json.loads(app.must(*command))
        check_slice(manual, MATERIAL, 0)
        assert manual["preparation"]["orientations"][0]["up"] == [0, 0, 1]
        assert all(
            w["code"] != "orientation_compared" for w in manual["summary"]["warnings"]
        )
        row = dict(case=name, selected=expected, comparison=comparison, manual_up="+z")
        if economized:
            for key, outcome in (("selected_slice", first), ("source_slice", manual)):
                summary = outcome["summary"]
                row[key] = dict(
                    time_s=summary["time_s"],
                    grams=sum(f["grams"] for f in summary["filament"]),
                    toolpath=summary["toolpath"],
                )
            old, new = row["source_slice"], row["selected_slice"]
            a, b = old["toolpath"], new["toolpath"]
            assert new["grams"] < old["grams"]
            assert b["support_filament_mm"] <= a["support_filament_mm"] * 0.9
            assert (
                b["first_layer_contact_mm2"] + 1 / 36 + 1e-9
                >= a["first_layer_contact_mm2"]
            )
            assert b["unsupported_islands"] <= a["unsupported_islands"]
        results.append(row)
        print(name, comparison, flush=True)
    return results


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--slicer", type=Path, required=True)
    parser.add_argument(
        "--cli",
        type=Path,
        help="test a built CLI and this checkout's engine in a disposable copy",
    )
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--orientation-checks-only",
        action="store_true",
        help="run automatic selection, manual override and wall rejection probes separately",
    )
    args = parser.parse_args()
    if sha256(args.archive) != BASE:
        raise ValueError("expected the original 0.1.4 release payload")
    with tempfile.TemporaryDirectory(prefix="hotend-manufacturing-") as raw:
        app = Installed(Path(raw), args.archive, args.slicer.resolve())
        if args.cli:
            shutil.copy2(args.cli, app.hotend / "bin/hotend")
            [packages] = (app.hotend / "lib/Hotend/python/lib").glob(
                "python*/site-packages"
            )
            shutil.copytree(
                ROOT / "python/hotend_engine",
                packages / "hotend_engine",
                dirs_exist_ok=True,
                ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
            )
        choose(app, MATERIAL)
        if args.orientation_checks_only:
            probes = check_orientations(app)
            args.out.write_text(json.dumps(probes, indent=2) + "\n")
            return
        rows = []
        for name, body in CASES.items():
            row = evaluate(app, name, body)
            rows.append(row)
            print(
                name,
                row["outcome"],
                row.get("spin_deg"),
                row.get("notices"),
                flush=True,
            )
            args.out.write_text(json.dumps(rows, indent=2) + "\n")
        if any(row["outcome"] == "error" for row in rows):
            raise RuntimeError(
                "Unexpected runner or slicer failure. Inspect the log before publishing."
            )


if __name__ == "__main__":
    main()
