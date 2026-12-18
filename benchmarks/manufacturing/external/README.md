# Hotend print preparation on OpenGCode

**17 December 2026 · Historical baseline**

[Read the follow-up measurements](RECHECK.md) for the current comparison,
the advisory G-code inspector and the updated commands. To reproduce the
original results below, use revision `346d5c1`, which added these drivers.

Hotend reduced the number of models with unsupported wall islands from four
to zero. It also reduced bed contact on two flat parts by over 94% and blocked
four generated files from reaching handoff. The most promising change is to compare the original
pose with the proposed one after slicing and preserve the original when it wins
on support needs, contact, dimensions and resource use.

This is a component comparison on all 20 external STL inputs in the
[OpenGCode MultiSlicer Corpus v1.0.0](https://github.com/fsprojekti/opengcode-multislicer-corpus/releases/tag/v1.0.0).
Hotend supplies orientation and print settings. Bambu Studio 02.09.01.70 generates
every new slice. No physical print, paid inference, CAD generation or Meshy run was
performed. The results do not estimate physical print success or establish a ranking.

## Same printer, material and input scale

Each source got one attempt per configuration. Time and material are Bambu estimates
for all 19 models that produced G-code in every configuration, including rejected
outputs. The table counts models with at least one unsupported wall island using
the same Hotend G-code scanner on all four configurations.

| Configuration | G-code produced | Models flagged | Total time | PLA | Models with support paths |
|---|---:|---:|---:|---:|---:|
| Stock, original STL and Bambu auto-arrange | 19/20 | 4/19 | 19.87 h | 419.9 g | 0 |
| Stock, original pose centered in 3MF | 19/20 | 4/19 | 19.84 h | 419.3 g | 0 |
| Stock, Hotend pose centered in 3MF | 19/20 | 2/19 | 18.51 h | 419.0 g | 0 |
| Hotend pose and print plan | 19/20 | 0/19 | 21.71 h | 458.9 g | 14 |

- Orientation changed which face was down on 11 of the 19. Against the fixed
  centered control it saved 6.7% in estimated time and reduced the number of
  disconnected unsupported wall islands from seven to two. It introduced one
  new flag on the underarm model.
- The full plan added 9.3% estimated time and 9.3% PLA over native auto-arrange.
  It requested support on 16 models. The number of modeled contact patches and
  unsupported islands is a screening signal. Even a zero count can miss a partial
  overhang, trapped support, poor adhesion or warping.
- The gripper's estimated first-layer contact rose from 17 to 717 mm². On the
  main rail it fell from 3,255 to 180 mm² and estimated time rose 71%. On the
  Autodesk artifact contact fell from 1,961 to 94 mm² and time rose 42%.
  Those two turns also produced model-height differences of 0.22 and 0.26 mm
  respectively, over one nominal layer. A calibration artifact may depend on
  its original print direction. A faster toolpath alone is insufficient.
- In a second run, the stock, pose and planned configurations repeated all 60
  decisions and all accepted layer counts. This tests repeatability on these
  files. The centered control was added to the second run. Results below use
  that run. Times can vary slightly between slices.

## What Hotend would hand back

**15 of 20 planned jobs passed the slicer integration checks.** Four of the 15
carried further review hints, two about dimensions and two about brim proximity.
The stock configuration does not undergo Hotend's plan proof. Its 19 outputs
cannot be interpreted as 19 verified or physically successful prints.

| Input | Why no planned handoff | What to investigate |
|---|---|---|
| Moveo electronics box | Bambu failed auto-arrange. The selected diagonal still needed about 253.9 mm in each direction with only 246 mm available inside Hotend's margin. | Explain clearance. This does not prove all orientations impossible. |
| Electronics enclosure | Support requested, zero support paths | Touching mesh components at the same height can appear to be suspended faces. Distinguish coincident undersides from open air. |
| Rackstack side wall | Support requested, zero support paths | Compare short curved transitions against the actual slicer threshold before requesting support. |
| Amazing distal shell | First layer contains Support interface, absent from the verified speed table | Validate speeds on different material and process profiles before accepting that feature. |
| Amazing top shell | A support extends 18 mm beyond the model on Y, over the 15 mm position allowance | The model alone stayed within 0.2 mm of its planned bounds. Separate the model-position check from whole-toolpath bed and exclusion checks. |

The pose-only control also refused the Autodesk output on the position check.
Rejected files were scanned for research only. No check was waived. See [the per-model measurements](results/paired.json).

## Reading G-code from other slicers

The original corpus uses a virtual Prusa XL and different settings from the
Bambu run. Its 60 archived outputs are a separate parser coverage test. Every
file matched its SHA-256 and the seven upstream structural counts, with
1,661,638,853 bytes and 54,365,352 lines in total. Hotend's Bambu-specific
proof scanner completed all 60 byte streams but recognized zero layer markers
and returned no spatial evidence. This does not test other Hotend importers or
the slicers' own ability to generate printable G-code.

| Source | Files | Reference markers | Native spatial results | Diagnostic spatial results |
|---|---:|---:|---:|---:|
| PrusaSlicer 2.9.6 | 20 | 11,095 | 0 | 9 |
| CuraEngine 5.13.0 | 20 | 9,514 | 0 | 0 |
| OrcaSlicer 2.4.2 | 20 | 9,513 | 0 | 2 |

An experimental in-memory translation of standalone comments recovered all
30,122 layer markers. It assumes the first layer starts after startup and leaves
machine commands unchanged. The 11 spatial results establish availability only.
They have no independent measurement of accuracy and confer no print eligibility.
Twenty Cura files lacked width tags. Among the remaining misses, 22 files
encountered arcs over the 1,000 mm radius limit and seven exceeded the one-million
subdivision budget. A useful follow-up is a bounded arc approximation with an
explicit error tolerance. Preserve unknown dimensions when line width is missing.

[Native reads](results/compat.json) · [Comment experiment](results/compat_tags.json) ·
[Arc accounting](results/compat_arcs.json)

## Method and limits

Hotend revision be28822b3f3560aea2ccd6679125bf35a32e776b. The benchmark drivers
are separate from product code. The profiles were Bambu Lab X2D 0.4 nozzle,
0.20mm Standard, Generic PLA and Textured PEI. Stock jobs apply only the selected
plate type. The two oriented configurations use byte-identical 3MF inputs.
The same sandboxed Bambu Studio adapter runs all four configurations. The
unaltered STL goes to Bambu auto-arrange with no Hotend pre-placement veto.
A fixed 3MF control isolates changes caused by orientation. Dimensions are checked
only for fixed poses because native arrange can rotate objects. The reporting
threshold is 0.4 mm XY or 0.2 mm Z. Model path widths are nominal.

The STL adapter reads source coordinates as millimeters and omits zero-area
facets as recorded in the results. It treats each file as one rigid group. It
aggregates coplanar triangle candidates, uses Hotend's orientation score and
checks a diagonal for the selected pose if needed. It centers one object and
checks planned clearance. It does not run the full CAD layout search, rebuild
analytic faces, infer design intent or infer wall thickness, bore types or
declared fits. The planner uses the normal rules with no prior history. Results
apply to this adapter, with mesh seams a known source of error.

## Reproduce offline

Download the [upstream release](https://github.com/fsprojekti/opengcode-multislicer-corpus/releases/tag/v1.0.0)
and verify its ZIP SHA-256 before unpacking.

    3b2cd14c13f765638bb59e4d8f4c9dac31abd6bd03b37d0f249b8971e2747a0a

The [source attribution and per-model licenses](https://github.com/fsprojekti/opengcode-multislicer-corpus/blob/43b42ee435edf03afd8153864b2be8524781726b/data/corpus/ATTRIBUTION.md)
apply to the corpus. This folder includes measurements and code only.

From the Linux checkout with Hotend's Python environment, Node 18+, Rust and
the pinned Linux Bambu Studio distribution, set CORPUS to the extracted
data/corpus directory, HOTEND_BAMBU_STUDIO to the absolute AppRun path
and OUT to a fresh directory. The examples expect the same debug build folder
as the sandbox and profile helpers. The measured environment used Python 3.13.6,
Rust 1.93.1 and Node 18.19.1.

    export PYTHONPATH="$PWD/python" OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
    EXT=benchmarks/manufacturing/external
    PY="$PWD/python/.venv/bin/python"
    BIN="$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")"
    export HOTEND_SANDBOX_BIN="$BIN/hotend-sandbox"
    mkdir -p "$OUT"
    cargo build --locked -p hotend-sandbox --bin hotend-sandbox
    cargo build --locked -p hotend-slicer --bin hotend-profile-flatten --examples
    "$PY" -B "$EXT/compat.py" "$CORPUS" "$BIN/examples/compat_scan" "$OUT/compat.json"
    "$PY" -B "$EXT/compat_tags.py" "$CORPUS" "$BIN/examples/compat_scan" "$OUT/compat_tags.json"
    "$PY" -B "$EXT/compat_arcs.py" "$CORPUS" "$OUT/compat_arcs.json"
    "$PY" -B "$EXT/paired.py" "$CORPUS" "$BIN/examples/paired_slice" "$OUT/jobs"
    "$PY" -B "$EXT/report.py" "$CORPUS" "$OUT/jobs" "$BIN/examples/compat_scan" "$OUT/paired.json"
    "$PY" -B -m unittest discover -s "$EXT" -p '*_test.py'
