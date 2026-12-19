"""Nominal stock measurements for CAD inspection and repeatable interface checks."""

from __future__ import annotations

import math

from .prismatic import inspect_prismatic
from .turned import inspect_turned

_EPS = 1e-6  # arithmetic noise, in mm


def inspect_joint(moving, fixed, axis: str) -> dict | None:
    """Measure one assembled pair. Recognition failure never certifies clearance."""
    if axis not in ("x", "y", "z"):
        return None
    if any(len(s.solids()) != 1 or not s.is_valid or len(s.faces()) > 32
           for s in (moving, fixed)):
        return None
    turned = inspect_turned(moving, fixed, axis)
    if turned:
        return {"profile": "turned", **turned}
    linear = inspect_prismatic(moving, fixed, axis, include_blind=True)
    if linear and linear["engagement_mm"] > _EPS:
        return {"profile": "prismatic", **linear}
    return None


def _values(section, req):
    yield "engagement", [section["engagement_mm"]]
    if section.get("kind") == "blind":
        for name in ("floor", "seat_depth", "flush"):
            yield name, [section[name + "_mm"]]
    if section["profile"] == "polygonal":
        # Only call the clearance a wall-to-wall gap when the flats oppose.
        if abs(section["phase"]) <= 1e-9:
            radius = section["radius_mm"] * math.cos(math.pi / section["sides"])
            yield "side_gap", [section["apothem_mm"] - radius]
        return
    if section["profile"] == "prismatic":
        gaps = section["gaps_mm"]
        # An open channel has a support face but no opposing wall on that axis.
        opposed = []
        for axis in "xyz":
            lo, hi = gaps.get("-" + axis), gaps.get("+" + axis)
            if lo is not None and hi is not None:
                opposed.extend((lo, hi))
        if opposed:
            yield "side_gap", opposed
        return

    yield "radial_gap", [section["min_radial_gap_mm"], section["max_radial_gap_mm"]]
    if req.behavior == "retention":
        # Translating the socket is the reverse of translating the pin.
        positive = (req.travel_mm > 0) == (section["pin"] == "moving")
        head = section["heads"][0 if positive else 1]
        if head:
            yield "shoulder_overlap", [head["shoulder_overlap_mm"]]
            if head["play_mm"] is not None:
                yield "axial_play", [head["play_mm"]]


def assess(section, req, data):
    """Return True only when every requested interval covers every applicable face."""
    requested = req.profile_limits.intervals() if req.profile_limits else {}
    values = {} if not section else dict(_values(section, req))
    if section:
        data["profile_type"] = section["profile"]
        data["profile_mm"] = {name: [min(v), max(v)] for name, v in values.items()}
    if not requested:
        return True, ""
    data["profile_targets_mm"] = requested
    missing = []
    for name, (low, high) in requested.items():
        if name not in values:
            missing.append(name)
            continue
        observed = values[name]
        if min(observed) < low - _EPS or max(observed) > high + _EPS:
            actual = f"{min(observed):.6g} to {max(observed):.6g}"
            return False, (f"{name} measured {actual} mm, outside "
                           f"{low:.6g} to {high:.6g} mm")
    if missing:
        return None, "unsupported or ambiguous joint profile for " + ", ".join(missing)
    return True, "Profile within limits. "
