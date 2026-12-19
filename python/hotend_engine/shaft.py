"""Test a finite round shaft or tool against real solids in the assembled pose."""

from __future__ import annotations

import math

from .checks.engagement import overlap_volume
from .checks.intersect import _boxes_overlap, boolean_solids
from .reference_io import MAX_COORDINATE_MM

# Bound interactive work. A skipped body must never turn into a clearance verdict.
_MAX_FACES = 4096
_MAX_PARTS = 32
_MIN_MM = 1e-5


def _length(value, *, optional=False):
    return (type(value) in (int, float) and 0 <= value <= MAX_COORDINATE_MM
            and (value >= _MIN_MM or (optional and value == 0)))


def _intrusion(gauge, local, shape):
    """Extent of the actual shared material along the probe, including buried ends."""
    common = list(boolean_solids(gauge, shape, common=True))
    if not common:
        return None
    volume = overlap_volume(common)
    boxes = [s.moved(local).bounding_box() for s in common]
    low, high = min(b.min.Z for b in boxes), max(b.max.Z for b in boxes)
    if not -math.inf < low < high < math.inf or volume <= 0:
        raise ValueError("could not resolve the limits of the obstruction")
    # These are extrema. Multiple thin webs need not fill the whole interval.
    return {"overlap_mm3": volume, "first_mm": low, "last_mm": high}


def clearance(shapes, start, end, diameter, gap=0):
    """Return a bounded inventory. A radial allowance never extends the end caps."""
    from build123d import Plane, Solid

    for point in (start, end):
        if (not isinstance(point, (tuple, list)) or len(point) != 3
                or not all(type(c) in (int, float) and abs(c) <= MAX_COORDINATE_MM for c in point)):
            raise ValueError("start and end must each be three finite world coordinates in mm")
    length = math.dist(start, end)
    if length < _MIN_MM or not _length(diameter) or not _length(gap, optional=True):
        raise ValueError("check shaft length, positive diameter_mm and nonnegative radial_gap_mm")
    if not 1 <= len(shapes) <= _MAX_PARTS:
        raise ValueError("select one part for shaft_clearance in a large assembly")

    axis = tuple((b - a) / length for a, b in zip(start, end, strict=True))
    frame = Plane(origin=start, z_dir=axis)
    local = frame.location.inverse()
    rod = Solid.make_cylinder(diameter / 2, length, plane=frame)
    envelope = Solid.make_cylinder(diameter / 2 + gap, length, plane=frame) if gap else rod
    bounds = envelope.bounding_box()
    budget = _MAX_FACES
    hits = []
    for name, shape in shapes.items():
        if not _boxes_overlap(bounds, shape.bounding_box()):
            continue
        budget -= len(shape.faces())
        if budget < 0:
            raise ValueError("shaft_clearance is too complex. Select one simpler part")
        if not shape.solids() or not shape.is_valid:
            raise ValueError(f"cannot check the shaft against invalid solid {name!r}")
        hit = _intrusion(rod, local, shape)
        if hit:
            hits.append({"part": name, "status": "blocked", **hit})
        elif gap and (margin := _intrusion(envelope, local, shape)):
            hits.append({"part": name, "status": "tight", **margin})

    hits.sort(key=lambda h: (h["status"] != "blocked", h["first_mm"], h["part"]))
    return {"scope": "static_cylinder", "length_mm": length, "diameter_mm": diameter,
            "radial_gap_mm": gap, "status": hits[0]["status"] if hits else "clear",
            "checked_parts": len(shapes), "hits": hits[:4], "more_hits": max(0, len(hits) - 4)}


def shared_space(link, joints, shapes, budget):
    """Try a common round blank between measured gear sections, with no assumed overhang.

    A shaft link asserts coupling, not that a separate uninterrupted shaft exists.
    Only offer occupancy evidence. A modeled shaft can itself occupy this space.
    """
    a, b = link["parts"]
    bores = link.get("section_bores", {})
    if (link["engagement"]["status"] != "separated" or a not in bores or b not in bores
            or max(bores[k]["offset_mm"] for k in (a, b)) > 1e-5):
        return
    # Spend only optional pairs, reserving space for continued-motion probes.
    if len(shapes) > min(12, budget["pairs"] - budget["turns"]["pairs"]):
        return
    diameter = min(bores[k]["diameter_mm"] for k in (a, b))
    start, end = joints[a].origin, joints[b].origin
    budget["pairs"] -= len(shapes)
    try:
        gauge = clearance(shapes, start, end, diameter)
    except Exception:  # noqa: BLE001 - optional B-rep inspection cannot certify a fit
        link["shaft_space"] = {"status": "inconclusive"}
        return
    link["shaft_space"] = {**gauge, "basis": "smaller_bore_between_sections"}
