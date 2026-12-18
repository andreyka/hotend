"""Independent arc-budget accounting for the fixed M83/absolute XY inputs.

Applies the scanner's segment cost to the native commands after the first layer
marker. This narrow diagnostic only handles the modes of this pinned release.
It never changes a command, the scanner budgets, or print eligibility.
"""

import argparse
import csv
import io
import json
import math
import re
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from compat import MANIFEST, checked


def arc_limit(data):
    if re.search(rb"^M82\b", data, re.MULTILINE):
        return {"limit": "not_m83"}
    if not re.search(rb"^M83\b", data, re.MULTILINE) or re.search(
        rb"^(?:G91\b|G92 [^;\n]*[XY])", data, re.MULTILINE
    ):
        raise ValueError("expected absolute XY and relative E")
    x = y = None
    total = 0
    started = False
    for number, line in enumerate(io.BytesIO(data), 1):
        if not started:
            started = line.startswith(b";LAYER_CHANGE")
            continue
        if not line.startswith((b"G0 ", b"G1 ", b"G2 ", b"G3 ")):
            continue
        args = {
            w[:1]: float(w[1:])
            for w in line.partition(b";")[0].split()
            if w[:1] in (b"X", b"Y", b"I", b"J", b"E")
        }
        a, b = x, y
        x, y = args.get(b"X", x), args.get(b"Y", y)
        if line[:2] not in (b"G2", b"G3") or args.get(b"E", 0) <= 0:
            continue
        h, j = args.get(b"I", 0), args.get(b"J", 0)
        radius = math.hypot(h, j)
        u, v = x - (a + h), y - (b + j)
        if not 0.001 <= radius <= 1000 or abs(math.hypot(u, v) - radius) > 0.05:
            return {
                "limit": "radius",
                "line": number,
                "radius_mm": round(radius, 6),
                "steps": total,
            }
        sign = -1 if line[:2] == b"G2" else 1
        angle = (
            math.tau
            if (x, y) == (a, b)
            else ((math.atan2(v, u) - math.atan2(-j, -h)) * sign) % math.tau
        )
        total += max(1, math.ceil(angle * max(radius / 0.15, 6)))
        if total > 1_000_000:
            return {
                "limit": "subdivisions",
                "line": number,
                "radius_mm": round(radius, 6),
                "steps": total,
            }
    if not started:
        raise ValueError("missing first layer marker")
    return {"limit": None, "steps": total}


def probe(pair):
    corpus, row = pair
    raw = checked(corpus / "generated" / row["output_file"], row["output_sha256"])
    return {
        "model": row["model_id"],
        "slicer": row["slicer"],
        "sha256": row["output_sha256"],
        **arc_limit(raw),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    manifest = checked(args.corpus / "generated/gcode-manifest.csv", MANIFEST)
    rows = csv.DictReader(io.StringIO(manifest.decode("utf-8-sig")))
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        values = list(pool.map(probe, ((args.corpus, row) for row in rows)))
    args.out.write_text(json.dumps(values, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
