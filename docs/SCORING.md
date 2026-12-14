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

## Reading geometry results

For the tray, three wells need supporting floors, open tops, continuous 20 mm
dividers and an enclosed lower third. A finger notch can interrupt up to 20% of
the rim strip if each opening spans less than half the narrower side. For the
phone, the camera must clear one end in the same pose as the body. The tray block,
phone, camera and straight insertion paths use solid intersection checks on the
STEP file with a 0.005 mm inset per face for numerical tolerance. A retaining lip
can block vertical insertion even when the seated phone clears. Flexibility needs
separate evidence.
