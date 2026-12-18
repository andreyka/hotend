# Plan a design before saving

Ask Hotend to try sizes and show you what the finished part measures. Its
`plan_design` tool runs a read-only study. You can use it before the first
version. The study creates no version and sends no print job.

## Check an assembly layout

Try “Make a pair of guide plates with matching bolt holes. Leave 6 mm
between the plates.” Hotend can choose the other sizes and mark its
assumptions. You can change them later. You never need to write a contract.

For script authors, the following declaration checks the plate spacing in
the assembled pose. Run `plan_design` with `adjust=[]`, `sizes_only=true`
and the default goal before writing geometry. This checks the fixed targets
together, without running the script or moving any slider.

```python
PARAMS = {}
CONTRACT = {"name": "Guide plates", "parts": ["base", "cap"], "requirements": [
    {"id": "base_top", "kind": "position", "part": "base", "axis": "z",
     "bound": "max", "value": 4, "provenance": "guessed"},
    {"id": "cap_seat", "kind": "position", "part": "cap", "axis": "z",
     "bound": "min", "value": 10, "provenance": "guessed"},
    {"id": "space", "kind": "offset", "between": ["base", "cap"],
     "axis": "z", "bounds": ["max", "min"], "value": 6, "provenance": "measured"}
]}
```

The check subtracts the top of the base from the bottom of the cap.
10 − 4 gives 6 mm. Changing the cap seat to 13 mm makes those three
targets incompatible. The planner identifies the conflicting requirements.
Revisit the estimated seat and keep the requested gap. A warning means
the targets agree only within their tolerances. A solver timeout leaves
feasibility open. The study does not infer unprovided dimensions.

Use `["center", "center"]` for the pitch between two envelope midpoints.
A negative result describes displacement in the opposite direction along
the axis. Projected spacing alone cannot establish contact or clearance
between particular faces. Use a local seat probe when that matters.

The build measures the finished solids. Review then compares the targets
with coordinates from the verified STEP and flags missing comparisons or
rounding uncertainty. To check registration separately, review can compare
projected through holes and move one section through an off-center opening.
Use `read_docs` with `portable pattern` for a reusable bolt circle.
Keep collision, entry, travel and print checks separate.

## Lock an outside measurement

Paste these lines into chat without the code fences. Use each lock on its
own line. Replace the example numbers with your measurements.

```text
Plan a rectangular sizing gauge. Each half must span my instrument.
The instrument measures 32 mm with an uncertainty of ±0.2 mm.
Vary the half-width from 20 to 80 mm. Check the complete gauge before saving.
lock instrument = 32 mm
lock dimension span gauge x = 80 +/- 0.02 mm
```

The first lock fixes a measured input. The second asks Hotend to verify
requirement `span` on part `gauge`. The finished solid must measure between
79.98 and 80.02 mm along the model's X axis. Use `x`, `y` or `z`. Both the
target and tolerance must be positive, in millimetres.

Hotend checks the whole part's bounding box in the model frame, including any
protrusions. A passing lock needs the matching measured `dimension` requirement,
part, axis, target and tolerance. A descriptive name alone supplies no location
to measure. Use `through_bore` for a hole, `cavity_min` for interior space or
`outer_max` for a three-axis maximum. The ±0.02 mm in this example is the
allowable **CAD** error. Printer accuracy still needs a physical check.

## Try the study

The designer supplies the following script as `code` with `adjust` set to
`["width"]` and `goal` set to `"min"`. Here `width` is one half of the gauge.
The arithmetic rule covers the instrument. An independent measurement on the
built part checks the full length.

```python
from build123d import Box

PARAMS = {
    "width": {"default": 30, "min": 20, "max": 80, "provenance": "style"},
    "instrument": {"default": 32, "provenance": "measured"},
}
LAWS = {
    "tolerances": {"instrument": 0.2},
    "require": {"room": "width >= instrument"},
}
CONTRACT = {"name": "Gauge", "parts": ["gauge"], "requirements": [
    {"id": "span", "kind": "dimension", "name": "Length", "part": "gauge",
     "axis": "x", "params": ["width"], "value": 80, "tolerance": 0.02,
     "provenance": "measured"},
]}
USE = {"kind": "other", "purpose": "A sizing gauge", "characteristics": [
    {"id": "length", "feature": "span", "part": "gauge",
     "what": "The gauge spans the gap", "proof": {"requirement": "span"}},
]}

def build(p, ctx):
    return {"gauge": Box(p.width * 2, 15, 8)}
```

| Trial | Half-width | Measured X extent | Result |
|---|---:|---:|---|
| 1 | 32.2 mm | 64.4 mm | The narrowest choice allowed by the instrument rule misses the outside target by 15.6 mm. |
| 2 | 47.8 mm | 95.6 mm | Adding the miss overshoots. The two builds show that 1 mm of slider travel changes the extent by 2 mm. |
| 3 | 40 mm | 80 mm | A fresh build meets the outside target. |

The assumed instrument variation affects the formula only. The worker builds
the nominal gauge at each trial. If the script ignores `width` and always
builds a 65 mm block, the measured length never changes. The study stops
without a verified candidate.

## Choose what can move

- `adjust` selects one to six distinct bounded `style` sliders. Fixed inputs,
  unselected controls and saved slider adjustments stay put.
- `goal` defaults to `"nearest"`. It favors fewer changes, then smaller total
  movement relative to the available ranges. For `"min"` or `"max"`, list
  the slider to optimize first. Other selections can move to satisfy the
  [dimension rules](DESIGN_LAWS.md). A later CAD trial may need to move
  away from a formula's optimum.
- `sizes_only: true` accepts just the `PARAMS` and `LAWS` declarations. It
  checks arithmetic without executing the script. Outside locks, geometry,
  assembly and compatibility with saved geometry need a full build.
- The default full study takes a complete model with `USE`. For feedback,
  link a failed extent, position or signed offset to one selected millimetre slider
  using `params`. Hotend can try two more builds within the bounds. Other
  failures may require a design change. An unsuccessful search leaves open
  whether a different design would work.

Review any warnings and unresolved requirements. To keep the candidate, ask
Hotend to carry its chosen settings into `write_model_code` and check the saved
model again. Test real fit separately.

## Reproduce locally

From a [configured checkout](../README.md#quick-start-linux-or-wsl2-ubuntu-2404),
run the sandboxed [integration test](../crates/hotend-core/tests/read_only_tools.rs).
It uses a temporary project and makes no AI provider calls.

```sh
cargo test -p hotend-core --test read_only_tools \
  plan_design_rebuilds_independent_extent_counterexamples_without_saving -- --exact
```
