"""Exercise a separate local camera fit gauge through Hotend CLI. No provider or printer."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from build123d import Box, Pos, import_step
from hotend_agent.eval_geometry import measure

BASE = Path(__file__).resolve().parent
SOURCE = BASE / "camera_gauge.py"
CLI = os.environ.get("HOTEND_EVAL_HOTEND", "hotend")


def inspect(step):
    part = import_step(step)
    assert part.is_valid and len(part.solids()) == 1

    def intrusion(center, size):
        overlap = part.intersect(Pos(*center) * Box(*size))
        return round(sum(abs(s.volume) for s in overlap if s is not None), 6) if overlap else 0

    return {"size_mm": [round(x, 4) for x in part.bounding_box().size],
            "volume_mm3": round(part.volume, 3),
            "body_collision_mm3": intrusion((0, 0, 6.6), (80, 130, 10)),
            "camera_collision_mm3": intrusion((0, 52.5, -0.4), (80, 25, 4)),
            "step_probe": measure(step, "phone_case")}


def run(root, name, expected, **values):
    project = root / name
    source = SOURCE
    if expected:
        source = root / (name + ".py")
        text = SOURCE.read_text()
        if expected == "camera":
            text = text.replace("cy = (p.length - p.bar) / 2", "cy = (p.length - p.bar) / 2 - 4")
        else:
            text = text.replace("RectangleRounded(w, h, gap)", "RectangleRounded(w, h, 5)")
        source.write_text(text)
    args = [CLI, "--data-dir", str(project), "build", str(source)]
    for key, value in values.items():
        args.extend(["--param", f"{key}={value}"])
    proc = subprocess.run(args, text=True, capture_output=True, timeout=150)
    folders = list(project.glob("projects/*/versions/1"))
    assert len(folders) == 1, (proc.returncode, proc.stdout, proc.stderr)
    folder = folders[0]
    data = json.loads((folder / "result.json").read_text())
    verdict = {c["data"]["requirement"]: c["data"]["met"] for c in data["checks"]
               if c["id"] == "contract" and c["data"].get("kind") == "requirement"}
    row = {"name": name, "params": data["params"], "status": data["status"],
           "requirements": verdict,
           "warnings": [c["id"] for c in data["checks"] if c["status"] == "warn"]}
    if expected:
        assert data["status"] == "check_error" and verdict[expected] is False, row
    else:
        assert proc.returncode == 0 and data["status"] == "ok", (proc.stdout, proc.stderr)
        assert len(verdict) == 4 and all(verdict.values())
        row.update(inspect(folder / "model.step"))
        assert row["step_probe"]["passed"] and row["camera_collision_mm3"] == row["body_collision_mm3"] == 0
    if (folder / "model.step").is_file() and expected:
        row.update(inspect(folder / "model.step"))
        assert not row["step_probe"]["passed"], row
    return row


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        rows = [run(root, "nominal", None)]
        for wall in (1.8, 3.0):
            for scoop in (8, 15):
                rows.append(run(root, f"wall{wall}_scoop{scoop}", None, wall=wall, scoop=scoop))
        rows += [run(root, "bar_shifted_4mm", "camera"), run(root, "corner_r5", "insertion")]
        assert len({r["volume_mm3"] for r in rows[:5]}) == 5
        assert inspect(BASE / "model.step")["volume_mm3"] == rows[0]["volume_mm3"]
        print(json.dumps(rows, indent=2))
