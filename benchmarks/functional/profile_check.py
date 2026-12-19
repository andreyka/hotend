"""Connect the public measurement API to structured functional requirements.

This extends the original adapter with necessary conditions only. A contradiction
can refute the design. Passing a subset never upgrades an incomplete result.
There are no case names, text matching, reference designs or scoring calls here.
"""

from __future__ import annotations

from hotend_check import check as original

from hotend_engine.measure import run_queries
from hotend_engine.parts import NamedPart

_EPS = 1e-6


def _violates(request, defaults, kind, values):
    bounds = defaults.get(kind, (None, None))
    low = request.get("min_" + kind, bounds[0])
    high = request.get("max_" + kind, bounds[1])
    return any((low is not None and value < low - _EPS)
               or (high is not None and value > high + _EPS) for value in values)


def _contradiction(joint, spec, defaults):
    requested = spec["requirements"]
    if joint["profile"] == "prismatic":
        gaps = joint["gaps_mm"]
        # Only opposed walls define side clearance. An open channel can
        # intentionally contact the runner on its support face.
        opposed = []
        for axis in "xyz":
            lo, hi = gaps.get("-" + axis), gaps.get("+" + axis)
            if lo is not None and hi is not None:
                opposed.extend((lo, hi))
        if _violates(requested, defaults, "side_clearance", opposed):
            return True
        limit = requested.get("max_lash_deg")
        play = joint["play_deg"]
        return limit is not None and play is not None and play > limit + _EPS

    if _violates(requested, defaults, "radial_clearance",
                 [joint["min_radial_gap_mm"], joint["max_radial_gap_mm"]]):
        return True
    if joint["bore_type"] == "blind":
        depth = requested.get("seat_depth")
        return ((depth is not None and abs(joint["seat_depth_mm"] - depth) > _EPS)
                or _violates(requested, defaults, "floor", [joint["floor_mm"]]))
    if spec["kind"] == "retention":
        # Direction may be implicit in prose. Only reject when *neither*
        # end of the measured concentric pin can supply a sufficient stop.
        stops = [h for h in joint["heads"] if h and h["play_mm"] is not None]
        return not any(not _violates(requested, defaults, "shoulder",
                                     [head["shoulder_overlap_mm"]]) for head in stops)
    return False


def check(brief, parts):
    result = original(brief, parts)
    if result == "fail":
        return result
    for spec in brief["interfaces"]:
        if spec["hardware"]:
            continue
        a, b = spec["moving"], spec["fixed"]
        solids = [NamedPart(n, parts[n], "") for n in (a, b)]
        query = {"kind": "joint_profile", "moving": a, "fixed": b, "axis": spec["axis"]}
        joint, = run_queries(solids, (query,))
        if joint["ok"] and _contradiction(joint, spec, brief["defaults"]):
            return "fail"
    return result
