"""contract: the model's CONTRACT measured on the solids it built.

`CONTRACT` (docs/PROTOCOL.md section 4.1) is validated before the script runs; a contract
that does not validate never reaches this check. With `checks.contract` set, every
requirement becomes one result with the id `contract` and `data.kind` = `requirement`:

- `cavity_min`: a cuboid of the required size, axis-aligned as the part is modelled, fits in
  the free space inside the part's bounding box without touching the part. Decided on the
  tessellation with manifold3d. A fit is proven by a placement where one is found: the
  cuboid, inside the bounding box, touching nothing of the part (`_fits_at_a_witness`, which
  pushes a placement that hits the part out of the way). Otherwise the free space eroded by
  the cuboid decides, and says what does fit when it does not. A boss in a corner therefore
  counts; "inside the bounding box" also counts space under a part that stands on feet, so
  the requirement is for containers.
- `d_shaft`: sampled drive profile clearance and angular play against a nominal shaft.
- `thread_pair`: helical motion and sampled radial clearance between mating threads.
- `through_bore`: an axial round hole at the declared coordinates and diameter,
  open across the part with a continuous wall over the specified straight run.
- `keepout_box`: no material of the named part in the declared box at a fixed pose.
- `cylinder_min`: a cylinder enters from above at a declared floor centre. The exact
  solid supports its footprint and surrounds it through the full depth.
- `outer_max`: the part's bounding box is no larger than the size, axis by axis.
- `wall_min`: the `min_wall` measurement of the part with the requirement's value.
- `fit`: a feature card of the named kind joins the two named parts, the requested class
  matches a fit pair (the radial pair for a peg), and all its pairs and joint passed `fit_pairs`.
- `standoff`: how far the named part stands beyond a real thing (a reference or a bought
  component the model placed with a pocket) on one side, with the thing pushed towards
  that side as far as the parts let it go. Measured on the tessellation: rays from the
  thing's surface along the side find how far it can travel before it meets a part, and
  the part's outermost point on that side is compared with the thing's face (or with the
  face of a proud feature of a component) after that travel.
- `dimension`: the total extent on one world axis. A name alone has no measurement location;
  it is reported as not checkable, so nobody reads it as checked.
- `position`: the lowest or highest signed coordinate on one assembled model axis.
- `offset`: the second part's selected envelope coordinate minus the first part's.

Outcome: `pass` when the requirement is met; `fail` when it is not. A requirement Hotend
cannot evaluate (a `dimension`, a kind this check has no measurement for, a part without a
usable mesh, too many triangles) is never left out and never passed: it is reported as not
checkable, status `skipped` with `data.not_checkable` true and the reason in `data.reason`
and in the message, which starts with "Not checkable:". A requirement that rests on a
guessed number (its own tag, or a parameter it names: `hotend_fit.contract.open_questions`)
is never more than a `warn`, met or not: a guess proves nothing either way, so it carries the
question for the user in `data.question` instead, and the message says whether the geometry
meets the guess. One that is also not checkable has the same flag and reason, and its
message starts with the question, then "Not checkable:" and the reason. `data.note` is the
requirement's note (what to measure, when the model says so).
"""

from __future__ import annotations

import dataclasses
import hashlib
import json
import math
from sys import float_info

import numpy as np

from .base import ERROR, FAIL, PASS, SKIPPED, WARN, CheckEnv, CheckResult, round_floats
from .functional import interface
from .intersect import boolean_solids as _pocket_solids
from .mechanical_fit import d_shaft, thread_pair

# The cuboid is tried this much smaller than asked (mm), so a cavity drawn exactly to size
# counts as holding it.
CAVITY_TOLERANCE_MM = 0.01
OUTER_TOLERANCE_MM = 1e-6
# manifold3d's erosion costs time in proportion to the triangle count; above this the
# requirement is reported as not measured instead of stalling the build.
MAX_CAVITY_TRIANGLES = 60_000
# A `standoff` over a region is measured on a grid of rays this far apart (mm).
REGION_SPACING_MM = 1.0
# A surface this close to where a ray starts is the one the ray starts on.
TOUCH_MM = 1e-4
# Rays that test how far a thing can move start this far inside its outline (mm), so a
# corner that lies on a part's surface does not send its ray along that surface.
GRAZE_MM = 1e-3


def _part(env: CheckEnv, name: str):
    return next(part for part in env.parts if part.name == name)


# Where a witness placement puts the cuboid along each axis of the bounding box.
WITNESS_POSITIONS = ("centre", "low", "high")
# A witness is tried this much smaller than asked (mm): half the tolerance, while the erosion
# keeps the whole of it. A free witness then leaves the erosion's smaller cuboid room to move
# a quarter of the tolerance each way, so the eroded free space is never empty where a
# witness is found, even for a cavity drawn exactly to the erosion's size.
WITNESS_TOLERANCE_MM = CAVITY_TOLERANCE_MM / 2
# A start placement is tried, and pushed out of the way, at most this many times.
WITNESS_STEPS = 8
# The whole search, all starts and pushes, intersects the part at most this many times. One
# intersection that hits a part of about 7000 triangles costs about 8 to 9 ms, so a search
# that finds nothing stays under about 0.15 s before the erosion decides.
WITNESS_INTERSECTIONS = 16


def _witness_placements(low: np.ndarray, high: np.ndarray, probe: np.ndarray) -> list:
    """The low corners of the cuboid `probe` at its witness start placements inside the box
    from `low` to `high`: centred, flush with the low face or flush with the high face along
    each axis, the centred placement first, then those that differ from it along one axis,
    then two, then three. None when the cuboid is larger than the box along an axis."""
    import itertools

    span = high - low
    if np.any(probe > span):
        return []
    at = {"centre": low + (span - probe) / 2, "low": low, "high": high - probe}
    choices = sorted(itertools.product(WITNESS_POSITIONS, repeat=3),
                     key=lambda choice: sum(position != "centre" for position in choice))
    return [np.array([at[position][axis] for axis, position in enumerate(choice)])
            for choice in choices]


def _push_out(corner: np.ndarray, probe: np.ndarray, hit_low: np.ndarray,
              hit_high: np.ndarray, low: np.ndarray, high: np.ndarray) -> np.ndarray | None:
    """The cuboid `probe` at `corner` overlaps the part within the box from `hit_low` to
    `hit_high`. Of the six moves along one axis that clear that box (the cuboid's low face
    to its high side, or the cuboid's high face to its low side), the shortest that keeps the
    cuboid inside the box from `low` to `high` gives the next corner; None when none does."""
    moves = []
    for axis in range(3):
        moves.append(hit_high[axis] - corner[axis])
        moves.append(hit_low[axis] - (corner[axis] + probe[axis]))
    best = None
    for index, move in enumerate(moves):
        axis = index // 2
        to = corner[axis] + move
        if to < low[axis] - 1e-9 or to + probe[axis] > high[axis] + 1e-9:
            continue
        if best is None or abs(move) < abs(moves[best]):
            best = index
    if best is None:
        return None
    nxt = corner.copy()
    axis = best // 2
    nxt[axis] = min(max(corner[axis] + moves[best], low[axis]), high[axis] - probe[axis])
    return nxt


def _fits_at_a_witness(solid, low: np.ndarray, high: np.ndarray, probe: np.ndarray) -> bool:
    """Whether the cuboid `probe` has a placement inside the box from `low` to `high` that
    touches nothing of `solid`. From each start placement in turn, a placement that hits the
    part is moved by the shortest move along one axis that clears the box around what it hit
    (`_push_out`), WITNESS_STEPS placements at most, until one is free, it cannot move, or it
    comes to a placement already tried (from any start); at most WITNESS_INTERSECTIONS
    placements are tried in all. The moves only propose: only a placement whose intersection
    with the part is empty counts, and it lies in the free space, so it proves that the cuboid
    fits without eroding the free space. Finding none proves nothing. A cuboid with a side
    that is not positive, or that manifold3d builds empty, is no witness, since nothing can
    touch it; the erosion decides. An empty intersection counts only when manifold3d reports
    no error for it, since it also returns an empty manifold when an operation fails; an
    intersection with an error ends the search, and the erosion decides. `_cavity_min` asks
    for a witness only when every side of the erosion's cuboid is positive, so a side between
    the two tolerances gets the erosion's answer alone."""
    import manifold3d

    if not np.all(probe > 0):
        return False
    tried: set[tuple] = set()
    for corner in _witness_placements(low, high, probe):
        for _ in range(WITNESS_STEPS):
            key = tuple(np.round(corner, 6))
            if key in tried or len(tried) >= WITNESS_INTERSECTIONS:
                break
            tried.add(key)
            placed = manifold3d.Manifold.cube(tuple(probe)).translate(tuple(corner))
            if placed.is_empty():
                return False
            hit = placed ^ solid
            if hit.status() != manifold3d.Error.NoError:
                return False
            if hit.is_empty():
                return True
            box = hit.bounding_box()
            corner = _push_out(corner, probe, np.array(box[:3]), np.array(box[3:]), low, high)
            if corner is None:
                break
        if len(tried) >= WITNESS_INTERSECTIONS:
            break
    return False


