# Does changing the print orientation save support material?

**17 December 2026 · Hotend print preparation · Offline Bambu Studio evaluation**

The new decision rule cut support filament by 44–54% on two development
parts with offset flanges. **Neither broader evaluation showed a meaningful
reduction.** The controlled tests establish that the feature works when
turning the part shortens its supports. They cannot establish typical savings.

| Evaluation | Previous result | Updated result | Support filament, previous → updated | Total PLA, previous → updated |
|---|---:|---:|---:|---:|
| 12 unseen native CAD parts | 12/12 | 12/12 | 7.641 m → 7.641 m | 249.16 g → 249.16 g |
| 20 OpenGCode meshes | 19/20 | 19/20 | 5.442 m → 5.440 m | 454.78 g → 454.77 g |

Each result counts jobs that passed software checks and produced verified slices.
Resource totals use only the same sliced jobs in both builds. Estimated print
times were about 11.20 hours on the new set and 21.20 hours on OpenGCode.
The five-second difference over the new set is within slicer variability.
No hardware was driven and no paid generation was used.

## What the measurements show

A separate agent wrote and froze the [12 original inputs](cases.json) before
seeing outcomes or the new selection rule. Both versions kept the same poses.
All 12 had the same measured first-layer contact and model size deviations
across builds. The largest estimated outer dimension discrepancy was 0.05 mm.
There were no new warnings, unsupported wall islands, dimension warnings or brim
gap flags. The same six inputs had a comparison in each build.

One tradeoff stands out. Printing the slider track on its narrow face would
have eliminated 708 mm of support filament. It would also have reduced contact
from 3,971 to 351 mm² and increased the estimate from 56 to 77 minutes.
Hotend retained the broader base. A tee adapter also kept its broader base.

The OpenGCode result had eight comparisons and one return to the source pose
in each build. Small differences between repeat slices with the same pose are
not evidence of savings. The electronics box still exceeded usable bed area in
the chosen orientation. One calibration model still had a height warning.
Two brim warnings and one support extension advisory remained.

During development, an overly strict comparison rejected two independently
verified adhesion plans for the same plate when their temperatures differed.
The final rule compares plate ID and type. Each slice must independently prove
that its own temperatures and other settings were applied. The final build was
frozen before opening the new set's scores. The earlier trial is excluded.

## Development checks

The collar and short spool have a flange near one end. Both can stand on
either circular end with the same model footprint. Their results are separate
from both evaluations above. The source pose was pinned for the comparison.

| Part | Support length | Total PLA | Estimated time |
|---|---:|---:|---:|
| Collar | 1,012 → 470 mm | 15.9 → 14.3 g | 49 → 43 min |
| Short spool | 1,098 → 612 mm | 15.0 → 13.5 g | 48 → 42 min |

The contact raster samples six points per millimetre along each axis.
The rule allows one boundary pixel (0.028 mm²) of variation. Both parts
retained roughly 999 mm² of estimated contact. The checks also cover
reslicing, a user-selected axis, keeping a beneficial turn, restoring a
beneficial source pose and blocking a thin wall before slicing.

## How the choice works

Hotend considers at most one additional slice for an automatically placed,
single part. It keeps the existing comparison with the original pose when
applicable. Otherwise, when the first verified slice uses at least 30 mm of
support filament, it looks for a stable face with at least as much geometric
contact and at least a 20% reduction in projected overhang area weighted by
height. That estimate ignores occlusion and how branches join. It can only
nominate a second pose.

The additional face must save at least 20 mm and 10% of measured support
filament and at least 0.03 g overall. The print estimate may increase by at
most 2%. Checks cover reach, fit, weak snap directions, contact, patch count,
brim gaps, unsupported islands, dimensions and placement. The planner still
sets the support requirements and the native slicer verifies both outputs.
Explicit user orientation choices skip the search. An extra slice costs
computation time, which is excluded from estimated printing time.

A separate Python reader reconciles commanded extrusion against the slicer's
total filament length. It counts support, interface and transition moves,
excluding startup, shutdown and stationary priming. For one material, the
support mass estimate uses its share of the slicer's total extrusion.
Measured paths cannot establish adhesion, removal effort, strength or
dimensional accuracy after cooling.

## Evidence and reproduction

The control was Hotend `a97abf9`. Both runs used the same release payload,
X2D profile, 0.4 mm nozzle, Generic PLA, textured PEI and Bambu Studio
02.09.01.70. See the [input protocol](DESIGN.md) for hashes and reproduction.
This set becomes regression data after this evaluation.

[Previous build](results/before.json) · [New build](results/after.json) ·
[Matched summary](results/summary.json) · [OpenGCode pairs](results/opengcode.json) ·
[Controlled tests](results/probes.json)
