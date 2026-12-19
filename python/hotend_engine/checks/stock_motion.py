"""Exact contact for a simple aligned rectangular drive and a coaxial stop."""

from __future__ import annotations

import math

from .engagement import overlap_volume
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids
from .prismatic import inspect_prismatic


def rectangular_pair(a, b, axis):
    """A housing can be the moving member. Geometry names the bar."""
    for bar, socket in ((a, b), (b, a)):
        if len(bar.faces()) != 6:
            continue
        profile = inspect_prismatic(bar, socket, axis)
        if profile and profile["engagement_mm"] > 1e-6:
            return {"profile": "prismatic", **profile}
    return None


def turned_stop(profile, travel):
    """A through collar needs a shoulder on the trailing end of the pin."""
    forward = (travel > 0) == (profile["pin"] == "moving")
    # A second shoulder can already be embedded at the opposite end.
    if profile["radial_gap_mm"] < -1e-6 or any(
            h and h["play_mm"] is not None and h["play_mm"] < -1e-6
            for h in profile["heads"]):
        return False, "interference before extraction"
    head = profile["heads"][0 if forward else 1]
    if head is None or head["play_mm"] is None:
        return False, "no shoulder stops extraction in this direction"
    distance = max(0., head["play_mm"])
    met = distance < abs(travel) - 1e-6
    return met, (f"shoulder contact after {distance:.6g} mm, "
                 f"tested stroke {abs(travel):.6g} mm. Pull force untested")


def rectangular_turn(a, b, profile, req, data):
    """Intersect the rotated spans with each pair of actual socket walls.

    At angle t a rectangle of spans u and v needs u*cos(t)+v*sin(t) along
    its first axis. The positive and negative sweeps have identical spans.
    First contact is on the increasing branch, before the diagonal peaks.
    """
    across = [i for i in range(3) if "xyz"[i] != req.axis]
    center = profile["moving_center"]
    if req.origin is not None and any(abs(req.origin[i] - center[i]) > 1e-6 for i in across):
        return None, "rotation axis misses the observed shaft center"
    if not profile["closed"]:
        return None, "an open guide cannot establish an enclosed rotating joint"
    # An angular stop is meaningful only for assemblies that fit at rest.
    overlap = overlap_volume(boolean_solids(a, b, common=True))
    if overlap > OVERLAP_TOLERANCE_MM3:
        data["overlap_mm3"] = overlap
        return False, f"the stock overlaps by {overlap:.6g} mm³ before rotation"
    if req.min_engagement_mm is not None:
        return None, "minimum journal engagement requires continuous cylindrical walls"
    u, v = (profile["moving_size"][i] for i in across)
    diagonal = math.hypot(u, v)
    gaps = profile["gaps_mm"]
    stops, clearance = [], math.inf
    for i, width, other in zip(across, (u, v), (v, u), strict=True):
        gap = min(gaps[s + "xyz"[i]] for s in ("-", "+"))
        if gap < -1e-8:
            return None, "possible interference below the volume threshold"
        available = width + 2 * max(0., gap)
        clearance = min(clearance, (available - diagonal) / 2)
        if available < diagonal - 1e-6:
            angle = math.atan2(other, width) - math.acos(available / diagonal)
            stops.append(max(0., math.degrees(angle)))
    if stops:
        play = data["first_contact_deg"] = min(stops)
        if req.behavior == "free_rotation":
            return False, f"shaft corner meets the socket at {play:.5g}° each way"
        return play <= req.max_play_deg + 1e-8, (
            f"first contact {play:.5g}° each way, limit {req.max_play_deg:g}°. Torque untested")
    if req.behavior == "drive":
        return False, "the whole shaft diagonal clears the socket without a drive stop"
    data["corner_clearance_mm"] = max(0., clearance)
    if clearance < req.min_gap_mm - 1e-6:
        return False, f"corner clearance {clearance:.6g} mm falls below the minimum"
    # Continue to the original independent whole-solid checks at sampled poses.
    return None