def _cavity_min(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    import manifold3d

    part = _part(env, requirement.part)
    mesh = env.mesh(part)
    if mesh is None:
        return None, f"it could not be measured because {env.no_mesh_reason}", {}
    solid, error = mesh.manifold()
    if solid is None:
        return None, f"it could not be measured because {error}", {}
    if solid.num_tri() > MAX_CAVITY_TRIANGLES:
        return None, "the part has too many triangles for the free space to be measured", {}
    low = np.array(solid.bounding_box()[:3])
    high = np.array(solid.bounding_box()[3:])
    free = manifold3d.Manifold.cube(tuple(high - low)).translate(tuple(low)) - solid
    size = np.array(requirement.size, dtype=float)
    wanted = "{:g} x {:g} x {:g} mm".format(*size)

    def room(probe: np.ndarray):
        return free.minkowski_difference(manifold3d.Manifold.cube(tuple(probe), True))

    data = {"size": size.tolist(), "bounding_box": (high - low).tolist()}
    if free.is_empty():
        # (manifold3d erodes nothing to the probe itself, so this is asked first.)
        return False, (f"no {wanted} cuboid fits inside '{part.name}': the part fills its "
                       "bounding box, there is no free space inside it"), data
    # A placement that touches nothing proves the fit; the erosion is only needed to say
    # what does fit when the cuboid does not, or when no placement tried is free. A witness
    # is tried only when every side of the erosion's cuboid is positive.
    measurable = bool(np.all(size - CAVITY_TOLERANCE_MM > 0))
    if ((measurable and _fits_at_a_witness(solid, low, high, size - WITNESS_TOLERANCE_MM))
            or not room(size - CAVITY_TOLERANCE_MM).is_empty()):
        return True, f"a {wanted} cuboid fits inside '{part.name}'", data
    # What does fit: each size in turn let go, the other two kept.
    at_most = {}
    for axis, letter in enumerate("xyz"):
        probe = size - CAVITY_TOLERANCE_MM
        probe[axis] = CAVITY_TOLERANCE_MM
        places = room(probe)
        if places.is_empty():
            at_most[letter] = 0.0
            continue
        spans = [piece.bounding_box() for piece in places.decompose()]
        at_most[letter] = max(box[axis + 3] - box[axis] for box in spans) + CAVITY_TOLERANCE_MM
    data["fits_at_most"] = at_most
    hints = ", ".join(
        f"{value:.1f} mm along {letter.upper()}"
        for letter, value, asked in zip("xyz", at_most.values(), size, strict=True)
        if 0.0 < value < asked
    )
    return False, (
        f"no {wanted} cuboid fits inside '{part.name}' (something stands in the free space)"
        + (f"; with the other two sizes kept, at most about {hints} fits" if hints else "")
    ), data


def _bore_walls(env: CheckEnv, part):
    """Index candidate walls once per part. Use the unrounded B-rep dimensions."""
    from ..bores import inward_cylinder

    if part.name not in env._bores:
        walls = []
        for face in part.shape.faces():
            pair = inward_cylinder(face)
            if pair is None:
                continue
            _, cylinder = pair
            direction = np.abs(cylinder.Axis().Direction().Coord())
            index = int(direction.argmax())
            if np.any(np.delete(direction, index) > 1e-10):
                continue  # A skew hole is not an axial one.
            bounds = face.bounding_box()
            walls.append((index, tuple(cylinder.Location().Coord()), 2 * cylinder.Radius(),
                          tuple(bounds.min)[index], tuple(bounds.max)[index]))
        env._bores[part.name] = walls
    return env._bores[part.name]


def _mating_shaft(env: CheckEnv, part, axis, position, diameter, start, end, passage):
    """Optional witness for a clearance edit. Require one coaxial external
    cylinder throughout the measured run. Never infer a mate from the part
    name, the size of a bounding box, or the requested nominal diameter.
    """
    from ..bores import full_journals

    eps = 1e-6
    transverse = [i for i in range(3) if i != axis]
    candidates = []
    nearby = []
    for other in env.parts:
        if other is part:
            continue
        if other.name not in env._shaft_bounds:
            box = other.shape.bounding_box()
            env._shaft_bounds[other.name] = tuple(box.min), tuple(box.max)
        lo, hi = env._shaft_bounds[other.name]
        if (hi[axis] <= start or lo[axis] >= end or
                any(lo[i] >= position[i] + diameter / 2 or hi[i] <= position[i] - diameter / 2
                    for i in transverse)):
            continue
        nearby.append(other)
        if (lo[axis] > start + eps or hi[axis] < end - eps or
                any(not lo[i] < position[i] < hi[i] for i in transverse)):
            continue
        if other.name not in env._journals:
            env._journals[other.name] = list(full_journals(other.shape))
        for index, center, width, a, b in env._journals[other.name]:
            if (index == axis and width <= diameter + eps and a <= start + eps and b >= end - eps
                    and math.hypot(*(center[i] - position[i] for i in transverse)) <= eps):
                candidates.append((other, width))
    if len(candidates) != 1:
        return None
    mate, width = candidates[0]
    # An intervening bushing or partial second occupant makes the relationship
    # ambiguous, even if only the central pin has a complete cylinder.
    if any(other is not mate and _pocket_solids(passage, other.shape, common=True)
           for other in nearby):
        return None
    return {"part": mate.name, "diameter": width}


def _through_bore(env: CheckEnv, req) -> tuple[bool | None, str, dict]:
    """Measure the analytic axis and diameter. Prove the full passage and the
    surrounding material separately. Checking a handful of cross sections can
    miss a web, or give credit for a slot, a partial rim or empty space."""
    from build123d import Plane, Solid

    part = _part(env, req.part)
    shape = part.shape
    data = req.model_dump(mode="json", include={"center", "axis", "diameter", "length",
                                                "min_wall", "position_tolerance", "tolerance"})
    axis = "xyz".index(req.axis)
    center = np.array(req.center)
    start = req.center[axis] - req.length / 2
    end = req.center[axis] + req.length / 2
    label = f"'{part.name}' {req.axis.upper()} bore at {req.center} mm"
    if not shape.is_valid or len(shape.solids()) != 1:
        return False, f"{label} needs one valid solid", data

    # Only accept a cylinder along the declared axis. For stepped holes prefer
    # a wall in positional tolerance that overlaps the requested straight
    # run with closest diameter. Keep mismatches for repair feedback.
    candidates = []
    for index, point, diameter, lo, hi in _bore_walls(env, part):
        if index != axis:
            continue
        position = np.array(point)
        position[axis] = center[axis]
        offset = math.dist(position, center)
        if not math.isfinite(offset):
            continue
        error = diameter - req.diameter
        # A concave corner or an unrelated recess is not a misplaced hole.
        # Outside the target position only retain plausible matches for a
        # diagnostic. These can never satisfy the positional check.
        if offset > req.position_tolerance + 1e-9 and (
                abs(error) > req.tolerance + 1e-9 or hi <= start or lo >= end):
            continue
        candidates.append(((max(0., offset - req.position_tolerance), hi <= start or lo >= end,
                            abs(error), offset), position, diameter, offset, error))
    if not candidates:
        return False, (f"no matching straight cylindrical wall for {label} "
                       f"({req.diameter:g} mm diameter). Check the axis and straight section. "
                       "A thread or an open groove alone cannot verify a round through hole"), data

    _, position, diameter, offset, error = min(candidates, key=lambda c: c[0])
    data.update(measured_center=position.tolist(), measured_diameter=diameter,
                offset_mm=offset, diameter_error_mm=error)
    if offset > req.position_tolerance + 1e-9:
        delta = center - position
        move = ", ".join(f"{letter} {v:+.6g}" for letter, v in zip("XYZ", delta, strict=True)
                         if abs(v) > 1e-10)
        return False, (f"{label} has no matching axis within {req.position_tolerance:g} mm. "
                       f"The nearest matching wall is offset by {offset:.6g} mm. "
                       f"If this is the intended hole, shift it {move} mm"), data
    if abs(error) > req.tolerance + 1e-9:
        return False, (f"{label} measures {diameter:.6g} mm across (error {error:+.6g} mm). "
                       f"Cut {req.diameter:g} mm diameter within ±{req.tolerance:g} mm"), data

    # The dimensional tolerances above apply only to the analytic cylinder.
    # Do not use them as permission for a ledge or missing wall. Inset each
    # contact by one nanometre for kernel precision at coincident surfaces.
    eps = 1e-6
    radius = diameter / 2
    bounds = shape.bounding_box()
    lower, upper = np.array(tuple(bounds.min)), np.array(tuple(bounds.max))
    if start < lower[axis] - eps or end > upper[axis] + eps:
        return False, (f"{label} needs surrounding material from {start:g} to {end:g} mm "
                       f"along {req.axis.upper()}, outside the part"), data
    direction = np.eye(3)[axis]

    def probe_plane(coordinate):
        origin = position.copy()
        origin[axis] = coordinate
        return Plane(tuple(origin), z_dir=tuple(direction))

    path = Solid.make_cylinder(radius - eps, upper[axis] - lower[axis] + 2,
                               probe_plane(lower[axis] - 1))
    obstacles = _pocket_solids(path, shape, common=True)
    data["through"] = not obstacles
    if obstacles:
        hit = max(obstacles, key=lambda s: abs(s.volume)).bounding_box()
        data["obstruction_bounds"] = [list(hit.min), list(hit.max)]
        location = ", ".join(f"{v:.4g}" for v in hit.center())
        return False, (f"{label} is blocked near ({location}) mm. Extend the full "
                       f"{diameter:g} mm cut through the part"), data

    # Require a complete annulus against the actual wall along the full run.
    # This also excludes a thin boss standing in place of a mounting plate.
    outer_radius = radius + req.min_wall
    if any(position[i] - outer_radius < lower[i] - eps
           or position[i] + outer_radius > upper[i] + eps for i in range(3) if i != axis):
        data["wall_complete"] = False
        return False, (f"{label} needs {req.min_wall:g} mm of material around it. "
                       "Extend the edge of the part"), data
    outer = Solid.make_cylinder(outer_radius - eps, req.length - 2 * eps, probe_plane(start + eps))
    inner = Solid.make_cylinder(radius + eps, req.length + 2, probe_plane(start - 1))
    ring, = _pocket_solids(outer, inner, common=False)
    gaps = _pocket_solids(ring, shape, common=False)
    data["wall_complete"] = not gaps
    if gaps:
        gap = max(gaps, key=lambda s: abs(s.volume)).bounding_box()
        data["missing_wall_bounds"] = [list(gap.min), list(gap.max)]
        return False, (f"{label} lacks {req.min_wall:g} mm of surrounding material "
                       f"between {tuple(gap.min)[axis]:.5g} and {tuple(gap.max)[axis]:.5g} mm "
                       f"on {req.axis.upper()}. Restore the full straight wall"), data
    if len(env.parts) > 1:
        try:
            mate = _mating_shaft(env, part, axis, position, diameter, start, end, path)
        except (RuntimeError, ValueError, ArithmeticError):
            # Unavailable assembly evidence must never change the bore result.
            mate = None
        if mate:
            data["mating_shaft"] = mate
    return True, (f"{label} measures {diameter:.6g} mm across, offset {offset:.6g} mm. "
                  f"It clears the part with a complete {req.length:g} mm straight wall"), data


def _keepout_box(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    """A collision anywhere in the declared volume defeats the clearance claim."""
    from build123d import Plane, Solid

    part = _part(env, requirement.part)
    shape = part.shape
    center, size = requirement.center, requirement.size
    data = {"center": list(center), "size": list(size)}
    if min(size) <= CAVITY_TOLERANCE_MM or not shape.is_valid:
        return None, "need a valid solid and box sides greater than 0.01 mm", data
    # Contact within 5 micrometres per side is allowed. Clip only the empty
    # exterior so even a very long approach cannot overflow the CAD kernel.
    box = shape.bounding_box()
    lo = np.maximum(tuple(box.min), np.array(center) - np.array(size) / 2
                    + CAVITY_TOLERANCE_MM / 2)
    hi = np.minimum(tuple(box.max), np.array(center) + np.array(size) / 2
                    - CAVITY_TOLERANCE_MM / 2)
    if np.any(hi - lo <= 0):
        return False, f"the keep-out misses the bounds of '{part.name}', check its placement", data
    if np.any(hi - lo <= TOUCH_MM):
        return None, "the keep-out barely touches the bounds, check its placement", data
    probe = Solid.make_box(*map(float, hi - lo), plane=Plane(tuple(lo)))
    obstacles = _pocket_solids(probe, shape, common=True)
    volume = sum(abs(s.volume) for s in obstacles)
    if not np.isfinite(volume):
        return None, "could not measure the obstructing material", data
    data["intrusion_mm3"] = volume
    if obstacles:
        hit = max(obstacles, key=lambda s: abs(s.volume)).bounding_box()
        data["obstruction_bounds"] = [list(hit.min), list(hit.max)]
        location = ", ".join(f"{v:.2f}" for v in hit.center())
        return False, (f"'{part.name}' blocks the keep-out near ({location}) mm "
                       f"({volume:.4g} mm3 of material). Check the offset and opening"), data
    return True, f"'{part.name}' clears the entire box at the declared position", data


def _cylinder_min(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    """Check one fixed upright seat on the exact CAD solid. Subtract the part
    from a horizontal slab extending past every side. The connected volume of
    air containing the cylinder has to stop inside the slab on all four sides.
    This catches side openings between slices as well as a bare platform."""
    from build123d import Plane, Solid

    part = _part(env, requirement.part)
    shape = part.shape
    x, y, z = requirement.center
    d, h = requirement.diameter, requirement.depth
    data = {"diameter": d, "depth": h, "center": list(requirement.center), "axis": "+z"}
    if min(d, h) <= CAVITY_TOLERANCE_MM:
        return None, "the cylinder is too small for the 0.01 mm measurement tolerance", data
    if not shape.is_valid:
        return None, f"'{part.name}' is not a valid solid", data

    # Inset each contact surface by half the 0.01 mm tolerance. Reject a
    # misplaced or oversized target before constructing any probe solids.
    eps = CAVITY_TOLERANCE_MM / 2
    radius = d / 2 - eps
    box = shape.bounding_box()
    lo, hi = box.min, box.max
    what = f"the pocket in '{part.name}' ({d:g} mm diameter, {h:g} mm deep)"
    over = []
    for axis, start, end, low, high in (
        ("X", x - radius, x + radius, lo.X, hi.X),
        ("Y", y - radius, y + radius, lo.Y, hi.Y),
        ("Z", z, z + h - eps, lo.Z, hi.Z),
    ):
        if start < low or end > high:
            over.append(f"{axis} bounds {low:.5g}..{high:.5g} mm")
    if over:
        return False, (f"{what} extends outside the part at ({x:g}, {y:g}, {z:g}) mm. "
                       f"Check {', '.join(over)}"), data

    # The complete path, not just the final position. Even a lip well above
    # the stated depth must let the disc pass.
    path = Solid.make_cylinder(radius, hi.Z - z + 1, Plane((x, y, z + eps)))
    obstacles = _pocket_solids(path, shape, common=True)
    if obstacles:
        hit = max(obstacles, key=lambda s: abs(s.volume)).bounding_box()
        data["obstruction_bounds"] = [list(hit.min), list(hit.max)]
        return False, (f"{what} is too narrow or blocked on the way in from above. "
                       f"Check material at Z {hit.min.Z:.5g}..{hit.max.Z:.5g} mm"), data

    # A thin disc just below the floor must be wholly material. A ring alone,
    # a lower shelf somewhere below or a single contact point cannot support it.
    floor = Solid.make_cylinder(radius, eps, Plane((x, y, z - 2 * eps)))
    gaps = _pocket_solids(floor, shape, common=False)
    if gaps:
        gap = max(gaps, key=lambda s: abs(s.volume)).bounding_box()
        data["missing_floor_bounds"] = [list(gap.min), list(gap.max)]
        return False, (f"{what} lacks a solid floor under the full disc at z={z:g} mm. "
                       f"Check X {gap.min.X:.5g}..{gap.max.X:.5g}, Y {gap.min.Y:.5g}..{gap.max.Y:.5g} mm"), data

    slab = Solid.make_box(box.size.X + 2, box.size.Y + 2, h - 2 * eps,
                          Plane((lo.X - 1, lo.Y - 1, z + eps)))
    for space in _pocket_solids(slab, shape, common=False):
        if space.is_inside((x, y, z + h / 2)):
            bounds = space.bounding_box()
            if (bounds.min.X < lo.X - eps or bounds.max.X > hi.X + eps or
                    bounds.min.Y < lo.Y - eps or bounds.max.Y > hi.Y + eps):
                return False, f"{what} is open at the side within its required depth", data
            return True, f"{what} is supported and clear from above", data
    raise RuntimeError("could not locate the unobstructed cylinder in the free space")


def _outer_max(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    part = _part(env, requirement.part)
    actual = [float(v) for v in tuple(part.shape.bounding_box().size)]
    over = [f"{value - limit:.2f} mm too large along {letter.upper()}"
            for letter, value, limit in zip("xyz", actual, requirement.size, strict=True)
            if value > limit + OUTER_TOLERANCE_MM]
    data = {"size": list(requirement.size), "actual": actual}
    outside = "{:.1f} x {:.1f} x {:.1f} mm".format(*actual)
    if over:
        return False, f"'{part.name}' is {outside} outside: {', '.join(over)}", data
    return True, f"'{part.name}' is {outside} outside, within the limit", data


def _wall_min(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    from .min_wall import min_wall

    options = env.options.model_copy(update={"min_wall": requirement.value})
    result = min_wall(dataclasses.replace(env, options=options), _part(env, requirement.part))
    data = {"value": requirement.value, **result.data}
    text = result.message[0].lower() + result.message[1:].rstrip(".")
    if result.status == SKIPPED:
        return None, text.removeprefix("skipped: "), data
    # A tiny thin patch only warns for printability. It still violates a minimum
    # thickness requirement. The contract handles guessed targets separately.
    return result.status == PASS, text, data


def _matching_fits(env: CheckEnv, requirement):
    """Use the same cards for the verdict and its provenance. A blind peg's
    axial relief is always loose and says nothing about the fit of the peg in the hole."""
    from .fit_pairs import fit_report

    report = fit_report(env)
    if report is None:
        return
    for joint in report.joints:
        if joint.card.kind != requirement.card or (
                {joint.hosts["a"], joint.hosts["b"]} != set(requirement.between)):
            continue
        pairs = [m for m in report.measurements if m.pair.owner is joint.card]
        if any(m.pair.clearance.fit_class == requirement.fit_class
               and (requirement.card != "peg_hole" or m.pair.name == "radial") for m in pairs):
            yield joint, pairs


def _fit(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    a, b = requirement.between
    what = (f"{requirement.card.replace('_', ' ')} card with a "
            f"{requirement.fit_class.replace('_', ' ')} fit between '{a}' and '{b}'")
    matching = list(_matching_fits(env, requirement))
    if not matching:
        return False, f"the model has no {what}", {"cards": []}
    data = {"cards": [
        {"instance": joint.card.name, "joint_ok": joint.ok,
         "pairs": len(pairs), "pairs_failed": sum(not m.ok for m in pairs),
         "clearance_provenance": sorted({m.pair.clearance.provenance for m in pairs})}
        for joint, pairs in matching
    ]}
    good = [joint for joint, pairs in matching if joint.ok and all(m.ok for m in pairs)]
    if not good:
        return False, f"the {what} is there but fails `fit_pairs` (see those results)", data
    return True, (f"the {what} is built by '{good[0].card.name}' and all its clearances "
                  "measure as resolved"), data


def _reference_fit(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    from .reference_fit import pocket_reports

    what = f"pocket for '{requirement.reference}'"
    reports = [report for report in pocket_reports(env)
               if report.pocket.reference.name == requirement.reference]
    if requirement.fit_class:
        what = f"{requirement.fit_class} {what}"
        reports = [r for r in reports if r.pocket.fit == requirement.fit_class]
    data = {"pockets": [
        {"pocket": r.pocket.name, "fit_class": r.pocket.fit, "status": r.status,
         "target": r.pocket.clearance.target,
         "clearance_provenance": r.pocket.clearance.provenance}
        for r in reports
    ]}
    if not reports:
        return False, f"the model has no {what}", data
    failed = [r for r in reports if not r.ok]
    if failed:
        if requirement.fit_class == "hold":
            data["hold"] = {"verdict": "pocket_fails", "reference": requirement.reference}
        return False, (f"the {what} ('{failed[0].pocket.name}') is there but fails "
                       "`reference_fit` (see that result)"), data
    if requirement.fit_class == "hold":
        return _held(requirement, reports[0], data)
    first = reports[0].pocket
    gap = (f"{first.clearance.target:.2f} mm free per side once printed"
           if first.clearance.target >= 0 else
           f"{-first.clearance.target:.2f} mm of grip per side once printed")
    return True, (f"{len(reports)} {first.fit} pocket(s) for '{requirement.reference}' keep "
                  f"{gap}, as the fit resolver asked, and the way in and out is clear"), data


def _held(requirement, report, data: dict) -> tuple[bool | None, str, dict]:
    """A `hold` requirement read from its pocket's held check, never failing on a guess:
    met (on a guess) when the lip holds past the margin on a verified outline; NOT met only
    where no guessed number decides it, a verified outline whose lip does not reach past the
    loosest gap at all; otherwise not decided, with the reason."""
    held = report.data.get("held") or {}
    verdict = held.get("verdict")
    margin, words = held.get("margin_mm", 0.0), held.get("held_words", "")
    edge = held.get("edge") or {}
    rounding, rounding_from = edge.get("rounding_mm", 0.0), edge.get("from")
    sides = [row for row in held.get("bands", []) if row["kind"] == "side"]
    openings = {row["band"]: row["openings_guessed"] for row in sides
                if row.get("openings_guessed")}
    holding = set(held.get("held_bands") or []) | set(held.get("touching_bands") or [])
    sloped = [row for row in sides if row["band"] in holding and row.get("ends_on_rounding")]
    data["hold"] = {"verdict": verdict, "reference": requirement.reference,
                    "held_by": held.get("held_by"), "outline": held.get("outline"),
                    "margin_mm": margin, "way": held.get("way"), "pocket": report.pocket.name,
                    "flexible": bool(held.get("flexible")),
                    "rounding_mm": rounding, "rounding_from": rounding_from,
                    "on_rounding": [{"band": row["band"], "reach_mm": row["reach_max_mm"]}
                                    for row in sloped],
                    "openings_guessed": openings}
    slope = _slope_note(sloped, rounding)
    if verdict == "held":
        return True, (f"the lip reaches past the thing by at least {margin:g} mm beyond the "
                      f"loosest gap on {words}{slope}{_openings_note(openings)}"), data
    touching = held.get("touching_bands") or []
    if verdict == "short":
        reach = max((row["overlap_loose_mm"] for row in held.get("bands", [])
                     if row["band"] in touching and row["overlap_loose_mm"] is not None),
                    default=0.0)
        return None, (f"the lip reaches past the loosest gap by {reach:.2f} mm on "
                      f"{' and '.join(touching)}, under the {margin:g} mm margin, which is a "
                      f"guess. An optional lip test piece can check the fit{slope}"
                      f"{_openings_note(openings)}"), data
    if verdict == "not_held":
        said = "; ".join(_side_words(row, held) for row in sides) or "no side was found"
        text = (f"the lip does not hold the thing: {said}; a "
                "holding fit needs two opposite sides, each held along at least half of its "
                f"straight length with no gap over {held.get('side_gap', 0.4):.0%} of it, or "
                "all four corners")
        if openings:
            # An opening cut where a guessed position puts it decides a side: not decided.
            return None, text + _openings_note(openings), data
        return False, text, data
    return None, (f"The thing's outline is a guess, so the lip cannot be judged yet: as drawn "
                  f"it holds on {words}. An optional lip test piece can check the fit."), data


def _side_words(row: dict, held: dict) -> str:
    """One side of a held check in words: holds, or what it lacks."""
    band, share, gap = row["band"], row["share"], row.get("longest_gap_share")
    if row["holds"]:
        return f"{band} holds"
    if share < held.get("side_share", 0.5) - 1e-12:
        return f"{band} is held along {share:.0%} of its length"
    return (f"{band} has a gap of {gap or 0:.0%} of its length "
            f"({row.get('longest_gap_mm') or 0:.0f} mm)")


def _slope_note(sloped: list[dict], rounding: float) -> str:
    """Where the lip ends on the rounded part of a stated edge: a fact and what follows from
    it, never a verdict (Hotend does not compute the wedge)."""
    if not sloped:
        return ""
    reach = min(row["reach_max_mm"] for row in sloped)
    bands = ", ".join(row["band"] for row in sloped)
    return (f"; the lip ends {reach:.1f} mm in on an edge that rounds {rounding:.1f} mm in "
            f"({bands}): it bears on a slope, so a pull wedges it open; whether it holds "
            "depends on how stiff the lip and the wall are")


def _openings_note(openings: dict) -> str:
    if not openings:
        return ""
    named = ", ".join(f"{band}: {', '.join(ids)}" for band, ids in openings.items())
    return f"; openings at guessed positions break the lip ({named})"


def hold_question(env: CheckEnv, requirement) -> str:
    """The question of a `hold` requirement: the margin its lip must reach is a guess for the
    build's family."""
    from hotend_fit.materials import hold_margin

    resolver = env.ctx.fit
    facts = resolver.material
    family = facts.family or resolver.material_family or "this material"
    return (f"The {hold_margin(facts.flexible):g} mm the lip must reach past the gap is a guess "
            f"for {family}. An optional lip test piece can show whether the fit is too tight "
            "or too loose.")


def _first_hit(solid, origin: np.ndarray, direction: np.ndarray, reach: float) -> float | None:
    """How far from `origin` along `direction` a ray first runs into the material of
    `solid`: the nearest place where it enters. A ray that starts on a surface and leaves
    the material there (a thing resting on the floor, seen from the other side) is not
    stopped by it; one that starts inside the material is stopped at once (0)."""
    hits = solid.ray_cast(tuple(float(c) for c in origin),
                          tuple(float(c) for c in origin + direction * reach))
    found = sorted(
        (max(0.0, float(np.dot(np.asarray(hit.position) - origin, direction))),
         float(np.dot(np.asarray(hit.normal), direction)))
        for hit in hits)
    for distance, facing in found:
        if facing < -1e-6:
            return distance
        if facing > 1e-6 and distance > TOUCH_MM:
            return 0.0
    return None


def thing_travel(body, vertices: np.ndarray, solids: list, part_vertices: np.ndarray,
                 direction: np.ndarray) -> float | None:
    """How far a thing (`body`: its closed mesh as a manifold3d.Manifold, `vertices`: its
    corners) can move along `direction` before it meets one of `solids` (the parts as
    manifolds, in the same frame; `part_vertices`: their corners): the shortest of the
    rays from the thing's corners to the parts and from the parts' corners back to the
    thing. None when nothing is in its way. Two polyhedra first meet corner to face or
    edge to edge; the rays find the first exactly and the second to within the size of
    the facets, which on a rounded edge drawn with short pieces is a few hundredths.
    A thing that only slides along a surface it lies on is not stopped by it: the rays
    start GRAZE_MM inside the thing's outline."""
    span = float(np.linalg.norm(np.ptp(np.concatenate([vertices, part_vertices]), axis=0)))
    reach = span + 1.0
    best: float | None = None
    low, high = vertices.min(axis=0), vertices.max(axis=0)
    across = np.abs(direction) < 0.5
    inwards = np.where(across, np.sign((low + high) / 2.0 - vertices) * GRAZE_MM, 0.0)
    for vertex in vertices + inwards:
        for solid in solids:
            found = _first_hit(solid, vertex, direction, reach)
            if found is not None and (best is None or found < best):
                best = found
    # A corner of a part that lies ahead of the thing, inside its shadow.
    along = part_vertices @ direction
    near = (along >= float((vertices @ direction).min()) - 1e-9)
    near &= ((part_vertices >= low + GRAZE_MM)
             & (part_vertices <= high - GRAZE_MM))[:, across].all(axis=1)
    for vertex in part_vertices[near]:
        found = _first_hit(body, vertex, -direction, reach)
        if found is not None and (best is None or found < best):
            best = found
    return best


def _standoff(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    from hotend_fit.contract import AXES
    from hotend_fit.reference import _matrix_of

    from ..context import MissingFit

    resolver = env.ctx.fit
    pockets = [] if isinstance(resolver, MissingFit) else [
        pocket for pocket in getattr(resolver, "pockets", None) or []
        if pocket.reference.name == requirement.reference and pocket.at is not None]
    if not pockets:
        return False, (f"the model placed no pocket for '{requirement.reference}', so "
                       "nothing says where it sits"), {}
    pocket = pockets[0]
    reference = pocket.reference
    direction = np.array(AXES[requirement.side])
    thing = f"'{reference.label}'"
    face_level = float((reference.vertices @ direction).max())
    if requirement.feature:
        component = (getattr(resolver, "components", None) or {}).get(requirement.reference)
        feature = component.features.get(requirement.feature) if component else None
        proud = feature.solid if feature is not None else None
        if proud is None:
            return False, (f"'{requirement.reference}' has no feature "
                           f"'{requirement.feature}' that stands proud"), {}
        box = proud.bounding_box()
        corners = np.array([[x, y, z] for x in (box.min.X, box.max.X)
                            for y in (box.min.Y, box.max.Y) for z in (box.min.Z, box.max.Z)])
        face_level = float((corners @ direction).max())
        thing = f"the {feature.said_label} of {thing}"
    body = reference._solid()
    if body is None:
        return None, f"the mesh of '{requirement.reference}' is not closed", {}
    rotation, translation = _matrix_of(pocket.at)
    solids, corners, own, own_solid = [], [], None, None
    for part in env.parts:
        mesh = env.mesh(part)
        if mesh is None:
            return None, f"it could not be measured because {env.no_mesh_reason}", {}
        solid, error = mesh.manifold()
        if solid is None:
            return None, f"it could not be measured because {error}", {}
        # The parts in the reference's own frame.
        local = (np.asarray(mesh.vertices, dtype=np.float64) - translation) @ rotation
        matrix = np.column_stack([rotation.T, -rotation.T @ translation])
        solids.append(solid.transform(np.ascontiguousarray(matrix, dtype=np.float64)))
        corners.append(local)
        if part.name == requirement.part:
            own, own_solid = local, solids[-1]
    travel = thing_travel(body, reference.vertices, solids, np.concatenate(corners), direction)
    side = requirement.side.upper()
    data = {"reference": requirement.reference, "side": requirement.side,
            "feature": requirement.feature, "value": requirement.value,
            "at_most": requirement.at_most, "travel": travel,
            "thing_face": face_level, "part_face": float((own @ direction).max())}
    if travel is None:
        return False, (f"nothing holds '{reference.label}' on its {side} side, so "
                       f"'{requirement.part}' gives it no stand-off there"), data
    if requirement.region is not None:
        return _standoff_in_region(requirement, own_solid, direction, face_level, travel,
                                   float((own @ direction).max()), thing, data)
    standoff = data["part_face"] - face_level - travel
    data["standoff"] = standoff
    moved = (f"pushed {travel:.2f} mm towards {side}, as far as the parts let it go"
             if travel > 0.005 else f"resting against the parts on its {side} side")
    text = (f"with '{reference.label}' {moved}, '{requirement.part}' stands "
            f"{standoff:.2f} mm beyond {thing}")
    if standoff < requirement.value - 1e-6:
        return False, f"{text}; at least {requirement.value:g} mm is asked", data
    if requirement.at_most is not None and standoff > requirement.at_most + 1e-6:
        return False, f"{text}; at most {requirement.at_most:g} mm is allowed", data
    upper = f" and at most {requirement.at_most:g} mm" if requirement.at_most is not None else ""
    return True, f"{text} (at least {requirement.value:g} mm{upper} asked)", data


def _standoff_in_region(requirement, solid, direction: np.ndarray, face_level: float,
                        travel: float, outermost: float, thing: str,
                        data: dict) -> tuple[bool | None, str, dict]:
    """The stand-off over a rectangle across the side: rays come in from outside on a
    grid (REGION_SPACING_MM apart, the rectangle's edges included) and the first surface
    of the part each one meets is the part's face there."""
    axis = int(np.argmax(np.abs(direction)))
    others = [index for index in range(3) if index != axis]
    (a0, b0), (a1, b1) = requirement.region
    levels, missed, total = [], 0, 0
    start = outermost + 1.0
    for a in np.linspace(a0, a1, max(2, round((a1 - a0) / REGION_SPACING_MM) + 1)):
        for b in np.linspace(b0, b1, max(2, round((b1 - b0) / REGION_SPACING_MM) + 1)):
            origin = np.zeros(3)
            origin[others[0]], origin[others[1]] = a, b
            origin += direction * start
            total += 1
            found = _first_hit(solid, origin, -direction, start + 1000.0)
            if found is None:
                missed += 1
            else:
                levels.append(start - found)
    data.update({"region": [list(corner) for corner in requirement.region], "rays": total,
                 "open": missed})
    where = f"'{requirement.part}' over the stated region"
    if not levels:
        return False, f"{where} has no material beyond {thing}", data
    thinnest = min(levels) - face_level - travel
    thickest = max(levels) - face_level - travel
    data.update({"standoff": thinnest, "standoff_max": thickest})
    text = (f"{where} stands {thinnest:.2f} mm beyond {thing}"
            + (f" at its thinnest and {thickest:.2f} mm at its thickest"
               if thickest - thinnest > 0.005 else " everywhere"))
    if missed:
        return False, (f"{text}, but it is open at {missed} of {total} places measured, "
                       "so the region is not covered"), data
    if thinnest < requirement.value - 1e-6:
        return False, f"{text}; at least {requirement.value:g} mm is asked", data
    if requirement.at_most is not None and thickest > requirement.at_most + 1e-6:
        return False, f"{text}; at most {requirement.at_most:g} mm is allowed", data
    upper = f" and at most {requirement.at_most:g} mm" if requirement.at_most is not None else ""
    return True, f"{text} (at least {requirement.value:g} mm{upper} asked)", data


def _dimension(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    if requirement.axis is not None:
        shape = _part(env, requirement.part).shape
        size = tuple(shape.bounding_box(optimal=True).size)
        actual = float(size["xyz".index(requirement.axis)])
        delta = actual - requirement.value
        if not np.isfinite(delta):
            raise ValueError("non-finite part extent")
        # Decide on the unrounded extent. Keep exact decimal strings alongside
        # the compact protocol numbers for independent lock and refinement checks.
        data = {"value": requirement.value, "tolerance": requirement.tolerance,
                "axis": requirement.axis, "actual": actual, "error_mm": delta,
                "value_decimal": str(requirement.value),
                "tolerance_decimal": str(requirement.tolerance),
                "actual_decimal": str(actual)}
        if requirement.axis == "z":
            from .edit_geometry import sloped_top

            try:
                slope = sloped_top(shape)
            except (RuntimeError, ValueError, ArithmeticError):
                # Missing edit evidence must never change an extent check.
                slope = None
            if slope:
                data["sloped_top"] = slope
        return (requirement.value - requirement.tolerance <= actual <= requirement.value + requirement.tolerance,
                (f"'{requirement.part}' outside {requirement.axis.upper()} measures {actual:.10g} mm, "
                 f"target {requirement.value:g} +/- {requirement.tolerance:g} mm"), data)
    return None, (f"a dimension named in words ('{requirement.name}') has no place on the "
                  "solid that Hotend could find, so it cannot be measured; to have it "
                  "checked, state what must hold as `cavity_min`, `outer_max`, `wall_min`, "
                  "`standoff` or `fit`, or measure it yourself with the measure tool and say "
                  "so"), {"value": requirement.value, "tolerance": requirement.tolerance}


def _position(env: CheckEnv, requirement) -> tuple[bool, str, dict]:
    box = _part(env, requirement.part).shape.bounding_box(optimal=True)
    point = box.min if requirement.bound == "min" else box.max
    actual = float(tuple(point)["xyz".index(requirement.axis)])
    return _coordinate(requirement, actual, f"'{requirement.part}' {requirement.coordinate_label}",
                       {"bound": requirement.bound})


def _offset(env: CheckEnv, requirement) -> tuple[bool, str, dict]:
    axis = "xyz".index(requirement.axis)

    def datum(name, bound):
        box = _part(env, name).shape.bounding_box(optimal=True)
        lo, hi = float(tuple(box.min)[axis]), float(tuple(box.max)[axis])
        return {"min": lo, "max": hi, "center": (lo + hi) / 2}[bound]

    start, end = (datum(*pair) for pair in zip(requirement.between, requirement.bounds, strict=True))
    return _coordinate(requirement, end - start, requirement.coordinate_label, {
        "bounds": list(requirement.bounds), "start": start, "end": end,
    })


def _coordinate(requirement, actual, label, details) -> tuple[bool, str, dict]:
    value, tolerance = requirement.value, requirement.tolerance
    delta = actual - value
    if not math.isfinite(delta):
        raise ValueError("non-finite part coordinate")
    data = {**details, "axis": requirement.axis, "value": value,
            "tolerance": tolerance, "actual": actual, "error_mm": delta,
            "value_decimal": str(value), "tolerance_decimal": str(tolerance),
            "actual_decimal": str(actual)}
    text = f"{label} is {actual:.10g} mm, target {value:g} +/- {tolerance:g} mm"
    return value - tolerance <= actual <= value + tolerance, text, data


def _heat_limit(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    """The build's material's heat limit against the hottest the place of use gets; both are
    guesses with their reason (or a published figure with its source), and an assumed place
    is a guess too. Equal counts as met. No number for TPU, a filled filament or a family the
    table does not know: not checkable, with the reason."""
    from hotend_fit.materials import PLACES, heat_limit

    resolver = env.ctx.fit
    place = PLACES[requirement.place]
    limit = heat_limit(resolver.material_id or None, resolver.material_family or "")
    heat = {"place": requirement.place, "place_words": place.words,
            "place_peak_c": place.peak_c, "place_why": place.why,
            "place_from": requirement.place_from}
    where = place.words + (" (assumed)" if requirement.place_from == "assumed" else "")
    if isinstance(limit, str):
        return None, f"{limit}, so its heat {where} cannot be compared", {
            "heat": {**heat, "cannot": limit}}
    family = resolver.material.family or "this material"
    heat.update({"family": family, "limit_c": limit.limit_c, "limit_why": limit.why,
                 "limit_source": limit.source})
    met = limit.limit_c >= place.peak_c
    said = "keeps" if met else "does NOT keep"
    return met, (f"{family} {said} its shape {where}: it takes about {limit.limit_c:g} C "
                 f"(a guess: {limit.why}), the place gets up to about {place.peak_c:g} C "
                 f"(a guess: {place.why})"), {"heat": heat}


def _valid_mass(value, unit) -> bool:
    return (unit == "g" and isinstance(value, int | float)
            and not isinstance(value, bool) and 0 < value <= float_info.max)


def _thing_mass(env: CheckEnv, requirement, pocket) -> tuple[float | None, str, str]:
    """The thing's weight in grams, where it comes from and its provenance: the parameter
    `mass` names, else the stated mass of the component the pocket was made for."""
    if requirement.mass is not None:
        value = env.params.get(requirement.mass)
        spec = env.param_specs.get(requirement.mass, {})
        ok = _valid_mass(value, spec.get("unit"))
        return (float(value) if ok else None), f"parameter {requirement.mass}", str(
            spec.get("provenance", "guessed"))
    components = getattr(env.ctx.fit, "components", None) or {}
    for component in components.values():
        if component.reference is pocket.reference or component.id == pocket.reference.name:
            datum = component.envelope.get("mass")
            if datum is not None and _valid_mass(datum.value, datum.unit):
                return float(datum.value), f"component {component.id}", (
                    datum.provenance if datum.proven else "guessed")
    return None, "", ""


def _stability(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    """Whether the stand stays up with the thing on it (hotend_engine.stability): at a
    sparse and a solid print, the lean before it tips and, when the thing has a face that
    leans, a tap at its centre into that face. Never a failure: NOT met is a warning."""
    from build123d import CenterOf

    from hotend_fit import materials as m
    from hotend_fit.reference import _matrix_of

    from ..parts import density_g_cm3
    from ..stability import face, footprint, mesh_centre, stands
    from .reference_fit import pocket_reports

    found = {"tip_min_deg": m.TIP_MIN_DEG, "tip_why": m.TIP_MIN_WHY,
             "tap_n": m.TAP_FORCE_N, "tap_why": m.TAP_FORCE_WHY,
             "tap_factor": m.TAP_FACTOR, "tap_factor_why": m.TAP_FACTOR_WHY,
             "lean_min_deg": m.LEAN_MIN_DEG, "lean_why": m.LEAN_MIN_WHY,
             "face_share": m.FACE_SHARE, "face_why": m.FACE_WHY,
             "fills_why": m.STAND_FILLS_WHY, "provenance": m.STAND_PROVENANCE}
    data = {"stability": found}

    def cannot(reason: str) -> tuple[None, str, dict]:
        found["cannot"] = reason
        return None, reason, data

    placed = [r.pocket for r in pocket_reports(env)
              if r.pocket.reference.name == requirement.reference and r.pocket.at is not None]
    if not placed:
        return cannot(f"no '{requirement.reference}' is placed by a reference fit, so where "
                      "it stands is not known")
    pocket = placed[0]
    mass, mass_from, mass_provenance = _thing_mass(env, requirement, pocket)
    if mass is None:
        return cannot(f"the weight of '{requirement.reference}' is not known: give it as a "
                      "parameter in grams and name it in `mass`")
    density = density_g_cm3(env.ctx.material)
    if density is None:
        return cannot("the material's density is not known, so the stand's weight is not")
    parts = [part for part in env.parts if not requirement.parts or part.name in requirement.parts]
    points, volume, moment = [], 0.0, np.zeros(3)
    for part in parts:
        vertices, _ = part.shape.tessellate(0.1)
        points.append(np.array([tuple(v) for v in vertices], dtype=np.float64))
        size = float(part.shape.volume)
        centre = part.shape.center(CenterOf.MASS)
        volume += size
        moment += size * np.array([centre.X, centre.Y, centre.Z])
    if volume <= 0 or not points:
        return cannot("the stand's parts have no volume")
    every = np.concatenate(points)
    floor = float(every[:, 2].min())
    hull = footprint(every, floor)
    rotation, translation = _matrix_of(pocket.at)
    reference = pocket.reference
    thing_centre = mesh_centre(reference.vertices, reference.triangles) @ rotation.T + translation
    extents = reference.vertices.max(axis=0) - reference.vertices.min(axis=0)
    tilt, leaning, untapped = face(rotation, extents, flat_share=m.FACE_SHARE,
                                   near_deg=m.LEAN_MIN_DEG)
    fills = {}
    for fill in m.STAND_FILLS:
        fills[f"{fill:g}"] = stands(
            volume / 1000.0 * density * fill, moment / volume, mass, thing_centre, floor,
            hull, leaning, tip_min_deg=m.TIP_MIN_DEG, tap_n=m.TAP_FORCE_N,
            tap_factor=m.TAP_FACTOR)
    holds = [fill for fill, row in fills.items() if row["stands"]]
    found.update({"mass_g": mass, "mass_from": mass_from, "mass_provenance": mass_provenance,
                  "density_g_cm3": density, "stand_volume_mm3": volume,
                  "footprint": [[float(x), float(y)] for x, y in hull],
                  "floor_mm": floor, "lean_deg": tilt,
                  "lean_direction": None if leaning is None else [float(v) for v in leaning],
                  "not_tapped": untapped,
                  "fills": fills, "holds_at": holds, "one_fill": 0 < len(holds) < len(fills)})
    numbers = "; ".join(_stand_words(fill, row, m) for fill, row in fills.items())
    if untapped == "no_face":
        numbers += (f"; the tap is not checked: '{requirement.reference}' has no flat face to "
                    f"tap (a guess: {m.FACE_WHY})")
    elif untapped == "upright":
        numbers += (f"; the tap is not checked: its face stands {tilt:.0f} degrees from "
                    f"upright, within {m.LEAN_MIN_DEG:g} (a guess: {m.LEAN_MIN_WHY}), so which "
                    "way a tap pushes is not known")
    elif untapped == "flat":
        numbers += (f"; the tap is not checked: its face lies {90.0 - tilt:.0f} degrees from "
                    f"flat, within {m.LEAN_MIN_DEG:g} (a guess: {m.LEAN_MIN_WHY}), so a tap "
                    "does not push it sideways")
    numbers += (f". The thresholds are guesses: {m.TIP_MIN_DEG:g} degrees ({m.TIP_MIN_WHY}), "
                f"a {m.TAP_FORCE_N:g} N tap at the thing's centre, into its face "
                f"({m.TAP_FORCE_WHY}), outweighed {m.TAP_FACTOR:g} times ({m.TAP_FACTOR_WHY}); "
                "the downward part of a tap is left out")
    if len(holds) == len(fills):
        return True, (f"it stays up with '{requirement.reference}' on it at a sparse and at a "
                      f"solid print: {numbers}"), data
    if holds:
        which = "solid" if holds == [f"{m.STAND_FILLS[-1]:g}"] else "sparse"
        return True, (f"it stays up with '{requirement.reference}' on it only when printed "
                      f"{which}, so the fill decides it: {numbers}"), data
    return False, (f"it tips with '{requirement.reference}' on it at a sparse and at a solid "
                   f"print: {numbers}"), data


def _stand_words(fill: str, row: dict, m) -> str:
    """One fill of the stability check in words, with its figures."""
    inside = row["inside_mm"]
    where = ("outside the footprint" if inside is None or inside <= 0
             else f"{inside:.0f} mm inside the footprint")
    said = (f"at {fill} of solid ({row['mass_g']:.0f} g in all) the weight lies {where} and the "
            f"stand leans {max(row['tip_deg'], 0.0):.0f} degrees before it tips")
    if row["tap_checked"]:
        back = row.get("back_mm")
        said += (f"; a tap turns it with {row['tap_nm']:.3f} N m about the edge "
                 f"{0.0 if back is None else back:.0f} mm behind, its weight holds it with "
                 f"{row['weight_nm']:.3f} N m")
    return said


def _no_measure(env: CheckEnv, requirement) -> tuple[bool | None, str, dict]:
    return None, (f"Hotend has no measurement for a requirement of kind "
                  f"`{requirement.kind}`"), {}


_MEASURES = {"keepout_box": _keepout_box, "cavity_min": _cavity_min, "cylinder_min": _cylinder_min,
             "d_shaft": d_shaft, "thread_pair": thread_pair, "interface": interface,
             "through_bore": _through_bore, "outer_max": _outer_max, "wall_min": _wall_min,
             "fit": _fit, "dimension": _dimension, "position": _position, "offset": _offset,
             "reference_fit": _reference_fit,
             "standoff": _standoff, "heat_limit": _heat_limit, "stability": _stability}


def contract_questions(env: CheckEnv) -> list[dict]:
    """The optional checks that the contract leaves open (result `questions`)."""
    from hotend_fit.contract import open_questions, unlisted_questions

    if env.contract is None:
        return [question.model_dump(mode="json")
                for question in unlisted_questions(None, env.param_specs, env.params)]
    questions = [question.model_dump(mode="json")
                 for question in open_questions(env.contract, env.param_specs, env.params,
                                                unlisted=False)]
    _hold_questions(env, questions)
    asked = {question["requirement"] for question in questions}
    # A fit is only as sure as the clearances it was drawn with. On a printer that was
    # never calibrated the resolver hands out guessed ones, so the requirement rests on a
    # guess whatever tag the script gave it ("calibrated" says where the number should
    # come from, not that this printer has been measured).
    for requirement in env.contract.requirements:
        if requirement.id in asked or requirement.kind not in ("fit", "reference_fit"):
            continue
        # A fit to a bought part (`standard`: a screw, an insert) keeps its own verdict.
        if requirement.kind == "fit" and requirement.provenance != "calibrated":
            continue
        if "guessed" not in _clearance_provenances(env, requirement):
            continue
        if requirement.kind == "fit":
            text = (f"This printer has not been calibrated, so {requirement.subject()} is "
                    "drawn with guessed clearances. An optional fit gauge can test how tight it feels.")
        else:
            text = (f"Nobody has tried {requirement.subject()} with the real thing yet. "
                    "An optional ring gauge can test the fit.")
        questions.append({"requirement": requirement.id, "text": text, "guessed_params": []})
    # The guesses no requirement lists come last, so a list of guesses says first those a
    # requirement rests on, in the contract's order.
    for question in unlisted_questions(env.contract, env.param_specs, env.params):
        questions.append({"requirement": question.requirement, "text": question.text,
                          "guessed_params": list(question.guessed_params)})
    return questions


def _hold_questions(env: CheckEnv, questions: list[dict]) -> None:
    """Every `hold` requirement asks that its margin is a guess, in place of what the contract
    alone would ask, with the guessed sizes it lists: a hold row is never a plain pass while
    the margin is a guess."""
    from ..context import MissingFit

    if isinstance(env.ctx.fit, MissingFit):
        return
    specs = env.param_specs or {}
    for requirement in env.contract.requirements:
        if requirement.kind != "reference_fit" or requirement.fit_class != "hold":
            continue
        text = hold_question(env, requirement)
        if requirement.note.strip():
            text = f"{text} Note: {requirement.note.strip()}"
        guessed = [name for name in requirement.params
                   if specs.get(name, {}).get("provenance") == "guessed"]
        entry = {"requirement": requirement.id, "text": text, "guessed_params": guessed}
        at = next((i for i, q in enumerate(questions) if q["requirement"] == requirement.id), None)
        if at is None:
            questions.append(entry)
        else:
            questions[at] = {**entry, "guessed_params": questions[at]["guessed_params"] or guessed}


def _clearance_provenances(env: CheckEnv, requirement) -> set[str]:
    """Where the clearances behind a `fit` or `reference_fit` requirement come from."""
    from ..context import MissingFit

    found: set[str] = set()
    try:
        if requirement.kind == "reference_fit":
            resolver = env.ctx.fit
            if isinstance(resolver, MissingFit):
                return found
            for pocket in getattr(resolver, "pockets", None) or []:
                if pocket.reference.name == requirement.reference and (
                        requirement.fit_class in (None, pocket.fit)):
                    found |= {pocket.clearance.provenance, pocket.clearance.target_provenance}
            return found
        for _, pairs in _matching_fits(env, requirement):
            found.update(m.pair.clearance.provenance for m in pairs)
    except Exception:  # noqa: BLE001 - a fit that cannot be read is reported by its own check
        return found
    return found


def _hold_row(label: str, met: bool | None, text: str, question: dict | None,
              hold: dict) -> tuple[str, str]:
    """The status and message of a `hold` requirement: FAIL only where no
    guessed number decides it (the pocket fails, or a verified outline whose lip reaches past
    the loosest gap nowhere it must); met on a guess is a WARN with the margin's question;
    anything else is not decided, a WARN with the reason and the question."""
    asked = f" It rests on a guess: {question['text']}" if question else ""
    if hold["verdict"] in ("pocket_fails", "not_held") and met is False:
        return FAIL, f"{label} is not met: {text}."
    if met:
        return WARN, f"{label} is met: {text}.{asked}"
    ending = "" if text.endswith(".") else "."
    return WARN, f"{label} is not decided: {text}{ending}{asked}"


def target_sha256(requirement) -> str:
    # Preserve the target separately from its measured outcome. Changing a limit or
    # which reference it applies to must not silently pass a later correction.
    target = requirement.model_dump(mode="json", exclude={"note", "provenance"})
    if requirement.kind == "dimension" and requirement.axis is None:
        target.pop("axis", None)  # preserve hashes from before axis measurements
    target["params"] = sorted(target["params"])
    canonical = json.dumps(target, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode()).hexdigest()


def contract(env: CheckEnv) -> list[CheckResult]:
    if not env.options.contract and "contract" not in (env.options.only or ()):
        return []  # not asked for: no result at all, so older callers see no new line
    if env.contract is None:
        return [CheckResult("contract", SKIPPED, ERROR,
                            "Skipped: the model declares no CONTRACT.")]
    questions = {question["requirement"]: question for question in contract_questions(env)}
    results = []
    for requirement in env.contract.requirements:
        crashed: BaseException | None = None
        try:
            met, text, data = _MEASURES.get(requirement.kind, _no_measure)(env, requirement)
        except Exception as exc:  # noqa: BLE001 - OCCT and manifold3d raise unrelated types
            met, text, data = None, "it could not be measured", {}
            crashed = exc
        question = questions.get(requirement.id)
        parts = requirement.parts_named()
        data = round_floats({
            "target_sha256": target_sha256(requirement),
            "kind": "requirement", "requirement": requirement.id,
            "requirement_kind": requirement.kind, "provenance": requirement.provenance,
            "params": list(requirement.params), "parts": list(parts), "met": met,
            "question": question, "note": requirement.note, **data,
            # The class a fit was declared with, so a record of a print can name the fit
            # exactly as it was printed.
            **({"fit_class": requirement.fit_class}
               if requirement.kind in ("fit", "reference_fit") else {}),
            **({"reference": requirement.reference}
               if requirement.kind in ("reference_fit", "stability") else {}),
        })
        if requirement.kind == "interface":
            # Retain exact targets for independent verification on a fresh STEP import.
            data["interface_target"] = requirement.model_dump_json()
        label = f"Requirement '{requirement.id}' ({requirement.provenance})"
        hold = data.get("hold") if crashed is None else None
        if hold is not None:
            status, message = _hold_row(label, met, text, question, hold)
            results.append(CheckResult(
                "contract", status, ERROR, message, parts[0] if len(parts) == 1 else None, data,
            ))
            continue
        if met is None and crashed is None:
            # Not checkable: said, with the reason, and never counted as checked.
            data = {**data, "not_checkable": True, "reason": text}
        if question is not None:
            verdict = {True: "is met", False: "is NOT met", None: "is not checkable"}[met]
            if crashed is not None:
                verdict = "could not be measured (a fault in Hotend)"
            status = WARN
            message = f"{label} {verdict}: {text}. It rests on a guess: {question['text']}"
            if met is None and crashed is None:
                # What to measure comes first: a guess Hotend cannot check is the person's to
                # measure, and "not checkable" alone reads like nothing to do.
                message = (f"{question['text']} Not checkable: {label} {verdict}: {text}.")
        elif crashed is not None:
            # Not measured because Hotend failed is not proven.
            status = FAIL
            message = (f"Hotend could not measure {label.lower()}, so it is not proven. "
                       "The version is held back until the check runs. This is a fault in Hotend, not a verdict on the model: changing the model and building again may get past it.")
            data = {**data, "could_not_run": True,
                    "exception": f"{type(crashed).__name__}: {str(crashed)[:200]}"}
        elif met is None:
            status = SKIPPED
            message = f"Not checkable: {label.lower()} cannot be checked: {text}."
        elif met and (data.get("stability") or {}).get("one_fill"):
            status, message = WARN, f"{label} is met on a guess: {text}."
        elif met:
            status, message = PASS, f"{label} is met: {text}."
        elif requirement.kind in ("heat_limit", "stability"):
            status, message = WARN, f"{label} is NOT met: {text}."
        else:
            status, message = FAIL, f"{label} is not met: {text}."
        results.append(CheckResult(
            "contract", status, ERROR, message, parts[0] if len(parts) == 1 else None, data,
        ))
    if not results:
        results.append(CheckResult("contract", SKIPPED, ERROR,
                                   "Skipped: the CONTRACT lists no requirements."))
    return results
