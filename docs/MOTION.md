# Check an assembly through its travel

Run `read_docs` with the query `motion gate` for a complete passing example.

Use `MOTION` for a slide, hinge or synchronized rigid movement. A checked build
reports one `motion` row per path. A collision or an inconclusive calculation
holds the build back. Models without `MOTION` keep their usual static checks.

**A pass covers only the sampled positions.** A thin obstacle can fit between
samples. Choose an interval small relative to the narrowest feature near the
path. Inspect the mechanism and test a physical assembly before relying on it.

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

Each path starts from the assembly returned by `build`. A path with `steps`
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

Each row reports the path, movement definitions, sample count, fully checked
poses, pair count and number of solid intersections. A collision stops that
path at the first sampled overlap found. `data.collision` gives the part names,
sample index, travel fraction and shared volume in mm³. The crossing can
begin earlier. The message and `data.continuous = false` distinguish this
result from a continuous swept-volume calculation.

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
  before sampling. The worker's resource limits still apply.
- The check evaluates the declared rigid movement. It cannot establish
  mating clearance, joint constraints, correct timing, forces, friction,
  deformation, wear, print tolerance, stability or safe operation. External
  objects and unmodelled hardware are outside the comparison. Include
  relevant obstacles as actual bodies in an evaluation assembly.
