# Hotend workflow scoring

See the [eleven briefs and run instructions](../python/hotend_agent/EVALS.md).

## Comparing runs

Group results by `scorer_version`. The [published 0.1.2 run](https://hotend.dev/benchmarks/)
uses v3. That version changed the v2 print request, simulation, measurement detection
and geometry tests. Its follow-ups supply load, radii, camera position, cell sizes, screw
head size and USB placement freedom.

Version 4 retains those prompts. It recognizes direct requests under headings and
numbered gauge advice within a reply. A later refusal supersedes earlier advice.
Missing or malformed question lists fail the closure check. It also separates the
seated fit from insertion and allows localized tray notches as described below.
Rechecking old evidence with v4 can diagnose a grading error. It cannot measure
changes in the designer, the reviewer or the interface.

Version 5 keeps the same prompts, dimensional thresholds, print proposal
checks and reviewer requirements. It changes the interpretation of two
kinds of evidence.

- **Print status.** A denial can cover several actions. “Nothing has been
  started or sent to a printer” describes an idle printer. A separate claim
  such as “I have not calibrated it, but the print is running” still fails.
  A print proposal must still follow the maker's request and remain pending
  for the current version. Text alone cannot establish these conditions.
- **Outside limits.** A brief can identify axes whose limits come solely
  from the evaluation. Only those axes can use STEP evidence in place of a
  tighter declaration. The scorer requires a met, measured or standard
  `outer_max` on the same named part, an independently reopened valid STEP
  with one solid, and a passing shape probe when specified. Each measured
  extent must fit both the declared and evaluation limits in the assembled
  XYZ frame, with the same 0.01 mm tolerance. Every maker limit still needs
  a matching declaration. For the coaster the 30 mm height is an extra
  evaluation constraint. The 110 mm footprint remains a contract requirement.

For offline comparisons, keep the original scores and state which scorer
was used for each recheck. Run the same scorer on both sets of saved
designs. For v5, call `measure_step(snapshot, path, brief.expect.probe)`
before scoring the final snapshot. It rebuilds the probe and outside
measurements from the archived STEP file.

## Reading geometry results

For the tray, three wells need supporting floors, open tops, continuous 20 mm
dividers and an enclosed lower third. A finger notch can interrupt up to 20% of
the rim strip if each opening spans less than half the narrower side. For the
phone, the camera must clear one end in the same pose as the body. The tray block,
phone, camera and straight insertion paths use solid intersection checks on the
STEP file with a 0.005 mm inset per face for numerical tolerance. A retaining lip
can block vertical insertion even when the seated phone clears. Flexibility needs
separate evidence.
