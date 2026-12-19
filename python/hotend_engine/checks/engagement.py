"""Relative rotation of two actual solids, independent of prescribed joint motion.

An interference witness bounds travel from the assembled pose along that
rotation. Clear samples cannot prove a whole arc is clear. These probes cannot
establish retention, rigidity, friction, strength or torque under load.
"""

from __future__ import annotations

import math

from .gear_profile import _bounded_solid
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids

# Try the requested limit first, then look inside in case the shapes line
# up again at the limit. Once blocked, refine the witness by bisection.
_FRACTIONS = (1.0, 0.75, 0.5, 0.25, 0.125, 0.0625)
MAX_SHAFT_TESTS = 1 + 2 * len(_FRACTIONS)


def overlap_volume(solids) -> float:
    """Validate each intersection solid before summing, including tiny slivers."""
    volumes = [float(s.volume) for s in solids]
    if any(not math.isfinite(v) or v <= 0 for v in volumes):
        raise ValueError("invalid motion intersection volume")
    return math.fsum(volumes)


def _axial_bounds(shape, local):
    _bounded_solid(shape)
    if not shape.is_valid or not 0 < shape.volume < math.inf:
        raise ValueError("invalid shaft solid")
    box = shape.moved(local).bounding_box()
    low, high = box.min.Z, box.max.Z
    if not -math.inf < low < high < math.inf:
        raise ValueError("invalid shaft bounds")
    return low, high


def shaft_engagement(driver, follower, origin, axis, *, max_play_deg=10.0,
                     max_tests=MAX_SHAFT_TESTS):
    """Hold the follower fixed. Probe the driver about the supplied world line.

    The limit is per direction. Each reported upper bound is the magnitude
    of a tested angle with positive interference above the motion tolerance.
    No lower bound follows from isolated clear poses, even during refinement.
    """
    from build123d import Axis, Plane

    from .rotor import _frame

    upper = {"negative": None, "positive": None}
    result = {"method": "locked_shaft_v1", "status": "inconclusive", "pair_tests": 0,
              "overlap_tolerance_mm3": OVERLAP_TOLERANCE_MM3, "initial_overlap_mm3": None,
              "play_upper_by_direction_deg": upper, "play_upper_deg": None, "probes": []}

    def measure(shape):
        result["pair_tests"] += 1
        return overlap_volume(boolean_solids(shape, follower, common=True))

    if type(max_play_deg) not in (int, float) or not 0 < max_play_deg <= 180:
        result["reason"] = "Use a positive angular limit up to 180 degrees per side."
        return result
    result["max_play_deg"] = max_play_deg
    try:
        origin, direction = _frame(origin, axis)
        line = Axis(origin, direction)
        # A rotation cannot change axial bounds. Separated wheels can
        # depend on hardware outside the model, even with no probe budget.
        local = Plane(origin, z_dir=direction).location.inverse()
        a, b = _axial_bounds(driver, local), _axial_bounds(follower, local)
        gap = max(a[0] - b[1], b[0] - a[1])
        if gap > 1e-6:
            result.update(status="separated", axial_gap_mm=gap, initial_overlap_mm3=0.0,
                          reason="The parts are axially separated. Check the external coupling.")
            return result
        if type(max_tests) is not int or max_tests < MAX_SHAFT_TESTS:
            result["reason"] = "Insufficient pair budget for shaft engagement probes."
            return result
        initial = result["initial_overlap_mm3"] = measure(driver)
        if initial > OVERLAP_TOLERANCE_MM3:
            result.update(status="clash", reason="The solids overlap before rotation.")
            return result
        low = {"negative": 0.0, "positive": 0.0}
        for fraction in _FRACTIONS:
            for side, sign in (("negative", -1), ("positive", 1)):
                angle = (max_play_deg * fraction if upper[side] is None
                         else (low[side] + upper[side]) / 2)
                volume = measure(driver.rotate(line, sign * angle))
                result["probes"].append({"angle_deg": sign * angle, "overlap_mm3": volume})
                if volume > OVERLAP_TOLERANCE_MM3:
                    upper[side] = angle
                elif upper[side] is not None:
                    low[side] = angle
    except Exception:  # noqa: BLE001 - invalid input or an unresolved CAD operation
        result["reason"] = "Could not resolve shaft solids, axis or intersections."
        return result

    if all(upper.values()):
        result.update(status="blocked", play_upper_deg=sum(upper.values()),
                      reason="Relative rotation produced interference in both directions.")
    elif any(upper.values()):
        result.update(status="one_sided", reason="Only one direction showed interference.")
    else:
        result.update(status="free_at_samples",
                      reason="No sampled relative rotation showed interference.")
    return result
