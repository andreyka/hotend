# Place rigid parts by their features

Use `hotend_fit.frames.solve_frames` inside `build`. Give each part its own local coordinates and name a frame for each attachment point. The example fixes the base, stands a post on the base and places an arm on the post. Changing the post height moves the arm with it.

```python
from build123d import Box
from hotend_fit.frames import solve_frames

PARAMS = {"height": {"default": 18, "min": 10, "max": 40, "unit": "mm",
                     "label": "Post height", "provenance": "style"}}
ASSEMBLY = {
    "post": {"mate": "base.pad", "seat_at": [4, 0, 2], "gap_mm": 0},
    "arm": {"mate": "post.tip", "gap_mm": 0},
}

def pad(x, z):
    return {"origin": (x, 0, z), "axis": (0, 0, 1), "clock": (1, 0, 0)}

def build(p, ctx):
    h = p.height
    parts = {"base": Box(40, 30, 4), "post": Box(8, 8, h), "arm": Box(20, 6, 2)}
    frames = {
        "base": {"pad": pad(4, 2)},
        "post": {"foot": pad(0, -h / 2), "tip": pad(0, h / 2)},
        "arm": {"foot": pad(-6, -1)},
    }
    mates = {
        "stand": {"base": "base.pad", "moving": "post.foot"},
        "reach": {"base": "post.tip", "moving": "arm.foot", "roll_deg": 90},
    }
    poses = solve_frames(frames, mates, anchor="base")
    return {name: poses[name] * part for name, part in parts.items()}
```

Each returned build123d `Location` takes a whole part from local to assembly coordinates. The anchor gets the identity. At height 18 mm the arm centre is (4, 6, 21) mm. The 90° roll points its length along world +Y.

## Frame conventions

- `origin` is the feature point in local millimetres. `axis` sets +Z and `clock` sets +X. Supply both directions as nonzero perpendicular XYZ triples. They need not be unit vectors.
- Give mating frames the same intended axis direction, even on facing surfaces. `offset_mm` shifts the moving origin along the base frame's +Z. `roll_deg` turns its clock about that axis by the right-hand rule. Both accept signed values and default to zero. A displacement between frame origins only measures a surface gap when the frames lie on those surfaces.
- Use lowercase Hotend names for parts, features and mates. Connect every part to one anchor, directly or through other parts. The solver can traverse a mate either way. It checks every closing mate to 0.000001 mm and 0.000001° at the feature. A disconnected part, missing clock or inconsistent loop raises `ValueError`.
- Each call handles up to 64 parts, 64 frames per part and 128 mates. Numeric inputs must be finite with magnitude at most 100000. The solver fixes a rigid pose and has no sliding or rotating degrees of freedom.

## Verify the result

A named frame is a design choice. Keep independent targets in the top-level `ASSEMBLY` declaration. The example checks a specific seat on the base and the nearest gap for the arm. Use `MOTION` or an explicit interface requirement for movement. Keep exported scripts that lack Hotend self-contained with the `portable assembly` example in `read_docs`.

## Should the shaft turn with the hub?

Use a `CONTRACT` requirement of `kind: "interface"` when the assembled parts must behave a particular way. Put the moving part first in `between`.

- For a shaft keyed to a knob, use `behavior: "drive"` and give the allowed play in each direction with `max_play_deg`. The worker holds the knob still and tests whether the shaft geometry blocks relative rotation both ways. A round journal alone can line up perfectly and still slip.
- For a shaft that should turn inside a bushing, use `behavior: "free_rotation"`. Optionally bound the nearest gap with `min_gap_mm` and `max_gap_mm`. Give the assembled `axis` and, if several journals could match, an `origin` on that axis.

The free rotation check samples 16 intervals around one turn. A small obstruction can fall between samples. Neither check establishes torque capacity, friction, printed clearance under load or the effect of external hardware. See [the interface requirements](PROTOCOL.md#41-contract) for signed translation, retention and seat checks.

## Check play separately from travel

A carriage can touch its floor and still rattle sideways. A nearest distance of
zero describes the floor contact. It tells you very little about the guides.

For a runner that must move 40 mm along X while remaining guided along Y,
Hotend can use the following requirement inside `CONTRACT.requirements`.
The example uses estimates. The designer should derive the values, preserve
any dimensions supplied by the maker and label any remaining assumptions.

```json
{
  "kind": "interface", "id": "runner_travel", "between": ["runner", "rail"],
  "behavior": "slide", "axis": "x", "travel_mm": 40,
  "side_axis": "y", "min_side_play_mm": 0.15, "max_side_play_mm": 0.25,
  "provenance": "guessed", "params": ["guide_clearance"]
}
```

Use a second signed travel requirement for motion in the opposite direction.
Both side walls are tested at the start, midpoint and end. The check looks
for room to move by the minimum and for a stop within the maximum plus
0.001 mm. Only interference with the actual part can demonstrate a stop.
If the bounding box overlaps but the runner might still fit, the minimum
remains unverified. A narrow defect between stations can go undetected.

For a captive slider, combine the free stroke with a separate `retention` check
along the extraction direction. A stop alone can also be a jam. For a lid,
check the removal path and use `seat_at` on the receiving face to check the
closed position. Printed flexibility and holding force require other evidence.

## Repair a fit without changing the requirement

When an interface misses its target, the designer can call `plan_design` with
the complete script and `adjust` set to linked, bounded style parameters such
as `guide_clearance`. Hotend rebuilds the initial geometry and tries up to two
changes in isolation. It compares targets and already working checks. The
planner never saves the trials. The designer must rebuild the selected design
and can request a fresh STEP comparison. The retry cannot relax a declared
target to make a failed first build pass.

A clear request for torque transfer or free rotation can also trigger a check
on a unique cylindrical, centered rectangular or regular polygonal joint
even if the script omitted it. For example, a recognized hex shaft and socket
let Hotend check both directions of play, including a stop between sampled
angles. A recognized blind rectangular pocket also lets Hotend measure the
floor, depth, seating gap and how far the insert is proud or recessed.

On later edits the designer sees the declared positions, gaps and engagement
targets. Changing a dimension linked to a fixed target calls for one coordinated
edit of the slider, affected parts and checks. A successful edit still has to
preserve the other protected dimensions.

Automatic joint discovery is
limited to small assemblies with one identifiable pair. A guessed 10° play
limit cannot by itself trigger repair. Multiple possible axes, glue, friction,
purchased hardware or ambiguous wording may mean Hotend has insufficient
evidence. State what remains unverified. A maker does not need to fill out a
specification to get a first design.
