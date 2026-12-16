"""Sampled rigid travel and continuous translation checks on the worker's reloaded B-rep.

Every moving part is compared to every other part, including moving peers.
No declaration can exempt a pair or choose a tolerance. The existing worker
wall, CPU and memory limits also apply to these OpenCascade operations.
"""

from __future__ import annotations

import math
from itertools import combinations

from .base import ERROR, FAIL, PASS, WARN, WARNING, CheckEnv, CheckResult
from .intersect import OVERLAP_TOLERANCE_MM3, _boxes_overlap, boolean_solids
from .mechanism import check_links, findings, sample_gaps
from .translation import coverage, outside_assembly

# Across all paths together, including broad-phase rejections and both endpoints.
MAX_PAIR_TESTS = 512
# Shared by the entire motion request, after reserving every declared pair
# test and both solid contact probes per gear mesh.
_MAX_TURN_PAIRS = 24
_MAX_TURN_INTERSECTIONS = 6


def _pose(shape, move, fraction: float):
    from build123d import Axis

    if fraction == 0:
        return shape
    rotation = move.rotate
    if rotation:
        shape = shape.rotate(Axis(rotation.origin, rotation.axis), fraction * rotation.degrees)
    if any(move.translate):
        shape = shape.translate(tuple(fraction * value for value in move.translate))
    return shape


def _bounds(shape):
    box = shape.bounding_box()
    for low, high in zip(tuple(box.min), tuple(box.max), strict=True):
        if not (math.isfinite(low) and math.isfinite(high) and low < high):
            raise ValueError("invalid motion bounds")
    return box


def _overlap(a, b) -> float:
    volumes = [float(s.volume) for s in boolean_solids(a, b, common=True)]
    if any(not math.isfinite(v) or v <= 0 for v in volumes):
        raise ValueError("invalid motion intersection volume")
    return math.fsum(volumes)


def _collision(data, a, b, fraction, volume, step=None):
    method = "box_sweep" if step is None else "sample"
    position = "between samples" if step is None else f"at sample {step}/{data['steps']}"
    data["collision"] = {
        "parts": [a, b], "step": step, "method": method,
        # CheckResult rounds JSON numbers to four decimal places. Preserve
        # the actual replay position too, even for very narrow collisions.
        "fraction": fraction, "fraction_decimal": repr(fraction), "volume_mm3": volume,
    }
    return CheckResult(
        "motion", FAIL, ERROR,
        f"On path '{data['path']}', '{a}' and '{b}' overlap by {volume:.5g} mm³ "
        f"{position} ({100 * fraction:.6g}% of travel). "
        "Check the path and leave room for both parts.", data=data,
    )


def _turn_probe(path, shapes, boxes, poses, fixed, budget):
    """Look beyond short declared rotations, without changing path coverage."""
    from build123d import Axis

    result = {"method": "fixed_obstacle_v1", "status": "sampled",
              "pairs_checked": 0, "solid_intersections": 0}
    # Give separate cranks and arms priority over the gears themselves.
    gears = {name for link in path.mechanism.links if link.kind != "shaft"
             for name in (link.driver, link.follower)}
    moves = sorted(path.moves, key=lambda move: move.part in gears)
    try:
        for input_deg, angles in poses:
            for move in moves:
                a = move.part
                if a not in angles:
                    continue
                angle = angles[a]
                declared = move.rotate.degrees
                limits = path.mechanism.joints[a].limits
                if (angle * declared <= 0 or not abs(declared) < abs(angle) < 360 - 1e-6
                        or (limits and not limits[0] <= angle <= limits[1])):
                    continue
                if not budget["pairs"] or not budget["solids"]:
                    return result
                axis = Axis(move.rotate.origin, move.rotate.axis)
                placed = shapes[a].rotate(axis, angle)
                bounds = _bounds(placed)
                for b in fixed:
                    if not budget["pairs"] or not budget["solids"]:
                        return result
                    budget["pairs"] -= 1
                    result["pairs_checked"] += 1
                    if not _boxes_overlap(bounds, boxes[b]):
                        continue
                    budget["solids"] -= 1
                    result["solid_intersections"] += 1
                    volume = _overlap(placed, shapes[b])
                    if volume > OVERLAP_TOLERANCE_MM3:
                        result.update(status="collision", parts=[a, b], input_deg=input_deg,
                                      part_deg=angle, volume_mm3=volume)
                        return result
    except Exception:  # noqa: BLE001 - optional CAD replay cannot fail the declared travel
        result["status"] = "incomplete"
    return result


