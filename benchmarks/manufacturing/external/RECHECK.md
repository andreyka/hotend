# Hotend print preparation on 20 external models

**17 December 2026 · Offline follow-up to the [original experiment](README.md)**

Hotend passed its slice checks on **19 of 20** inputs, up from **15 of 20**.
The slicer generated files for the same 19 inputs in both runs. Four rejected
outputs now pass. An additional comparison of print orientations reduced the
total estimate by about half an hour and 4.1 g of PLA.

These are software results on the same development set. Physical print success,
dimensional accuracy on a printer and performance on unseen models remain untested.

## Which changes helped

| Configuration | G-code generated | Passed Hotend checks | Models with unsupported wall islands | Size warnings | Estimated time | PLA |
|---|---:|---:|---:|---:|---:|---:|
| Stock Bambu auto-arrange | 19/20 | — | 4/19 | — | 19.867 h | 419.87 g |
| Previous Hotend | 19/20 | 15/20 | 0/19 | 2/19 | 21.707 h | 458.88 g |
| Updated Hotend, first pose only | 19/20 | 19/20 | 0/19 | 2/19 | 21.697 h | 458.88 g |
| Updated Hotend, selected pose | 19/20 | 19/20 | 0/19 | 1/19 | 21.201 h | 454.78 g |

Totals include all 19 common outputs, even previously rejected ones. The stock
slicer can rotate the input, so comparison with the original bounding box would
be misleading. It also runs without Hotend's print settings verification.
Hotend used support paths on 14 models and stock used none. Estimated print
time remains 6.7% higher and material 8.3% higher than stock. These estimates
exclude the computer time needed to evaluate additional poses.

### Four previously rejected slices

- **Electronics enclosure and rack side wall.** The geometry pass distinguishes
  touching coplanar faces and short, shallow transitions at the bed from
  open-air overhangs. It dropped two unnecessary support requests. If support
  is requested and no support paths appear, verification still fails.
- **Distal shell.** The speed check recognizes first-layer support interface
  as a separate feature and checks its speed against the wall limit. A separate
  ledge test exercises this path in Bambu Studio.
- **Top shell.** A support extended 18 mm beyond the part. The model matched
  its intended position and measured support explained the extension inside
  the allowed clearance. The full footprint still has to clear the bed limits
  and reserved regions. Hotend retains a review warning.

The remaining **Moveo electronics box** required about 253.9 mm per axis in
the selected diagonal pose. The margin left 246 mm. Stock auto-arrange also
failed. Another pose may fit. The evaluation did not resize or split the model.

### Eight second slices, one different decision

The candidate must independently pass verification. The selection rule rejects
new dimension warnings, additional unsupported wall islands, more gaps in brim
coverage or a severe reduction in bed contact before considering cost.
A time or material saving alone must exceed 5%, with no more than a 2% increase
in the other estimate. This comparison is limited to one extra slice.
User preferences, declared fit risks and weak snap features constrain automatic
changes in the native CAD workflow.

- **Main rail.** Returning to the original pose increased estimated contact
  from 180 to 3,255 mm², removed a height warning and shortened the print
  estimate from 74 to 44 minutes.
- **Autodesk calibration part.** The original pose offered 1,956 mm² of contact
  but left five islands without a nearby brim. The selected pose has only
  94 mm² of contact and an estimated 0.26 mm height discrepancy. Review this
  part manually. A calibration print may require a particular orientation.
- **Benchy and NASA wrench.** Both retain brim proximity warnings. Counting
  disconnected wall islands cannot establish adhesion, strength, support
  removal or the quality of a partially supported surface.

## Native CAD checks

The independent placement checker scored the same **11/12** on the original and
updated twelve-case pilot. Both submissions have the same SHA-256. Nine shapes
sliced, two oversize designs were correctly rejected and the long rod remained
blocked by layout clearance.

Two additional CAD probes exercised opposite choices. A plate with a transverse
bore returned to the original pose and retained its layout and plan on a second
slice. An upright block kept the automatic turn. Both respected an explicit
user orientation. An additional thin-wall design failed the minimum-wall check
before slicing. These three probes do not count toward either benchmark.

[Placement grades](results/recheck/after-grades.json) · [Poses](results/recheck/after.jsonl) ·
[Orientation probes](results/recheck/probes.json)

## Separate inspection of 60 archived G-code files

The [OpenGCode v1.0.0](https://github.com/fsprojekti/opengcode-multislicer-corpus/releases/tag/v1.0.0)
files use a virtual Prusa XL. Each input hash and all seven upstream structural
counts matched. The advisory inspector counted **30,122 of 30,122** layer
markers. Repeating the scan produced identical JSON. The older Bambu proof
reader recognized zero layer markers on this set. It remains separate from
the advisory reader so external files cannot provide a print authorization.

| Slicer | Files with model centerline bounds | Markers | Files with nominal model envelope and contact |
|---|---:|---:|---:|
| PrusaSlicer 2.9.6 | 20/20 | 11,095 | 20/20 |
| OrcaSlicer 2.4.2 | 20/20 | 9,513 | 20/20 |
| CuraEngine 5.13.0 | 20/20 | 9,514 | 0/20 |

The Cura files omit bead widths. The reader reports model path centers and
leaves width-dependent measurements unknown. These counts measure coverage.
An independent dimensional reference is still needed to establish accuracy.

## Method and reproduction

All 20 source SHA-256 values match the original evaluation. The same STL
adapter treats each input as one rigid group at its source scale. It supplies
mesh measurements to the product rules and uses the product selection function.
It cannot infer analytic surfaces, fits or design intent. Separate native CAD
checks cover persistence and user overrides. The model generation harness and
CAD-bench were outside this run.

Use the [original setup, source licenses and checksums](README.md#reproduce-offline)
with the current checkout. Use Bambu Studio 02.09.01.70, X2D 0.4 mm, 0.20 mm
Standard, Generic PLA and Textured PEI. The reporting threshold for fixed
poses is over 0.4 mm on X or Y, or over 0.2 mm on Z. After building the
sandbox and examples, use a fresh output directory and run

```sh
"$PY" -B "$EXT/compat.py" "$CORPUS" "$BIN/examples/compat_scan" "$OUT/compat.json"
"$PY" -B "$EXT/paired.py" "$CORPUS" "$BIN/examples/paired_slice" "$OUT/jobs" --compare --jobs 5
"$PY" -B "$EXT/report.py" "$CORPUS" "$OUT/jobs" "$BIN/examples/compat_scan" "$OUT/paired.json"
"$PY" -B -m unittest discover -s "$EXT" -p '*_test.py'
```

To inspect a plain G-code file locally, use `hotend inspect-gcode part.gcode --json`.
The example driver uses the advisory reader by default and the native Bambu
reader with `--proof`. Rejected files are measured only for the comparison.

[Per-model data](results/recheck/paired.json) · [File coverage](results/recheck/compat.json) ·
[Original data](results/paired.json)
