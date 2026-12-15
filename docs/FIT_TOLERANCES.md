# Checking a fit over calibration tolerances

An 80 mm printed peg can bind in a purchased sleeve even when the central estimate
looks comfortable. With the default 0.4 mm nozzle profile and `k = 2`, a sliding fit
aims for 0.23 mm per side. The resolver draws 0.14 mm per side. The predicted
printed gap ranges from **−0.01 to +0.47 mm**. The slide class requires at least
+0.05 mm, so this drawing fails the tolerance check.

The tightest case combines a +0.11 mm peg offset with −0.001 XY shrinkage
(0.1% expansion). Both effects make the peg larger. Increasing both calibration
values together would miss this case.

## Use the resolver

Inside `build(p, ctx)`, request the fit by class, nominal size in millimetres
and the sides that this printer makes.

```python
fit = ctx.fit.clearance("slide", 80, printed_hole=False)
peg_diameter = fit.nominal - fit.diametral
report = ctx.fit.robustness(fit)
```

Use `fit.gap` per side, or `fit.diametral` across both sides, when only the peg
is printed. For a printed hole around a purchased peg, use `printed_peg=False` and
add `fit.diametral` to the nominal diameter. For two printed parts, add
`fit.hole_delta` to the hole radius and subtract `fit.peg_delta` from the peg radius.
Choose `axis="z"` for a gap along the build direction. Two purchased parts have
no printer correction and the resolver rejects that request.

The report describes **one fixed drawing**. It does not change the model.

| Field | How to use it |
| --- | --- |
| `ok` | Both printed limits are within the class or datasheet window. |
| `printed` | The smallest (`tight`) and largest (`loose`) predicted gaps per side in mm. A negative gap means interference. |
| `window` | Inclusive limits on the printed gap. A null endpoint is unbounded. |
| `witnesses` | The calibration values that cause each failing extreme. Offsets are mm per side. Shrink values are fractional changes, positive for contraction. |
| `drawn_limits` | Minimum and maximum drawn gaps in mm per side that would satisfy the window over the whole calibration range. |
| `feasible` | A fixed gap exists under these assumptions. When false, the minimum exceeds the maximum. |
| `offsets_provenance`, `target_provenance` | Whether process data or the fit target still rests on guesses. |

For the sleeve above, `feasible` is true and `drawn_limits` is `[0.20, null]`.
That figure diagnoses which constraint fails. Keep dimensions tied to the resolver.
Check the actual sleeve, print a representative gauge, and reassess the fit
class against the required play. A looser class may allow too much movement.

When `feasible` is false, shifting the target alone cannot solve the problem.
For instance, two printed sides with the default XY offsets span 0.32 mm of
variation, while a press fit allows only 0.14 mm. Check repeated prints to
estimate variation, improve process consistency, or change the joint to tolerate
more variation. Recheck against the same functional requirements. Reducing `k`
only narrows the range being checked.

## How the bounds are computed

Each calibration quantity ranges independently from its measured value minus
`k` times its spread to that value plus `k` times its spread, clipped to the
table's plausible limits. The nominal case uses the central values. Let `H`
and `P` be the hole and peg offsets and `S` be the relevant fractional shrink
multiplied by half the nominal size. For a drawn gap `d` the printed gap is
`d - correction`.

| Printer makes | XY correction | Z correction | Tightest corner |
| --- | --- | --- | --- |
| Both sides | `H + P` | 0 | Largest offsets. Shared shrink cancels. |
| Hole only | `H + S` | `S` | Largest hole offset and largest shrink. |
| Peg only | `P - S` | `-S` | Largest peg offset and smallest shrink. |

Z uses only the Z shrink rate. The loosest corner reverses each relevant bound.
These extrema cover the entire independent interval model because the gap is
affine in the calibration quantities. Different fits can have different worst
corners. The calculation uses the class minimum clearance to choose the target
when drawing. That target stays fixed during verification.

For a printed window from `L` to `U`, a robust drawing needs
`d >= L + max(correction)` and `d <= U + min(correction)`. Comparisons allow
`1e-9` mm of floating-point error per boundary. The resolver collapses an
overlap of the two numerical tolerances to its midpoint when the exact bounds
cross by that small amount.

## Evidence and limits

- Caliper readings are whole diameters or widths in mm. The per-side offset is
  half the difference, drawn minus measured for a hole, measured minus drawn
  for a peg. Every reading must be within ±1 mm per side before averaging.
  A valid mean cannot rescue an implausible reading. One reading retains the
  default spread. Repeated readings estimate a spread with a 0.02 mm floor.
- The gauge updates the observed offset types only. It cannot infer shrink,
  material behaviour or the tolerance of a purchased part from those readings.
- Both printed sides use the same shrink rate on a given axis. Purchased sizes
  stay fixed. The model excludes separate batches, local warping, directional
  XY differences, deformation and correlations between calibration quantities.
  The chosen range makes no probability claim.
- A numerical fit report does not prove that geometry uses the gap. Prefer a
  feature card or reference pocket with independent geometry checks. Test the
  actual joint in its intended material, orientation and mating part.
- Stability checks use positive, finite masses in grams. A mass parameter needs
  `unit="g"` and must appear in the stability requirement's `params`. Without an
  explicit parameter, a component mass is usable only when it also carries
  grams. The calculated tipping margin still depends on assumed fill and loads.

See [the fit protocol](PROTOCOL.md) for calibration tables and check statuses.
