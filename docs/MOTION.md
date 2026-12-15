# Check an assembly through its travel

Run `read_docs` with the query `motion gate` for a complete passing example.

Use [joint motion and assembly order](JOINTS.md) for measured running gaps,
revolute or prismatic joints, gear trains and staged insertion. For independent
transforms, use `MOTION` for a slide, hinge or synchronized rigid movement. A checked build
reports one `motion` row per path. A collision or an inconclusive calculation
holds the build back. Models without `MOTION` keep their usual static checks.

**Read the coverage on each path.** Hotend can check the entire linear travel
of axis-aligned rectangular solids. It can also prove separation throughout
translation when conservative bounds stay apart. Rotations and other
unresolved pairs get sampled checks. A thin obstacle may fall between
samples. Choose an interval small relative to nearby features and test a
physical assembly before relying on it.

## Find an obstruction halfway through a swing

Save this as `gate.py` and run `hotend build gate.py`. Both end positions
are clear. Halfway through the swing the gate hits the stop.

```python
from build123d import Box, Pos

PARAMS = {}

MOTION = {
    "paths": [
        {
            "id": "open",
            "steps": 2,
            "moves": [
                {"part": "gate", "rotate": {
                    "origin": [0, 0, 0], "axis": [0, 0, 1], "degrees": 90
                }}
            ],
        }
    ]
}


def build(p, ctx):
    return {
        "gate": Pos(20, 0, 5) * Box(36, 4, 10),
        "stop": Pos(20, 20, 5) * Box(4, 4, 10),
    }
```

The `parts_do_not_intersect` row passes at the initial position. The `motion`
row fails at sample 1 of 2, or 45 degrees. Move the stop to `Pos(36, 36, 5)`
and rebuild with `steps` set to 16. All 17 sampled positions clear the stop.

## Catch a collision between sampled positions

Replace the declaration and build function in the example above with this
slide. At 0%, 50% and 100% of travel the two blocks are clear. At 25% they
occupy the same space. Hotend detects the crossing and checks the actual
solids at that position. The build fails with 1 mm³ of overlap.

```python
MOTION = {"paths": [{
    "id": "slide", "steps": 2,
    "moves": [{"part": "tab", "translate": [20, 0, 0]}],
}]}


def build(p, ctx):
    return {
        "tab": Box(1, 1, 1),
        "stop": Pos(5, 0, 0) * Box(1, 1, 1),
    }
```

Move the stop to `Pos(5, 1, 0)` to test sliding face contact. The faces
can touch as the tab moves past. Their shared volume stays zero for the
entire slide.

## Slide or move several parts together

A sliding drawer uses `{"part": "drawer", "translate": [0, 60, 0]}` in
`moves`. To turn a shaft and lift a carriage together, use one path.

```python
MOTION = {"paths": [{
    "id": "lift",
    "steps": 32,
    "moves": [
        {"part": "shaft", "rotate": {
            "origin": [10, 0, 0], "axis": [0, 0, 1], "degrees": 360
        }},
        {"part": "carriage", "translate": [0, 0, 8]},
    ],
}]}
```

Each ordinary path starts from the assembly returned by `build`. A path with `steps`
intervals checks `steps + 1` positions including both endpoints and the midpoint.
At fraction `t = step / steps` each moving part rotates by `t * degrees`
around its declared line, then translates by `t * translate` in the fixed
model frame. Positive rotation follows the right-hand rule. Unlisted parts
remain fixed. A single move may include both transforms. Paths are independent
and represent alternative movements from the same starting position.

## What the check measures

The worker parses a top-level literal before executing the model in its
separate process. The worker applies the transforms to the returned B-rep.
Changing a dictionary in `build` cannot change the path the worker checks.

For each sample, the worker compares every moving part with every other
printed part, including the other moving parts. Bounds can rule out a pair.
Where bounds overlap, OpenCascade intersects the solids and the worker sums
the shared volume. Face contact is allowed. Sharing **more than 0.001 mm³**
fails, including at the starting position. No joint or press-fit exemption
applies during a motion check. Fixed pairs are covered by the static check.

### Continuous translation

For pairs without rotation the worker subtracts the two displacement vectors.
This compares parts at the same fraction of travel, including when both
move. A fixed part has zero displacement.

1. OpenCascade encloses each solid using its geometry and shape tolerances.
   The worker intersects the time intervals when these conservative bounds
   can overlap along X, Y and Z. If those intervals never coincide, the pair
   stays apart for the entire translation.
2. If the bounds can overlap, the worker checks whether both B-reps are
   axis-aligned rectangular solids. A supported box has one shell, eight
   corners, twelve straight edges and six rectangular, axis-aligned planar
   faces. Holes, chamfers, tilted faces and ambiguous geometry leave this
   pair on sampled checks.
3. For two supported boxes, the worker splits travel at every time opposing
   face coordinates coincide. Within each interval the three overlap
   lengths vary linearly. Their product is at most cubic. The worker checks
   the endpoints and any interior maximum against the same **0.001 mm³**
   threshold using rational arithmetic on the model coordinates.
4. A predicted overlap above the threshold is checked again on the original
   solids at a witness position. If the solid intersection disagrees, the
   check is inconclusive and blocks the build. Contact and shared volumes
   at or below the threshold are permitted.

### Reading the result

`data.continuous` is true with `scope = continuous_translation` only when
every compared pair has full coverage. A passing path with
`scope = sampled_rigid_motion` has one or more pairs whose travel between
samples remains unverified. A mixed path still checks supported pairs
continuously. The counts `bounds_pairs` and `box_pairs` sum to
`continuous_pairs`. Add `sampled_only_pairs` to get `pairs_per_pose`.

The row also reports the moves, scheduled sample count, completed sample
poses, pair tests and solid intersections. A collision stops the path.
`data.collision` gives the parts, volume in mm³ and travel fraction. The
numeric `fraction` is rounded for display and `fraction_decimal` preserves
the replay value as text. A hit on the grid has `method = sample` and a
numeric `step`. An interior replay has `method = box_sweep` and `step = null`.
The witness shows where the collision was confirmed. First contact can
occur earlier.

## Limits and interpretation

- Use one to four paths with distinct lowercase IDs and one to eight moves
  per path. Use a built part name once per path. The model must contain at
  least two named parts, each a single valid solid.
- Use an even number of intervals from 2 through 64. The default is 16.
  Angles are signed, up to 360 degrees in magnitude and at most 45 degrees
  per interval. Specify a nonzero axis direction.
- Use finite three-component vectors. Origin and translation are in mm.
  Each vector component is limited to ±100,000. Literal numbers stay fixed
  across parameter edits. Recheck the declared travel and pivot if an edit
  changes their intended values.
- The budget is 512 pair comparisons across all paths and poses. For `n`
  parts and `m` moving parts a path costs
  `(steps + 1) * (m * (n - m) + m * (m - 1) / 2)`. Over-budget jobs fail
  before sampling. An interior replay stops the path before its next sample,
  so it stays within this budget. The worker's resource limits still apply.
- A path with explicit `moves` checks the declared rigid movement. It cannot establish
  mating clearance, joint constraints, correct timing, forces, friction,
  deformation, wear, print tolerance, stability or safe operation. External
  objects and unmodelled hardware are outside the comparison. Include
  relevant obstacles as actual bodies in an evaluation assembly.
