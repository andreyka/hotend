# Verifying a through hole

Use `through_bore` for an axis-aligned round hole through a named part. Give the
coordinates and diameter from the drawing or the maker. Declare one requirement
per hole with a stable ID. Keep the expected locations independent of the code
that cuts the bores, including when sweeping parameters. Every coordinate and
distance is in millimetres in the assembled model frame.

## Example

A 6 mm plate needs a 4.5 mm through hole at X = 8, Y = 0. The midplane is Z = 0.
Moving the slider in this example is a negative test. A position change of 1 mm
leaves total volume and outside dimensions unchanged but fails the requirement.

```python
from build123d import Box, Cylinder, Pos

PARAMS = {"x": {"default": 8, "provenance": "measured"}}
CONTRACT = {"name": "Mount", "parts": ["plate"], "requirements": [
    {"id": "bolt", "kind": "through_bore", "part": "plate", "axis": "z",
     "center": [8, 0, 0], "diameter": 4.5, "length": 6, "min_wall": 2,
     "provenance": "measured", "params": ["x"]}]}
USE = {"kind": "other", "purpose": "locates a bolt", "characteristics": [
    {"id": "mount", "what": "The shank passes through the plate",
     "feature": "bore", "part": "plate", "proof": {"requirement": "bolt"}}]}

def build(p, ctx):
    plate = Box(36, 24, 6) - Pos(p.x, 0, 0) * Cylinder(2.25, 8)
    return {"plate": plate}
```

| Field | Meaning |
|---|---|
| `part` | The printed part the hole penetrates. Repeat on each part of an assembly. |
| `axis` | `x`, `y` or `z`. Defaults to `z`. The hole is checked from both ends. |
| `center` | [X, Y, Z] midpoint of the required straight section. |
| `length` | Length over which the full straight wall must exist. Exclude wider counterbores and chamfers. |
| `diameter` | Finished CAD diameter. Include intended clearance in this value. |
| `tolerance` | Maximum absolute error of the diameter. Defaults to 0.01 mm. |
| `position_tolerance` | Maximum radial offset of the centre, perpendicular to the axis. Defaults to 0.01 mm. |
| `min_wall` | Minimum radial material surrounding the cut along the whole straight section. Defaults to 0.1 mm, a geometric check only. |

Diameter, length and wall must be at least 0.001 mm. The nominal centre must
remain inside the smallest permitted bore. A `guessed` target still returns a
question, even if the hole happens to fit that guess.

## What gets checked

1. Extract inward cylindrical faces from the exact solid, accounting for the
   orientation of the surface. Measure the transverse centre and diameter
   before rounding for display. Compute radial offset and signed diameter error
   independently. A positive diameter error means the cut is too large.
2. Intersect the full measured passage with the part, extending beyond both
   ends of its bounding box. A shoulder, hidden web or blind end blocks it,
   including outside the declared straight section.
3. Subtract the part from a complete annular gauge around the measured bore
   over the specified straight section. A side opening, slot or missing wall
   leaves a gap. The two solid tests inset coincident surfaces by 0.000001 mm
   for kernel precision. A failed CAD operation cannot yield a passing row.

The contract row preserves the expected values and reports `measured_center`
at the requested axial station, `measured_diameter`, `offset_mm` and
`diameter_error_mm` when a candidate wall exists. The measured centre's axial
coordinate is the evaluation plane. It does not locate the ends of a cut.
An off-axis surface can supply a suggested adjustment only when its diameter
is within tolerance and its axial span overlaps the requested straight run.
This avoids treating an unrelated small groove as a shifted hole. Confirm
the intended feature before applying an offset to a multi-hole part.

On further checks the row reports `through`, `wall_complete`, and bounds for
an obstruction or missing material when available. A missing field leaves
that step unverified.

This verifies the straight passage in one part. Verify head seating, thread
engagement, surrounding parts, fastener approach, load capacity and actual
printed tolerances separately. Angled holes, blind holes and polygonal
approximations do not satisfy this check. An extra unrequested hole needs
a separate geometry comparison, such as [STEP verification](STEP_FIDELITY.md).

## Changing the clearance around a shaft

For a 7 mm shaft and a 0.2 mm **radial** gap, the bore should measure
7.4 mm. Increasing that gap to 0.3 mm calls for a 7.6 mm bore with the
same shaft, axis and straight length. A diametral gap already includes
both sides. Only double a radial gap.

When a bore passes, its result can include `data.mating_shaft`. Hotend
looks for a single other part with a complete, coaxial exterior cylinder
that covers the straight run. It uses the actual hole axis, even when that
axis differs slightly from the drawing. A second occupant can make the
match ambiguous. A flat, cross-hole or split surface may leave the mate
unidentified. A successful bore check still describes the hole in its host.

For a clearance change, the saved assembly can provide the shaft diameter.
A design that prints only the sleeve can instead link the measured shaft
diameter and the radial clearance to the bore. The old diameter must agree
with that relationship. The new design cannot redefine the shaft to justify
a different gap.

For gears, Hotend also samples the bore at the working plane. A difference
in diameter may be intentional on a stepped shaft. Check the shoulder and
mounting positions. A local section alone cannot establish full engagement,
torque transfer, or clearance along the entire joint.

## Regression tests

Run `uv run pytest -q tests/engine/test_engine_bore.py` from `python/`.
The tests include a real worker build, slider sweep, STEP readback and the
[four archived designs](../benchmarks/geometry/README.md). They inspect the
hole patterns against separately specified coordinates on the nominal and
edited STEP files. Reapplying the original dimensions to the edited files
must identify each moved bore, including all six on the bolted ring.
