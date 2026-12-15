"""Sampled rigid travel and continuous translation checks on the worker's reloaded B-rep.

Every moving part is compared to every other part, including moving peers.
No declaration can exempt a pair or choose a tolerance. The existing worker
wall, CPU and memory limits also apply to these OpenCascade operations.
"""

from __future__ import annotations

import math
from itertools import combinations

from .base import ERROR, FAIL, PASS, CheckEnv, CheckResult
from .intersect import OVERLAP_TOLERANCE_MM3, _boxes_overlap, boolean_solids
from .translation import coverage

# Across all paths together, including broad-phase rejections and both endpoints.
MAX_PAIR_TESTS = 512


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


def _path_result(path, shapes, boxes, pairs) -> CheckResult:
    proofs, witness = coverage(path, shapes, pairs, OVERLAP_TOLERANCE_MM3)
    data = {
        **proofs, "path": path.id,
        "steps": path.steps, "samples": path.steps + 1, "poses_checked": 0,
        "moves": [move.model_dump(mode="json", exclude_none=True) for move in path.moves],
        "pairs_per_pose": len(pairs), "pairs_checked": 0, "solid_intersections": 0,
        "overlap_tolerance_mm3": OVERLAP_TOLERANCE_MM3,
    }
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
    for path in env.motion.paths:
        moving = {move.part for move in path.moves}
        if not moving.issubset(shapes):
            return refuse(f"Path '{path.id}' names a missing part.")
        # Count before enumerating. A model with many stationary bodies
        # must not send the broad phase through quadratically many pairs.
        m = len(moving)
        total += (path.steps + 1) * (m * (len(shapes) - m) + m * (m - 1) // 2)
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
    for path in env.motion.paths:
        moving = {move.part for move in path.moves}
        pairs = [(a, b) for a, b in combinations(shapes, 2) if a in moving or b in moving]
        rows.append(_path_result(path, shapes, boxes, pairs))
    return rows
