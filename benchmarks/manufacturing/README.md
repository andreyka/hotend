# Print preparation pilot

This is a small development regression suite. The inputs are 12 original designs,
including one long rail twice in different poses. They were chosen to expose
placement and clearance issues. No generative model or printer is called.

## Support material

The [support evaluation](holdout/RESULTS.md) pairs a frozen set of 12 new CAD
inputs with the prior build. Its inputs are independent of the placement pilot.
The separate orientation probes include two shapes with high and low ledges.

## External comparison

The [OpenGCode recheck](external/RECHECK.md) compares stock Bambu Studio,
Hotend orientation and Hotend print settings on 20 outside models. It also
checks 60 archived G-code files. Its results are separate from the 12-case pilot.

## How to reproduce

The [public dataset](https://huggingface.co/datasets/Avkov/FDM-Placement-12)
provides meshes and a standalone checker. For geometry alone, download the dataset
and either set of poses from the [results](https://hotend.dev/benchmarks/#manufacturing).
Run `python3 verify.py /path/to/poses-development.jsonl` from the dataset directory.
A non-perfect result exits 1. The examples are worked solutions, separate from the
poses reported by Hotend.

For the full offline comparison, use Linux and the [setup instructions](../../README.md).
Use the original 0.1.4 Linux payload, the pinned unpacked Bambu Studio 02.09.01.70,
the same system profiles for both runs and a fresh output directory. Run from the
source revision being measured. Use absolute paths for the two environment variables.

```sh
cargo build --locked --bin hotend
work=$(mktemp -d)
python/.venv/bin/python -B benchmarks/manufacturing/pilot/export.py "$work/pilot"
python3 -B benchmarks/manufacturing/run.py "$PAYLOAD" --slicer "$STUDIO" --out "$work/base.json"
python3 -B benchmarks/manufacturing/run.py "$PAYLOAD" --slicer "$STUDIO" \
  --cli "${CARGO_TARGET_DIR:-target}/debug/hotend" --out "$work/current.json"
python3 -B benchmarks/manufacturing/report.py "$work/pilot" "$work/base.json" \
  "$work/current.json" "$(git rev-parse HEAD)" "$work/report"
```

The runner verifies the archive digest, extracts disposable copies and updates only
the CLI and Python engine for the candidate. It checks the slicer version, material,
plate, settings proof, positive layer and time counts and the output file digest.
One task gets one build and one slice. A successful slice submits its actual plate
transform. A refused slice submits a block. Unexpected failures abort publication.
The independent checker consumes the original STL and the saved transform. Even a
sensible manufacturing refusal loses a geometry point when the bare part fits.
The two impossible examples each have two mesh vertices farther apart than the
diagonal of the usable volume. An arbitrary refusal cannot earn that point.

## What Hotend measures

- Placement preserves CAD geometry. Existing 0° and 90° placements are preferred.
  For other angles the convex hull proposes a pose, then the solid bounds and
  printer limits decide. Layout reserves padded rectangles and retries free space
  around exclusions. It does not nest interlocking parts. Existing rejected
  versions need a rebuild to run the new checks.
- A verified Bambu slice can report approximate model contact on a 1/6 mm grid.
  When a brim exists, patches at least 1 mm² without a brim within about 0.6 mm
  are flagged for review. An isolated contact may be intentional.
- A separate 0.5 mm grid checks disconnected model regions spanning at least
  eight wall cells. It looks for material underneath or nearby support within the
  planned gap. A connected region can still have unsupported edges. Removal,
  trapped supports, actual adhesion and warping remain unmeasured.
- The envelope includes nominal line widths and the highest model extrusion.
  For multiple parts, only unambiguous matches by XY centre are compared.
  Differences larger than a nozzle width in XY or a layer in Z, plus 0.01 mm
  rounding allowance, suggest inspection. This is a screening rule. It cannot
  verify individual bores, clearances, bead shape, shrinkage or final fit.
- The scanner bounds memory and work. Unknown measurements stay unavailable.
  The new notices never override existing reach, temperature or delivery checks.

The pilot reports software outcomes on one printer profile. A larger evaluation
should freeze unseen shapes, record slicer-only baselines, check fidelity separately
from preparation efficiency and measure physical fit and repeatability on hardware.


## Orientation regression checks

With the same payload, slicer and build as above, run the separate probes with

```sh
python3 -B benchmarks/manufacturing/run.py "$PAYLOAD" --slicer "$STUDIO" \
  --cli "${CARGO_TARGET_DIR:-target}/debug/hotend" --orientation-checks-only \
  --out "$work/orientations.json"
```

One test retains the turn, one restores the original pose and two compare support use. Check that the
selected layout and plan persist on reslicing, a user-specified axis takes
precedence, and a thin wall still prevents slicing. These probes stay outside
the 12-case score.
