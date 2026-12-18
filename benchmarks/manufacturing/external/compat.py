"""Read-only coverage probe on the pinned OpenGCode v1.0.0 corpus, Python 3.11+ and Node."""

import argparse
import csv
import hashlib
import io
import json
import re
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

MANIFEST = "0d05cbf13a9d8af864cd5da86e085452b5e750adcc36b6ce8e4274a4656b0f7d"
VALIDATOR = "9741304f3e9e762c2fe2d5d6bc07395c3c054d1bcfda5100369136ede1b2e5e5"
COLUMNS = {
    "sizeBytes": "size_bytes",
    "lineCount": "line_count",
    "motionCount": "motion_count",
    "extrusionMotionCount": "extrusion_motion_count",
    "m82Count": "m82_count",
    "m83Count": "m83_count",
    "g92ECount": "g92_e_count",
}
MARKERS = re.compile(rb"^;(?:LAYER_CHANGE|LAYER:-?[0-9]+)\r?$", re.MULTILINE)


def checked(path, expected):
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch for {path}")
    return raw


def probe(args, row):
    path = args.corpus / "generated" / row["output_file"]
    data = checked(path, row["output_sha256"])
    # Run the corpus author's hash-pinned structural validator, with no local imports.
    counts = json.loads(
        subprocess.check_output(
            ["node", "-e", args.validator, "validate-gcode.js", str(path)], timeout=180
        )
    )
    if any(counts[k] != int(row[v]) for k, v in COLUMNS.items()):
        raise ValueError(f"Manifest count mismatch for {path}")
    markers = len(MARKERS.findall(data))
    if not markers:
        raise ValueError(f"Missing layer reference for {path}")
    result = json.loads(subprocess.check_output([args.driver], input=data, timeout=900))
    print(row["model_id"], row["slicer"], result["layers"], markers, flush=True)
    return {
        "model": row["model_id"],
        "slicer": row["slicer"],
        "version": row["slicer_version"],
        "sha256": row["output_sha256"],
        "counts": counts,
        "layer_markers": markers,
        "native": result,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("driver", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    manifest = checked(args.corpus / "generated/gcode-manifest.csv", MANIFEST)
    args.validator = checked(
        args.corpus.parents[1] / "code/slicing/validate-gcode.js", VALIDATOR
    ).decode()
    rows = list(csv.DictReader(io.StringIO(manifest.decode("utf-8-sig"))))
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = list(pool.map(lambda row: probe(args, row), rows))
    args.out.write_text(json.dumps(results, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
