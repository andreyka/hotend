"""Slice all frozen CAD inputs with the given offline CLI and engine. No print calls."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import textwrap
from concurrent.futures import ThreadPoolExecutor
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from run import BASE, Installed, MATERIAL, check_slice, choose, sha256  # noqa: E402
from filament import measure  # noqa: E402

HASH = "db28c48fea6a7ca56c64ae3d38af2ad8f82396d35aec3253d3ea937c8d508c8a"


def run_case(app, case, out):
    key = case["id"]
    path = app.home / f"{key}.py"
    path.write_text(
        "from build123d import *\nPARAMS = {}\ndef build(p, ctx):\n"
        + textwrap.indent(case["body"], "    ")
        + "\n"
    )
    base = {"id": key, "source_sha256": sha256(path)}
    for op, args in (("build", [str(path)]), ("slice", ["--json"])):
        result = app.run(op, *args, "--project", key)
        if result.returncode:
            (out / f"{key}.log").write_text(result.stdout + result.stderr)
            return dict(
                base,
                status=op + "_blocked",
                reason=(result.stderr or result.stdout)[-500:],
            )
    response = json.loads(result.stdout)
    check_slice(response, MATERIAL, 0)
    (out / f"{key}.json").write_text(json.dumps(response, indent=2))
    s = response["summary"]
    codes = [w["code"] for w in s["warnings"]]
    if "print_settings_proven" not in codes:
        raise RuntimeError(f"{key} unverified output")
    target = out / f"{key}.gcode"
    with ZipFile(response["output_path"]) as z:
        if z.getinfo("Metadata/plate_1.gcode").file_size > 1 << 30:
            raise ValueError("Unexpectedly large G-code")
        with z.open("Metadata/plate_1.gcode") as src, target.open("wb") as dest:
            shutil.copyfileobj(src, dest)
    m = measure(target)
    tp = s.get("toolpath")
    if (
        tp
        and tp.get("support_filament_mm") is not None
        and abs(tp["support_filament_mm"] - m["support_mm"]) > 0.1
    ):
        raise ValueError(f"{key} support total differs")
    return dict(
        base,
        status="sliced",
        up=response["preparation"]["orientations"][0]["up"],
        time_s=s["time_s"],
        grams=sum(f["grams"] for f in s["filament"]),
        toolpath=tp,
        warnings=codes,
        material=m,
        sha256=sha256(target),
    )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("payload", "studio", "bin", "python", "out"):
        p.add_argument(key, type=Path)
    p.add_argument("--jobs", type=int, default=3, choices=range(1, 5))
    args = p.parse_args()
    cases = (HERE / "cases.json").read_bytes()
    if sha256(args.payload) != BASE or hashlib.sha256(cases).hexdigest() != HASH:
        raise ValueError("Unexpected payload or inputs")
    source = json.loads(cases)
    if len(source) != len({r["id"] for r in source}) or not all(
        r["id"].isidentifier() for r in source
    ):
        raise ValueError("Bad case identifiers")
    args.out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="hotend-holdout-") as tmp:

        def worker(i):
            app = Installed(Path(tmp) / str(i), args.payload, args.studio.resolve())
            for exe in ["hotend", "hotend-profile-flatten", "hotend-sandbox"]:
                shutil.copy2(args.bin / exe, app.hotend / "bin" / exe)
            [packages] = (app.hotend / "lib/Hotend/python/lib").glob(
                "python*/site-packages"
            )
            shutil.copytree(
                args.python / "hotend_engine",
                packages / "hotend_engine",
                dirs_exist_ok=True,
                ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
            )
            choose(app, MATERIAL)
            rows = []
            for case in source[i :: args.jobs]:
                rows.append(run_case(app, case, args.out))
                print("Processed one input", flush=True)
            return rows

        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            rows = {
                row["id"]: row
                for group in pool.map(worker, range(args.jobs))
                for row in group
            }
    report = dict(
        inputs=HASH,
        cli_sha256=sha256(args.bin / "hotend"),
        rows=[rows[c["id"]] for c in source],
    )
    (args.out / "results.json").write_text(
        json.dumps(report, indent=2, allow_nan=False) + "\n"
    )


if __name__ == "__main__":
    main()
