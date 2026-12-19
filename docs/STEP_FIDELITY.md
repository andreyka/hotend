# Comparing a design with a reference part

Use this offline comparison when there is a single correct solid or assembly for a
specified parameter setting. Provide **trusted local STEP files** exported in the same
millimetre coordinate frame. The evaluator parses native CAD files on the development
machine. It does not execute model scripts, call a model, operate a printer or send data.

From `python/` in a development checkout, run

```sh
uv run python -m hotend_agent.eval_reference reference.step candidate.step \
  --max-displacement-mm 0.01 --max-error-mm3 0.01
```

The defaults shown are strict numerical tolerances for reproduction. Specify them
before the comparison. They do not predict printer accuracy. Stdout is JSON. Exit
status 0 means pass, 1 means mismatch or unreadable geometry, 2 means bad arguments.

## What the numbers mean

* `max_bound_error_mm` measures the largest difference across the six world-space
  bounding planes. It says nothing about the position of an internal hole.
* `missing_mm3` measures reference material absent from the candidate. `extra_mm3`
  measures candidate material absent from the reference. **Each** must meet the
  volume limit. Equal total volumes cannot cancel a shifted cutout.
* `iou` is the intersection volume divided by the union volume. It is useful for
  comparing error magnitude. A tiny misplaced connector can still make a part
  unusable even with high overlap.
* Parts must have the same solid count, with a unique matching solid by greatest
  overlap. The comparison also limits the material that changed owners at assembly
  seams. File order and construction history may differ. Crossing solids, ambiguous
  matches, invalid geometry and failed booleans fail the comparison.

No automated alignment, rotation or scaling is applied. The evaluator uses OCCT
solid intersections. Results depend on numerical precision. Limits are 64 solids
and 128 MiB per STEP file. Geometry comparison alone cannot establish editability,
assembly sequence, strength, physical fit or finish.

## Check the working axis in Hotend

Interactive STEP readback can also replay a saved [interface requirement](ASSEMBLY_FRAMES.md#should-the-shaft-turn-with-the-hub)
on the imported parts. Check both the comparison and the verdict. A file can
match a design that already missed its target.

For example, an 8 mm round pin can sit 0.05 mm off center in an 8.2 mm bore.
Rotating it about a line 2 mm away from the bore can drive it into both sides
of the wall. Those collisions alone cannot establish a keyed connection.

When Hotend finds one pair of nested, parallel cylindrical walls outside its
usual coaxial journal check, it compares the declared rotation axis with both
measured axes. If it agrees with neither, the rotation remains unverified.
The `axis_conflict` measurements report both centers halfway along the overlap,
their distances from the requested line in millimeters and the angle between
the requested line and the bore axis in degrees. The same check runs at build
time. It needs continuous cylindrical patches wider than half a turn on both
parts. Multiple possible pairs, interrupted walls and noncylindrical pivots
fall outside this additional check.

## Testing a parameter family

1. Independently draw the expected solids at nominal settings and at each endpoint.
   Include a coupled corner where two controls compete for space. Keep these parts
   out of the design agent's inputs.
2. Build the candidate in Hotend's sandbox. Save each selected version's STEP with
   its actual parameter values. Compare each export against the corresponding
   reference in the same pose. Keep every failure, including missing exports.
3. Include a negative control such as a translated notch with unchanged overall size
   and volume. For functional clearances, specify the entire occupied body and
   its insertion path. Add `keepout_box` for each offset feature and every part
   it passes. Use `cylinder_min` for round seats that require a floor and rim.
4. Shape differences may be desirable for open-ended design tasks. For these, use
   [the design briefs](../python/hotend_agent/EVALS.md), geometry probes and a
   review of standard and section views. Record unsupported assumptions separately.

Run the analytic and independent export regressions with

```sh
uv run pytest -q tests/agent/test_eval_reference.py tests/engine/test_parametric_family.py
```