def _path_result(path, shapes, boxes, pairs, *, probe_budget=True, turn_budget=None) -> CheckResult:
    proofs, witness = coverage(path, shapes, pairs, OVERLAP_TOLERANCE_MM3)
    data = {
        **proofs, "path": path.id,
        "steps": path.steps, "samples": path.steps + 1, "poses_checked": 0,
        "moves": [move.model_dump(mode="json", exclude_none=True) for move in path.moves],
        "pairs_per_pose": len(pairs), "pairs_checked": 0, "solid_intersections": 0,
        "overlap_tolerance_mm3": OVERLAP_TOLERANCE_MM3,
    }
    mechanism = path.mechanism
    if mechanism:
        data["mechanism"] = mechanism.model_dump(mode="json", exclude_none=True)
    moves = {move.part: move for move in path.moves}
    # Match the actual floating-point transform used by the kernel. An
    # irrational extremum can round to exactly the next scheduled sample.
    replay = float(witness[0]) if witness else None
    for step in range(path.steps + 1):
        fraction = step / path.steps
        # Replay an interior hit before the next scheduled pose. Both outcomes
        # stop this path, so a replay never increases the pair-test budget.
        if replay is not None and replay < fraction:
            _, a, b = witness
            actual = [_pose(shapes[name], moves[name], replay)
                      if name in moves else shapes[name] for name in (a, b)]
            data["pairs_checked"] += 1
            data["solid_intersections"] += 1
            volume = _overlap(*actual)
            if volume > OVERLAP_TOLERANCE_MM3:
                return _collision(data, a, b, replay, volume)
            raise ValueError("box sweep and solid replay disagree")

        # Always start at the original pose. Mutating it or composing successive
        # transforms would change subsequent paths and accumulate drift.
        placed = shapes.copy()
        bounds = boxes.copy()
        for move in path.moves:
            placed[move.part] = _pose(shapes[move.part], move, fraction)
            bounds[move.part] = _bounds(placed[move.part])
        for a, b in pairs:
            data["pairs_checked"] += 1
            if not _boxes_overlap(bounds[a], bounds[b]):
                continue
            data["solid_intersections"] += 1
            volume = _overlap(placed[a], placed[b])
            if volume > OVERLAP_TOLERANCE_MM3:
                return _collision(data, a, b, fraction, volume, step)
        if replay == fraction:
            raise ValueError("box sweep and sampled solids disagree")
        if mechanism:
            # First rule out actual collisions at rest. The two deliberately
            # misphased probes below are not poses on the requested path.
            problem = None
            if step == 0 and mechanism.links:
                problem = check_links(mechanism, placed, data, _overlap)
            problem = problem or sample_gaps(mechanism, placed, data, step)
            if problem:
                return CheckResult("motion", FAIL, ERROR,
                                   f"On path '{path.id}', {problem}", data=data)
        data["poses_checked"] += 1
    if data["continuous"]:
        message = (
            f"No solid overlap above {OVERLAP_TOLERANCE_MM3:g} mm³ throughout the linear "
            f"travel of '{path.id}'. Physical fit remains unverified."
        )
    else:
        message = (
            f"No solid overlap above {OVERLAP_TOLERANCE_MM3:g} mm³ at the {path.steps + 1} "
            f"sampled positions of '{path.id}'. Travel between samples remains unverified "
            f"for {data['sampled_only_pairs']} of {len(pairs)} pairs. Physical fit is unverified."
        )
    if mechanism and mechanism.removal:
        part = path.moves[0].part
        if not outside_assembly(path.moves[0], shapes):
            return CheckResult("motion", FAIL, ERROR,
                               f"Removal {mechanism.removal} leaves '{part}' within the assembly "
                               "bounds. Increase travel until the part is fully outside.", data=data)
        message = f"Removal {mechanism.removal} takes '{part}' outside the remaining parts. {message}"
    if summary := findings(data):
        message = f"{summary} {message}"
    if mechanism and data.get("transmissions"):
        from .dynamics import simulate
        from .dynamics import summary as physics_summary

        if probe_budget:
            fixed = [name for name in shapes if name not in moves]
            extra = fixed and turn_budget and all(turn_budget.values())
            poses = [] if extra else None
            data["physics"] = simulate(mechanism, shapes, data, overlap=_overlap, turn_poses=poses)
            if poses:
                probe = _turn_probe(path, shapes, boxes, poses, fixed, turn_budget)
                if probe["pairs_checked"] or probe["status"] == "incomplete":
                    data["physics"]["turn_probe"] = probe
        else:
            data["physics"] = {"method": "section_contact_v1", "status": "inconclusive",
                               "reason": "No remaining pair budget for 3D contact probes."}
        message = f"{physics_summary(data['physics'])} {message}"
        probe = data["physics"].get("turn_probe", {})
        if probe.get("status") == "collision":
            a, b = probe["parts"]
            message = (f"Beyond declared travel on '{path.id}', continued rotation would overlap "
                       f"'{a}' and fixed '{b}' by {probe['volume_mm3']:.5g} mm³ at "
                       f"{probe['input_deg']:.5g}° input. Check room if continuous drive is needed. "
                       + message)
            return CheckResult("motion", WARN, WARNING, message, data=data)
        if data["physics"]["status"] != "consistent":
            return CheckResult("motion", WARN, WARNING, message, data=data)
    return CheckResult("motion", PASS, ERROR, message, data=data)


