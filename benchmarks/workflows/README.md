# Hotend multi-turn product workflows

This local benchmark asks whether the design still works after a follow-up
request. Eight original briefs cover 18 maker messages. The 25 checks in
[score.py](score.py) measure saved solids and two aspects of editable
parameters. This is an internal regression suite with one sample per case.
These cases do not contribute to CAD-bench.

## Run protocol

1. Freeze [cases.json](cases.json) and the scorer before generation. Record
   their SHA-256 hashes, the Hotend commit, provider, model, review policy,
   per-message limits and cost assumptions.
2. Start a new project and chat for each case. Send only the strings in
   `messages`, one at a time in order, to the same chat. Keep automatic
   review on. The assistant can make estimates. Do not supply extra hints,
   reveal the probes, intervene between revisions or select a better sample.
3. Record the final current version directory after each turn, including
   any automatic review, before sending the next message. Use `None` when
   no new version was saved. A reply that just asks a question therefore
   cannot satisfy a geometry check. Keep the reply, number of requests,
   elapsed time and estimated spend for separate analysis.
4. Run the scorer offline in the locked Hotend Python environment. It
   imports STEP geometry and reads `result.json`. It never loads the model
   script, fits a reference to the result or calls a provider. Each saved
   version must have status `ok`, the expected number of valid solids and
   at most 0.01 mm³ of material shared between two parts. The order and
   names of parts do not affect the checks. The runner should retain worker
   errors alongside the score and avoid reusing output from an earlier turn.

From the repository root, run the synthetic controls with

```sh
python/.venv/bin/python -B -m pytest -q -p no:cacheprovider benchmarks/workflows/test_score.py
```

Example using three completed versions of the first case

```python
import json
from pathlib import Path

from benchmarks.workflows.score import score

case = json.loads(Path("benchmarks/workflows/cases.json").read_text())[0]
versions = [Path("saved") / str(i) for i in (1, 2, 3)]
print(json.dumps(score(case, versions), indent=2, allow_nan=False))
```

Pass the actual final paths, which can skip numbers after automatic fixes.
The scorer accepts a missing path or `None` as a missing turn. It refuses
to score the same directory as two distinct saves.

## Scoring

A case passes if all its checks pass. Also report the fraction of checks
passed within each case. For a full campaign, average those eight fractions
with equal weights. Do not fold cases skipped before generation into a
completed-run average. Disclose skipped or interrupted cases, the number of
attempts and the denominator. Missing versions, invalid geometry and
unavailable evidence fail their dependent checks. Keep all earlier evidence.

| Case | Checks | Required evidence |
|---|---:|---|
| `lid_recess` | 5 | Correct initial and resized assemblies. An adjustable 90 mm size originally spanning 100 mm reaches 100 mm under the same key. The box stays fixed. Only a centered 30 × 12 × 0.5 mm pocket disappears from the lid, removing 180 mm³. |
| `tea_light` | 3 | A centered pocket with support and walls, an estimated size control and a final bore of 39 mm diameter by 7 mm depth with a 2 mm continuous floor. |
| `cable_exit` | 2 | Both 10 mm wide paths exist. Only the positive X notch grows to 14 mm. The other end and remaining walls match the requested tray. |
| `flower_charm` | 2 | Six distinct rounded lobes, then a centered 6 mm through hole with the entire remaining shape preserved. |
| `coaster_restore` | 4 | Two blanks, then two recessed discs. The smaller disc returns to the first shape while the larger keeps its recess. |
| `ring_stand` | 4 | Correct assembled peg and ring at both clearances. Stand geometry is preserved. The bore alone widens. |
| `desk_wedge` | 2 | Both ramps have their specified dimensions, volume and linear height progression at 15 sample points. |
| `shelf_spacer` | 3 | A valid blank, retained rim and hole surrounds, and at least 25% less solid volume with through cuts. A blind recess fails. |

## Numerical conventions and limits

- Distances are in millimetres. The usual point or size tolerance is
  0.05 mm. Shape preservation and fully specified rectangular or circular
  references use two independent solid differences, with at most 0.01 mm³
  of extra material and the same amount missing. This deliberately strict
  test can detect a shifted opening at unchanged total volume. A relief,
  bevel or automatic rounding on a square-edged reference can also fail it.
- Z is up. Common translation is immaterial except where the request
  fixes the placement. Rectangular references can swap X and Y when
  the request does not specify axes. Coasters are matched by diameter.
  The ring stand is compared in its own frame.
- The tea-light estimate is a proxy. A guessed millimetre input up to
  4 mm smaller than the initial bore counts as the light size. The
  initial pocket must be 12–80 mm across. Two sections and solid probes
  check the opening, floor and a 0.45 mm annular wall at mid-depth.
  The measured edit requires the requested clearance in the solid.
  The slider check similarly compares saved values and their declared
  bounds. Tool logs are needed to determine how Hotend made each edit.
- For the flower, the long extent must be 44–56 mm. The probe samples
  180 mid-height rays around the bounding box center. Six rises through
  the middle radius must be spaced 40–80 degrees apart. The difference
  between high and low radial deciles must be at least 1 mm. A local
  curvature test rejects sharp points. Asymmetric flowers and deeply
  overlapping petals may defy this probe.
- The stand allows up to 70 mm³ of small edge treatments. Independent
  clearance probes check the middle 6 mm of the ring, its through path,
  the shaft and alignment. The spacer test treats straight-sided windows
  as the intended cut. It checks face normals and plane heights, with no
  estimate of infill, load capacity or print strength.
- Review the images separately for proportion, finish and appeal.
  Physical fit, material behavior and printability require their own
  evidence. A geometry pass cannot establish any of those properties.
