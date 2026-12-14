"""Build and slice nine controlled examples locally, including the camera fit gauge.
Requires a supported Bambu Studio and the development CLI. No print job is proposed.
The output contains summary statistics only. Temporary sliced files are discarded.
"""
import json
from pathlib import Path
import subprocess
import tempfile

from hotend_agent.eval_reference import compare
from verify import EDITS, BASE, CLI, build


def trial(directory, source, expected, param=None, value=None):
    cli = [CLI, "--data-dir", str(directory)]
    subprocess.run(cli + ["settings", "set", "--printer", "bambu-x2d", "--plate-type", "textured-pei",
                          "--nozzle", "0.4", "--material", "pla-generic", "--slicer", "bambu-studio"],
                   check=True, timeout=90, stdout=subprocess.DEVNULL)
    step = build(source, directory, param, value)
    check = compare(expected, step)
    assert check["passed"], check
    output = subprocess.run(cli + ["slice", "--json"], check=True,
                            timeout=240, text=True, stdout=subprocess.PIPE)
    report = json.loads(output.stdout)["record"]["summary"]
    assert report["status"] == "ok" and report["slicer"]["name"] == "Bambu Studio"
    assert report["layers"] > 0 and report["time_s"] > 0
    grams = sum(slot["grams"] for slot in report["filament"])
    assert grams > 0
    return {"step_matches_archive": True, "slicer":report["slicer"], "layers":report["layers"],
            "grams":round(grams,2), "seconds":report["time_s"],"bed":report["bed"],
            "notices":report["warnings"]}


if __name__ == "__main__":
    results = {}
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        for key, (param, value, _) in EDITS.items():
            source = BASE / "candidates" / (key + ".py")
            results[key] = trial(root / key, source, source.with_suffix(".step"))
            results[key + "_edited"] = trial(root / (key + "-edit"), source,
                                             BASE / "edits" / (key + ".step"), param, value)
        results["camera_gauge"] = trial(root / "camera", BASE.parent / "camera_gauge.py",
                                        BASE.parent / "model.step")
    print(json.dumps(results, indent=2))
