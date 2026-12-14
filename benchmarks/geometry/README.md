# Offline CAD regression checks

These checks exercise the Hotend CLI, exported solids and optional real slicer.
They require no model provider or printer. They use explicit, short-lived project
directories and never propose or start jobs.

## Reproduce

Use a Linux development checkout with the Hotend Python environment and sandbox
set up. Build the workspace, then run these commands from the repository root.
If the Cargo output directory is customized, use its debug directory below.

```sh
cargo build --locked --workspace
export HOTEND_EVAL_HOTEND="$(realpath "${CARGO_TARGET_DIR:-target}/debug/hotend")"
export HOTEND_PYTHON="$PWD/python/.venv/bin/python"
export HOTEND_PYTHON_SRC="$PWD/python"
"$HOTEND_PYTHON" -B benchmarks/geometry/cad-trial/verify.py
"$HOTEND_PYTHON" -B benchmarks/geometry/check_camera_gauge.py
```

The scripts emit JSON to standard output and exit unsuccessfully on unexpected
results. Use normal Python settings with assertions enabled. With a supported
Bambu Studio installation and profiles configured as described in the
[slicer guide](../../crates/hotend-slicer/README.md), also run

```sh
"$HOTEND_PYTHON" -B benchmarks/geometry/cad-trial/slice_trial.py
```

The optional test checks all eight part exports and the nominal camera gauge
before slicing with a 0.4 mm X2D profile, generic PLA and textured PEI.
For an extracted AppImage whose binary cannot find its bundled libraries, set
`HOTEND_BAMBU_STUDIO` to its AppRun launcher and `HOTEND_BAMBU_PROFILES` to its
resources/profiles directory. Slice summaries are estimates. The test discards toolpaths.

## Evidence and limitations

The design prompts come from four [public CAD-bench tasks at f1084c3](https://github.com/CAD-bench/cad-bench/tree/f1084c3d345f859ba48a4bd9d5c95bccca7dcb46/dataset).
The candidate programs and the independent reference constructions were written separately
from the specifications. The filenames are the public task IDs. The STEP fixtures are
our exports. No upstream solution or verifier files are required. Treat these tasks
as known development examples. Keep them separate from blind evaluations of a model.

| Part | Parameter change | Expected geometry |
|---|---|---|
| Slotted plate | Inner X offsets ±20 to ±17 mm | Four inner bores move. The slot remains 50 mm end to end. |
| Stepped block | X offsets ±15 to ±16 mm | The bores shift without changing the three step profiles. |
| Flange | Bolt circle diameter 30 to 32 mm | Four bores move. The central bore stays fixed. |
| Ring | Bolt circle diameter 40 to 38 mm | Six bores move. Inside and outside diameters stay fixed. |

Each edit preserves volume and bounding dimensions. The test rebuilds the originals
and variants, checks their analytical volumes and compares them with fresh and
archived solids using the [STEP verifier](../../docs/STEP_FIDELITY.md).
Eight comparisons must match, and each edited part must fail against the original
reference. An export with shifted bores can overlap the reference by more than 96%.

The [through-hole tests](../../docs/FEATURE_MEASUREMENT.md) check each mounting
hole against dimensions supplied separately from the CAD program. There are 22
nominal and 22 edited positions. All 44 should pass against their own drawings.
Applying the nominal positions to the edits must reject exactly 18 moved holes
and still accept the four unchanged holes in the slotted plate.

```sh
(cd python && .venv/bin/python -m pytest -q tests/engine/test_engine_bore.py)
```

The [camera fixture](camera_gauge.py) checks clearance for an 80 × 130 × 10 mm body
with square corners and a flush 25 × 80 × 4 mm camera bar. The nominal gauge and
four combinations of scoop and wall limits must pass. The two invalid controls
move the camera window by 4 mm and increase the inner corner radius to 5 mm.
The open gauge does not establish retention or protection.

These are deterministic engineering checks. For provider-backed conversations,
see the [agent evaluation protocol](../../python/hotend_agent/EVALS.md).
