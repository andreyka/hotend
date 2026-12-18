"""Diagnostic only. Map standalone slicer comments in memory and rescan.

Assume the first layer marker ends startup. Never infer widths or turn a skirt
into a brim. Unsupported tags, bad motion and missing widths can still prevent
reconstruction. No translated file is written or used for a print decision.
"""

import argparse
import csv
import io
import json
import math
import re
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from compat import MANIFEST, MARKERS, checked

FEATURES = {
    b"External perimeter": b"Outer wall",
    b"Perimeter": b"Inner wall",
    b"Overhang perimeter": b"Overhang wall",
    b"Bridge infill": b"Bridge",
    b"Internal Bridge": b"Internal bridge",
    b"Internal infill": b"Sparse infill",
    b"Solid infill": b"Internal solid infill",
    b"Top solid infill": b"Top surface",
    b"Support material": b"Support",
    b"Support material interface": b"Support interface",
    b"WALL-OUTER": b"Outer wall",
    b"WALL-INNER": b"Inner wall",
    b"SUPPORT": b"Support",
    b"FILL": b"Sparse infill",
    b"SKIN": b"Internal solid infill",
}
# Match only complete comment lines. Command bytes and inline comments are untouched.
COMMENT = re.compile(
    rb"^;(LAYER_CHANGE|LAYER:-?[0-9]+|TYPE:[^\r\n]+|WIDTH:[^\r\n]+)\r?$", re.MULTILINE
)


def translate(raw):
    started = False

    def replace(match):
        nonlocal started
        line = match[1]
        if line.startswith(b"LAYER"):
            prefix = b"" if started else b"; MACHINE_START_GCODE_END\n"
            started = True
            return prefix + b"; CHANGE_LAYER"
        if line.startswith(b"WIDTH:"):
            return b"; LINE_WIDTH:" + line[6:]
        name = line[5:]
        return b"; FEATURE:" + FEATURES.get(name, name)

    return COMMENT.sub(replace, raw)


def large_arc(raw):
    """First positive-E arc exceeding Tracker's radius bound, on M83 streams only.

    This identifies an input limitation. It does not show the first failure of
    the scanner, which may lose spatial tracking earlier in the same stream.
    """
    if re.search(rb"^M82\b", raw, re.MULTILINE) or not re.search(
        rb"^M83\b", raw, re.MULTILINE
    ):
        return None
    for arc in re.finditer(rb"^G[23] [^;\n]*", raw, re.MULTILINE):
        params = {
            p[:1]: float(p[1:]) for p in arc[0].split() if p[:1] in (b"I", b"J", b"E")
        }
        if params.get(b"E", 0) > 0:
            radius = math.hypot(params.get(b"I", 0), params.get(b"J", 0))
            if radius > 1000:
                return {"byte_offset": arc.start(), "radius_mm": round(radius, 6)}
    return None


def probe(args, row):
    raw = checked(args.corpus / "generated" / row["output_file"], row["output_sha256"])
    markers = len(MARKERS.findall(raw))
    arc = large_arc(raw)
    tagged = translate(raw)
    has_width = b"; LINE_WIDTH:" in tagged
    del raw
    result = json.loads(
        subprocess.check_output([args.driver, "--proof"], input=tagged, timeout=900)
    )
    print(
        row["model_id"],
        row["slicer"],
        result["layers"],
        markers,
        result["spatial"] is not None,
        flush=True,
    )
    return {
        "model": row["model_id"],
        "slicer": row["slicer"],
        "sha256": row["output_sha256"],
        "has_width_tag": has_width,
        "first_large_m83_arc": arc,
        "layer_markers": markers,
        "translated": result,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("driver", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    manifest = checked(args.corpus / "generated/gcode-manifest.csv", MANIFEST)
    rows = list(csv.DictReader(io.StringIO(manifest.decode("utf-8-sig"))))
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = list(pool.map(lambda row: probe(args, row), rows))
    args.out.write_text(json.dumps(results, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
