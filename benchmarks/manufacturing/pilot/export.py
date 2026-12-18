"""Export the fixed single-part geometry pilot. Requires the repo's build123d environment.
Run python/.venv/bin/python -B benchmarks/manufacturing/pilot/export.py OUTPUT_DIRECTORY.
"""

import argparse
import ast
import hashlib
import json
import math
import shutil
from pathlib import Path

import verify
from build123d import Box, Cylinder, Pos, Rot, export_stl

HERE = Path(__file__).resolve().parent
LIMITS = {
    "units": "mm",
    "bed_mm": [256, 256, 260],
    "margin_mm": 5,
    "height_limit_mm": 143.8,
    "keepout_xy_mm": [[55, 145], [0, 8]],
}


def build(node):
    """Narrow reader for the primitive expressions in the local suite."""
    constructors = {"Box": Box, "Cylinder": Cylinder, "Pos": Pos, "Rot": Rot}
    if (
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Name)
        and not node.keywords
    ):
        return constructors[node.func.id](*(ast.literal_eval(arg) for arg in node.args))
    if isinstance(node, ast.BinOp):
        left, right = build(node.left), build(node.right)
        if isinstance(node.op, ast.Mult):
            return left * right
        if isinstance(node.op, ast.Sub):
            return left - right
    raise ValueError("unsupported primitive in suite")


def example(task, triangles, blocked):
    answer = {"task_id": task["task_id"], "status": "blocked" if blocked else "placed"}
    if not blocked:
        points = {p for tri in triangles for p in tri}
        for angle in (0, math.pi / 4):
            c, s = math.cos(angle), math.sin(angle)
            r = [[c, -s, 0], [s, c, 0], [0, 0, 1]]
            xyz = [[verify.dot(row, point) for point in points] for row in r]
            xy = [128 - (max(axis) + min(axis)) / 2 for axis in xyz[:2]]
            answer.update(rotation=r, translation_mm=[*xy, -min(xyz[2])])
            if verify.check(task, triangles, answer) == "pass":
                break
    if verify.check(task, triangles, answer) != "pass":
        raise ValueError(f"example fails for {task['task_id']}")
    return answer


def export(root):
    source = ast.parse((HERE.parent / "run.py").read_text(encoding="utf-8"))
    inputs = {
        n.targets[0].id: ast.literal_eval(n.value)
        for n in source.body
        if isinstance(n, ast.Assign)
        and isinstance(n.targets[0], ast.Name)
        and n.targets[0].id in {"CASES", "OVERSIZE"}
    }
    cases, oversize = inputs["CASES"], inputs["OVERSIZE"]
    if len(cases) != verify.COUNT or not oversize <= cases.keys():
        raise ValueError("unexpected pilot task set")
    (root / "parts").mkdir(exist_ok=True, parents=True)
    (root / "examples").mkdir(exist_ok=True)
    tasks, examples = [], []
    for name, expression in cases.items():
        if not name.isidentifier():
            raise ValueError("expected a plain task id")
        part = build(ast.parse(expression, mode="eval").body)
        path = root / "parts" / f"{name}.stl"
        export_stl(
            part, str(path), tolerance=0.01, angular_tolerance=0.1, ascii_format=False
        )
        # Binary STL may contain a source-dependent header. Keep only the triangles.
        mesh = (
            b"Single-part placement pilot, millimetres".ljust(80)
            + path.read_bytes()[80:]
        )
        path.write_bytes(mesh)
        task = {
            "task_id": name,
            "mesh": path.relative_to(root).as_posix(),
            "sha256": hashlib.sha256(mesh).hexdigest(),
            **LIMITS,
        }
        tasks.append(task)
        examples.append(example(task, verify.load_mesh(root, task), name in oversize))
    for dest, rows in (("tasks.jsonl", tasks), ("examples/placements.jsonl", examples)):
        (root / dest).write_text(
            "".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8"
        )
    for name in ("verify.py", "test_verify.py"):
        shutil.copyfile(HERE / name, root / name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    export(parser.parse_args().output)