def check_motion(env: CheckEnv) -> list[CheckResult]:
    """Run only when the source declares MOTION. A partial run never passes."""
    if env.motion is None:
        return []

    def refuse(reason):
        return [CheckResult(
            "motion", FAIL, ERROR, f"Motion could not be checked. {reason}",
            data={"scope": "sampled_rigid_motion", "continuous": False, "could_not_run": True},
        )]

    shapes = {p.name: p.shape for p in env.parts}
    if len(shapes) < 2 or len(shapes) != len(env.parts):
        return refuse("Provide at least two distinct named parts.")
    total = 0
    probes = 0
    removed = 0
    for path in env.motion.paths:
        moving = {move.part for move in path.moves}
        required = set(moving)
        if path.mechanism:
            required.update(part for gap in path.mechanism.interfaces for part in gap.parts)
            per_mesh = 2 * sum(link.kind in ("spur", "bevel") for link in path.mechanism.links)
            total += per_mesh  # locked-follower engagement at rest
            probes += per_mesh  # optional full-solid replay of simulated contact
        if not required.issubset(shapes):
            return refuse(f"Path '{path.id}' names a missing part.")
        # Count before enumerating. A model with many stationary bodies
        # must not send the broad phase through quadratically many pairs.
        m = len(moving)
        n = len(shapes)
        if path.mechanism and path.mechanism.removal:
            n -= removed
            if n < 2:
                return refuse("Leave at least one part in place as the base for assembly.")
            removed += 1
        total += (path.steps + 1) * (m * (n - m) + m * (m - 1) // 2)
    if total > MAX_PAIR_TESTS:
        return refuse(f"The paths need {total} pair tests, above the {MAX_PAIR_TESTS} limit. "
                      "Reduce the number of paths, moving parts or steps.")
    for name, shape in shapes.items():
        if not shape.is_valid or len(shape.solids()) != 1:
            return refuse(f"Part '{name}' must be one valid solid.")
        volume = float(shape.volume)
        if not math.isfinite(volume) or volume <= 0:
            return refuse(f"Part '{name}' needs a positive finite volume.")
    boxes = {name: _bounds(shape) for name, shape in shapes.items()}
    rows = []
    remaining = shapes.copy()
    turn_budget = {"pairs": min(_MAX_TURN_PAIRS, max(0, MAX_PAIR_TESTS - total - probes)),
                   "solids": _MAX_TURN_INTERSECTIONS}
    for path in env.motion.paths:
        # Only earlier successful removals change the scene, and only for
        # later removals. Ordinary motion always tests the complete assembly.
        stage = path.mechanism and path.mechanism.removal
        scene = remaining if stage else shapes
        moving = {move.part for move in path.moves}
        pairs = [(a, b) for a, b in combinations(scene, 2) if a in moving or b in moving]
        row = _path_result(path, scene, boxes, pairs, probe_budget=total + probes <= MAX_PAIR_TESTS,
                           turn_budget=turn_budget)
        rows.append(row)
        if stage:
            if row.status != PASS:
                break
            del remaining[path.moves[0].part]
    return rows
