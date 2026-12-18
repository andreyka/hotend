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
from prove_payload import Installed, check_slice, choose, sha256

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
