"""Local geometry regression only. Not an official CAD-bench model or Harbor run.

Set HOTEND_EVAL_HOTEND to the rebuilt CLI. Run with the Hotend Python environment.
For each brief, rebuild the nominal part and edit in separate workspaces.
Keep archived exports and results unchanged. Write the fresh results to stdout.
Reference geometry is never passed to the candidate.
"""
import json
from pathlib import Path
import os
import tempfile
import subprocess

from build123d import export_step, import_step
from independent.references import DESIGNS, verify
from hotend_agent.eval_reference import compare

BASE = Path(__file__).resolve().parent
CLI = os.environ.get("HOTEND_EVAL_HOTEND", "hotend")
# Input to the Hotend script, input to independent reference geometry
EDITS = {
    "plate_100x60x12_slot_8_hole": ("inner_x", 17, 17),
    "step_block_60_40_30_4_hole": ("hole_x", 16, 16),
    "flange_40_24_h20_bolt4": ("bolt_circle", 32, 16),
    "ring_50_30_h12_6_bolt4_pcd40": ("bolt_circle", 38, 19),
}


def build(source, data, param=None, value=None):
    cmd = [CLI, "--data-dir", str(data), "build", str(source)]
    if param:
        cmd.extend(["--param", f"{param}={value}"])
    proc = subprocess.run(cmd, capture_output=True, timeout=150, text=True, check=False)
    assert proc.returncode == 0, (proc.stdout, proc.stderr)
    folder, = data.glob("projects/*/versions/1")
    row = json.loads((folder / "result.json").read_text())
    assert row["status"] == "ok", row.get("error")
    if param:
        assert row["params"][param] == value
    return folder / "model.step"


def trial(key, work):
    param, value, arg = EDITS[key]
    make, bounds, volume = DESIGNS[key]
    source = BASE / "candidates" / (key + ".py")
    output = build(source, work / (key + "-nominal"))
    altered = build(source, work / (key + "-edited"), param, value)
    ref = work / (key + ".step")
    edited_ref = work / (key + ".reference.step")
    export_step(make(), ref)
    export_step(make(arg), edited_ref)
    archived = (BASE / "independent" / ref.name, source.with_suffix(".step"),
                BASE / "edits" / edited_ref.name, BASE / "edits" / ref.name)
    for path, previous in zip((ref, output, edited_ref, altered), archived, strict=True):
        verify(import_step(path), bounds, volume)
        check = compare(previous, path)
        assert check["passed"], (previous, check)
    result = {"change": f"{param}={value} mm", "analytic_mm3": volume,
              "nominal": compare(ref, output), "edited": compare(edited_ref, altered),
              "wrong_pattern": compare(ref, altered)}
    assert result["nominal"]["passed"] and result["edited"]["passed"]
    assert not result["wrong_pattern"]["passed"] and result["wrong_pattern"]["missing_mm3"] > 1
    return result


if __name__ == "__main__":
    (BASE / "edits").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        outcomes = {key: trial(key, Path(tmp)) for key in EDITS}
    print(json.dumps(outcomes, indent=2))
