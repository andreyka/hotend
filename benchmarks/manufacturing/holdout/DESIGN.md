# Twelve new CAD parts for offline print preparation

Frozen on 17 December 2026, before collecting slicer outcomes on these parts.

The SHA-256 of the exact bytes of [cases.json](cases.json) is
`db28c48fea6a7ca56c64ae3d38af2ad8f82396d35aec3253d3ea937c8d508c8a`.

## Design

These original solids cover ordinary mounting, storage, motion and routing
features. Some have broad, flat bases and open tops. Others have lateral bores,
overhanging lips, opposing shelves, intersections or restricted cavities.
An alternative orientation can reduce the need for support on some shapes.
The set includes no expected support settings, scores or preferred orientations.

An independent author created the inputs for this comparison without reading
the proposed support policy or looking at slice results. During construction,
the author checked CAD validity, solid count, bounding box and positive volume
with build123d. Each input produced one valid solid. These checks do not
establish printability, physical strength or suitability for service.

## Reproduction

The JSON array contains twelve records. Each `id` is unique. The `intent`
describes the part for inspection and the `body` supplies the function body in
millimeters. Use the exact local file after verifying its digest. Build a
source string for Hotend's sandbox with

```python
source = (
    "from build123d import *\nPARAMS = {}\n"
    "def build(p, ctx):\n"
    + textwrap.indent(case["body"], "    ")
    + "\n"
)
```

Run both frozen revisions on all twelve inputs with identical printer,
material, plate, nozzle and slicer settings. Keep the source scale and allow
automatic placement. Preserve blocked jobs, missing measurements and warnings
in the report. Compare filament and print time for paired, measured outputs.
Compare dimensional deviation, model contact and unsupported regions alongside
material use. A blocked job has no savings to credit.

This is a small, purpose-built engineering holdout. Once the outcomes have
been reviewed, treat it as a regression suite. Use fresh designs to evaluate
later policy changes independently.

## Run the frozen inputs

Use Python 3.11 or later on Linux, the original pinned 0.1.4 payload and the
unpacked Bambu Studio 02.09.01.70 directory. Use a fresh output directory for
each arm. Build the CLI, sandbox and profile helper from the same checkout
as the Python engine. Set BASE and CURRENT to the two Linux source roots,
each with its own built binaries. Supply absolute paths.

```sh
D=benchmarks/manufacturing/holdout
python3 -B "$D/evaluate.py" "$PAYLOAD" "$STUDIO" "$BASE/target/debug" "$BASE/python" "$OUT/before"
python3 -B "$D/evaluate.py" "$PAYLOAD" "$STUDIO" "$CURRENT/target/debug" "$CURRENT/python" "$OUT/after"
python3 -B "$D/compare.py" "$OUT/before/results.json" "$OUT/after/results.json"
python3 -B -m unittest discover -s "$D" -p 'test_*.py'
```

The runner checks the input digest, slicer version, material, printer, plate,
archive hash and settings proof. Each worker has its own temporary installation.
The raw outputs stay in the specified folder. Only derived measurements and
the input programs are included here. OpenGCode uses its separate STL adapter
and the same orientation selector. See the external evaluation in the repository
for its four controls and corpus download checksums.
