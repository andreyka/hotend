# Printed screw and sleeve fit trials

Ask Hotend for `threaded pair` with `read_docs`. The [complete recipe](../python/hotend_fit/recipes/threaded_pair.py) makes two short custom parts. It checks them in their engaged pose, then moves the sleeve aside so both pieces can be inspected and printed separately. Both axes point up.

The starting diameter is 14 mm, pitch 4 mm and length 8 mm. These are editable design choices. For an existing mate, first identify the hand, number of starts, pitch, major and minor diameters, profile and useful engagement length. A nominal diameter alone cannot identify a thread. Use a standards-based component for a specified commercial thread. These profiles have no ISO, ACME or other standard tolerance designation.

## Designing a pair

Use the [thread helpers](../python/hotend_fit/threads.py) inside a model `build(p, ctx)`. This example returns the parts in place. Keep separate printed parts in their own named solids.

```python
from hotend_fit.threads import ThreadSpec, check_pair, threaded_pair

def build(p, ctx):
    spec = ThreadSpec(major=14, pitch=4, length=8, depth=0.9,
                      crest=0.9, angle=100, starts=1, hand="right")
    fit = ctx.fit.clearance("loose", spec.major)
    parts = threaded_pair(spec, fit, wall=3)
    check_pair(parts, spec, fit, wall=3)
    return parts
```

All lengths are in millimetres. The axis is +Z. At the bottom face a crest is centred on +X.

* `major` is the nominal outside diameter. The nominal root diameter is `major - 2 * depth`. For a single uncompensated external shape use `threaded_rod(spec)`.
* `pitch` separates adjacent crests along the axis. `lead = starts * pitch` gives the travel per revolution. `spec.travel(degrees)` gives the signed Z displacement of the rod for a rotation about +Z with the sleeve fixed. A two-start left-hand thread with 3.25 mm pitch moves -1.625 mm for +90 degrees.
* `crest` is the flat axial tooth width. The symmetric flanks have included angle `angle` in degrees. Tooth width at the root is `crest + 2 * depth * tan(angle / 2)`, which must be less than the pitch to leave a root land. The recipe uses an open angle and flat lands for upright printing.
* Use one to eight whole starts. The builder accepts lengths from one pitch to twelve revolutions. For a full turn of engagement allow at least one lead plus the desired travel. Longer sweeps take more time to mesh and check.
* `wall` is the radial wall beyond the widest part of the bore. Use `loose` or `slide` clearance for two printed parts in XY. The rod loses `peg_delta` in radius and the bore gains `hole_delta`. Both the drawn radial gap and the target for the printed gap must be positive and smaller than the depth. Negative printer offsets can hide a loss of engagement if only the drawing is checked.

## Asymmetric flanks and groove relief

For a buttress-like profile use `flank_runs=(rise, fall)` in place of a
custom included angle. The two entries are axial distances in mm, first
from root to crest and then back to root, walking along +Z. Changing hand
preserves the steeper side. With `pitch=4`, `depth=1.2`, `crest=0.8` and
`flank_runs=(1.6, 0.4)` the root land is 1.2 mm. With two starts the
lead is 8 mm. The [recipe](../python/hotend_fit/recipes/threaded_pair.py)
includes the complete alternative specification.

A small radial allowance can still leave a steep flank with very little
space. Pass the same optional `flank_relief` in mm to `threaded_pair` and
`check_pair`. It widens the groove on each side and increases axial play.
For example, 0.05 mm per side takes 0.1 mm out of the available female
land. Keep that land positive. Compare measured separation, radial
engagement and play before choosing a value. Print a short sample if fit
matters.

## What the check measures

Run `check_pair` on the bare, coaxial solids before adding a head, lead-in, extra features or print spacing. It probes each start at several heights and adds probes on the relieved flanks when requested. It compares the root, crest, both flanks, outer sleeve and radial gap with the requested dimensions to within 0.01 mm. This is a CAD comparison tolerance. The shortest 3D separation, measured separately, can be smaller than the radial gap on a flank. The check compares the smallest sampled rod crest radius with the largest sampled sleeve tooth radius. It rejects a loss of radial engagement or clearance in the CAD samples or after nominal printer correction, even within the profile tolerance. On success it returns sample count, largest profile error, radial gap range, sampled radial engagement and separation. A mismatch raises `ValueError`.

The probes sample one pose. They do not establish continuous travel, printed fit, wear resistance or strength. Hotend keeps the unverified fit warning because no feature card covers the joint. The tests exercise a STEP round trip, a coupled rotation and translation, and incorrect geometry. Run them from `python/` with `.venv/bin/python -m pytest tests/fit/test_threads.py`.

## Before making the full part

1. Inspect the layer preview for missing lands, supports inside the bore and first-layer spread. Print the short pair separately in the intended material, orientation, nozzle and layer height.
2. Remove loose strands and check both entries. Start the parts squarely with light finger pressure. Stop if the pair binds. Check for a first-layer lip, rough flanks or mismatched lead and hand before changing clearance.
3. Mark the parts and check the axial travel over a turn where length permits. Check for rocking, skipping and binding across the intended engagement. Record the material and settings. Recheck the printer dimensional calibration and repeat the trial after changing the fit or profile.
