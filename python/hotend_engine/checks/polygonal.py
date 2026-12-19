"""Centered regular polygon drives, measured from complete extruded solids."""

from __future__ import annotations

import itertools
import math
from dataclasses import dataclass

from .engagement import overlap_volume
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids
from .prismatic import _matches

_EPS = 1e-6
_SIDES = (4, 6, 8, 10, 12)  # opposed flats, including square stock at arbitrary yaw


@dataclass(frozen=True)
class _Section:
    center: tuple
    radius: float
    phase: float
    low: float
    high: float


def _section(shape, i, sides, socket):
    """Read an end loop and verify that extruding the entire cap reproduces the part."""
    from build123d import GeomType, Solid

    if len(shape.solids()) != 1 or not shape.is_valid or not 0 < shape.volume < math.inf:
        return None
    caps = [f for f in shape.faces() if f.geom_type == GeomType.PLANE and
            all(abs(x) < 1e-10 for j, x in enumerate(f.normal_at()) if j != i)]
    if len(caps) != 2:
        return None
    cap, end = sorted(caps, key=lambda f: tuple(f.center())[i])
    low, high = tuple(cap.center())[i], tuple(end.center())[i]
    holes = cap.inner_wires()
    if high - low <= _EPS or len(holes) != int(socket) or len(cap.edges()) > 64:
        return None
    wire = holes[0] if socket else cap.outer_wire()
    points = [tuple(v) for v in wire.vertices()]
    edges = wire.edges()
    if len(points) != sides or len(edges) != sides:
        return None
    center = tuple(math.fsum(c) / sides for c in zip(*points, strict=True))
    r = math.dist(points[0], center)
    if not _EPS < r < math.inf or any(abs(math.dist(p, center) - r) > 1e-8 for p in points):
        return None
    chord = 2 * r * math.sin(math.pi / sides)
    if any(e.geom_type != GeomType.LINE or abs(e.length - chord) > 1e-8 for e in edges):
        return None
    u, v = (i + 1) % 3, (i + 2) % 3
    angles = sorted(math.atan2(p[v] - center[v], p[u] - center[u]) for p in points)
    if any(abs(b - a - math.tau / sides) > 1e-9 for a, b in itertools.pairwise(angles)):
        return None
    rebuilt = Solid.extrude(cap, tuple(high - low if j == i else 0 for j in range(3)))
    if not _matches(shape, rebuilt):
        return None
    return _Section(center, r, angles[0], low, high)


def polygonal_pair(a, b, axis, counts):
    """A bar has two caps and n walls. Its through socket needs an exterior too."""
    try:
        sides = min(counts) - 2
        if sides not in _SIDES or not sides + 3 <= max(counts) <= 32:
            return None
        bar_fixed = counts[1] < counts[0]
        bar, hub = (b, a) if bar_fixed else (a, b)
        i = "xyz".index(axis)
        pin = _section(bar, i, sides, False)
        if not pin:
            return None
        hole = _section(hub, i, sides, True)
        if not hole or any(abs(pin.center[j] - hole.center[j]) > 1e-8 for j in range(3) if j != i):
            return None
        lo, hi = max(pin.low, hole.low), min(pin.high, hole.high)
        if hi - lo <= _EPS:
            return None
        center = list(pin.center)
        center[i] = (lo + hi) / 2
        # Positive motion turns the pin forward or the housing backward.
        phase = math.remainder(pin.phase - hole.phase, math.tau / sides)
        return {"profile": "polygonal", "sides": sides, "center": center, "axis": axis,
                "bar_fixed": bar_fixed, "engagement_mm": hi - lo, "radius_mm": pin.radius,
                "apothem_mm": hole.radius * math.cos(math.pi / sides),
                "phase": -phase if bar_fixed else phase}
    except Exception:  # noqa: BLE001 - failed recognition supplies no geometric evidence
        return None


def polygonal_turn(a, b, profile, req, data):
    """Bound both directions including contact between samples.

    With half pitch h and relative angle t in [-h, h], a vertex of the
    bar reaches r*cos(h-|t|) along each wall normal. The maximum occurs
    at a half pitch. Check that pose on the actual solids before claiming
    a stop. Even a proven stop establishes no strength or torque capacity.
    """
    from build123d import Axis

    center, i = profile["center"], "xyz".index(req.axis)
    if req.origin is not None and any(abs(req.origin[j] - center[j]) > _EPS
                                      for j in range(3) if j != i):
        return None, "rotation axis misses the observed shaft center"
    overlap = overlap_volume(boolean_solids(a, b, common=True))
    if overlap > OVERLAP_TOLERANCE_MM3:
        data["overlap_mm3"] = overlap
        return False, "the polygonal shaft overlaps its socket before rotation"
    if req.min_engagement_mm is not None:
        return None, "minimum journal engagement requires continuous cylindrical walls"

    r, d, angle = profile["radius_mm"], profile["apothem_mm"], profile["phase"]
    half = math.pi / profile["sides"]
    if d < r * math.cos(half - abs(angle)) - 1e-9 or abs(r - d) <= _EPS:
        return None, "possible interference or near-tangent corner contact"
    report = {"profile": "polygonal", "sides": profile["sides"],
              "shaft_across_flats_mm": 2 * r * math.cos(half), "socket_across_flats_mm": 2 * d}
    data["drive_profile"] = report
    if d > r:
        report["can_spin"] = True
        if req.behavior == "drive":
            return False, "the entire shaft clears every flat without a drive stop"
        data["corner_clearance_mm"] = d - r
        if d - r < req.min_gap_mm - _EPS:
            return False, f"corner clearance {d - r:.6g} mm falls below the minimum"
        if req.max_gap_mm is not None and d - r * math.cos(half) > req.max_gap_mm + _EPS:
            return False, "clearance at parallel flats exceeds the maximum"
        return None  # continue with independent whole-body rotation checks

    line = Axis(center, tuple(int(j == i) for j in range(3)))
    witness = a.rotate(line, math.degrees(half - angle))
    volume = overlap_volume(boolean_solids(witness, b, common=True))
    if volume <= OVERLAP_TOLERANCE_MM3:
        return None, "the solid intersection does not confirm a polygonal stop"
    bound = half - math.acos(d / r)
    positive, negative = (max(0., math.degrees(bound + t)) for t in (-angle, angle))
    report.update(can_spin=False, play_positive_deg=positive, play_negative_deg=negative,
                  witness_overlap_mm3=volume)
    data["first_contact_deg"] = min(positive, negative)
    note = f"first contact +{positive:.5g}° and -{negative:.5g}°"
    if req.behavior == "free_rotation":
        return False, note
    return max(positive, negative) <= req.max_play_deg + 1e-8, (
        f"{note}, limit {req.max_play_deg:g}° each way. Torque untested")
