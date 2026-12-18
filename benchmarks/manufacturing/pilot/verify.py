"""Offline geometry-only check, Python 3.10+ standard library.

Run python3 verify.py examples/placements.jsonl from the exported dataset.
Each placed part uses p_bed = rotation @ p_mesh + translation_mm, in mm.
This checks a rigid transform of the supplied mesh and bed constraints only.
It does not assess stability, material, supports, adhesion, slicing or print success.
"""

import argparse
import hashlib
import itertools
import json
import math
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parent
COUNT = 12
MAX_BYTES = 65536
EPS = 1e-4  # mm, for STL coordinate and pose roundoff
ROT_EPS = 1e-8
TRI = struct.Struct("<12fH")


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def rows(path):
    with path.open("rb") as f:
        data = f.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise ValueError("JSONL exceeds 65536 bytes")
    lines = data.decode("utf-8").splitlines()
    if len(lines) != COUNT:
        raise ValueError(f"expected {COUNT} JSONL rows, got {len(lines)}")
    result = {}
    for line in lines:
        row = json.loads(line, object_pairs_hook=unique)
        if not isinstance(row, dict) or not isinstance(row.get("task_id"), str):
            raise TypeError("each row needs a string task_id")
        key = row["task_id"]
        if key in result:
            raise ValueError("duplicate task_id")
        result[key] = row
    return result


def load_mesh(root, task):
    """Read the trusted dataset mesh. A submission can supply only a pose or a block."""
    path = (root / task["mesh"]).resolve()
    if path.parent != (root / "parts").resolve() or path.stat().st_size > 4_000_000:
        raise ValueError("bad mesh path or size")
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != task["sha256"]:
        raise ValueError(f"mesh checksum mismatch for {task['task_id']}")
    if len(data) < 84:
        raise ValueError("truncated binary STL")
    count = struct.unpack_from("<I", data, 80)[0]
    if count == 0 or len(data) != 84 + TRI.size * count:
        raise ValueError("invalid binary STL length")
    return [(t[3:6], t[6:9], t[9:12]) for t in TRI.iter_unpack(data[84:])]


def dot(a, b):
    return sum(x * y for x, y in zip(a, b, strict=True))


def vector(v):
    return (
        isinstance(v, list)
        and len(v) == 3
        and all(type(x) in (int, float) and -1e6 <= x <= 1e6 for x in v)
    )


def rigid(r):
    if not isinstance(r, list) or len(r) != 3 or not all(map(vector, r)):
        return False
    if any(
        abs(dot(a, b) - (i == j)) > ROT_EPS
        for i, a in enumerate(r)
        for j, b in enumerate(r)
    ):
        return False
    (a, b, c), (d, e, f), (g, h, i) = r
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    return abs(det - 1) <= ROT_EPS


def intersects(triangle, rect):
    """Separating-axis test on the XY projection, including edges crossing the box."""
    (x0, x1), (y0, y1) = rect
    if (
        max(p[0] for p in triangle) <= x0 + EPS
        or min(p[0] for p in triangle) >= x1 - EPS
        or max(p[1] for p in triangle) <= y0 + EPS
        or min(p[1] for p in triangle) >= y1 - EPS
    ):
        return False
    for a, b in zip(triangle, triangle[1:] + triangle[:1]):
        u, v = b[1] - a[1], a[0] - b[0]
        norm = math.hypot(u, v)
        if not norm:
            continue
        t = [(u * p[0] + v * p[1]) / norm for p in triangle]
        bnd = [(u * x + v * y) / norm for x, y in itertools.product(*rect)]
        if max(t) <= min(bnd) + EPS or min(t) >= max(bnd) - EPS:
            return False
    return True


def impossible(points, size):
    """Certify a block only with two actual vertices farther apart than the usable
    box diagonal. These witnesses suffice for the pilot. This is not a general solver.
    """
    diagonal = math.hypot(*size)
    for direction in itertools.product((1, -1), (1, -1), (1,)):

        def key(point, direction=direction):
            return dot(point, direction)

        if math.dist(min(points, key=key), max(points, key=key)) > diagonal + 4 * EPS:
            return True
    return False


def check(task, triangles, answer):
    w, d, h = task["bed_mm"]
    m = task["margin_mm"]
    zmax = min(h, task["height_limit_mm"])
    points = set(itertools.chain.from_iterable(triangles))
    if answer.get("status") == "blocked" and set(answer) == {"task_id", "status"}:
        if impossible(points, (w - 2 * m, d - 2 * m, zmax)):
            return "pass"
        return "uncertified_block"
    if answer.get("status") != "placed" or set(answer) != {
        "task_id",
        "status",
        "rotation",
        "translation_mm",
    }:
        return "invalid_submission"
    r, t = answer["rotation"], answer["translation_mm"]
    if not (rigid(r) and vector(t)):
        return "invalid_transform"
    placed = {p: tuple(dot(row, p) + shift for row, shift in zip(r, t)) for p in points}
    if any(
        not (
            m - EPS <= x <= w - m + EPS
            and m - EPS <= y <= d - m + EPS
            and -EPS <= z <= zmax + EPS
        )
        for x, y, z in placed.values()
    ):
        return "outside_build_volume"
    if abs(min(p[2] for p in placed.values())) > EPS:
        return "above_bed"
    if any(
        intersects(tuple(placed[p] for p in tri), task["keepout_xy_mm"])
        for tri in triangles
    ):
        return "inside_keepout"
    return "pass"


def grade(root, path):
    tasks, answers = rows(root / "tasks.jsonl"), rows(path)
    if tasks.keys() != answers.keys():
        raise ValueError("missing or unknown task_id")
    results = {
        k: check(task, load_mesh(root, task), answers[k]) for k, task in tasks.items()
    }
    return {
        "passed": sum(v == "pass" for v in results.values()),
        "total": COUNT,
        "results": results,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("submission", type=Path)
    args = parser.parse_args()
    try:
        score = grade(ROOT, args.submission)
    except (TypeError, ValueError, OSError, RecursionError) as exc:
        parser.error(str(exc))
    print(json.dumps(score, indent=2))
    raise SystemExit(0 if score["passed"] == COUNT else 1)
