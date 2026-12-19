"""Exact contact for a straight sided drive and a coaxial stop."""

from __future__ import annotations

import math

from .engagement import overlap_volume
from .interface_features import RotationAxis
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids
from .polygonal import polygonal_pair, polygonal_turn
from .prismatic import inspect_prismatic


def stock_pair(a, b, axis):
    """A housing can be the moving member. Geometry names the bar."""
    counts = [len(s.faces()) for s in (a, b)]
    if min(counts) == 6 and 7 <= max(counts) <= 32:
        bar_fixed = counts[1] == 6
        bar, socket = (b, a) if bar_fixed else (a, b)
        profile = inspect_prismatic(bar, socket, axis, include_blind=True)
        if profile and profile["engagement_mm"] > 1e-6:
            return {"profile": "prismatic", "bar_fixed": bar_fixed, **profile}
    return polygonal_pair(a, b, axis, counts)


def stock_axis(profile, names):
    """Identify one common line on an enclosed centered bar and its housing."""
    bar, socket = names[::-1] if profile.get("bar_fixed") else names
    axis = profile["axis"]
    if profile["profile"] == "polygonal":
        return RotationAxis(bar, socket, tuple(profile["center"]), axis)
    if not profile["closed"]:
        return None
    i = "xyz".index(axis)
    center, opening = list(profile["moving_center"]), profile["opening_center"]
    if any(abs(center[j] - opening[j]) > 1e-6 for j in range(3) if j != i):
        return None
    # Use the midpoint of the actual engagement, even on a protruding shaft.
    start = max(center[i] - profile["moving_size"][i] / 2,
                opening[i] - profile["opening_size"][i] / 2)
    center[i] = start + profile["engagement_mm"] / 2
    return RotationAxis(bar, socket, tuple(center), axis)


def stock_axes(shapes, names):
    a, b = (shapes[n] for n in names)
    for axis in "xyz":
        if profile := stock_pair(a, b, axis):
            line = stock_axis(profile, names)
            if line is not None:
                yield line


def stock_turn(a, b, profile, req, data):
    """Return a ruling or let the caller check the whole rotation independently."""
    if profile["profile"] == "polygonal":
        return polygonal_turn(a, b, profile, req, data)
    return rectangular_turn(a, b, profile, req, data)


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
    if profile.get("seat_gap_mm", 0.) < -1e-8:
        return None, "possible floor interference below the volume threshold"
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
    if not stops and clearance < -1e-9:
        return None, "near-tangent corner contact is unresolved"
    data["drive_profile"] = {"profile": "rectangular", "can_spin": not stops}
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
