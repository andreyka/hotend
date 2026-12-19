"""Bound a signed linear stroke. A collision always needs an actual posed witness."""

from __future__ import annotations

import math

from .engagement import overlap_volume
from .guide import _sweep_box
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids


def _prism(moving, axis, travel):
    """Extrude a cap through the stroke only after proving the original is prismatic."""
    from build123d import GeomType, Solid

    faces = moving.faces()
    if len(faces) > 128:
        return None
    caps = [face for face in faces if face.geom_type == GeomType.PLANE
            and abs(tuple(face.normal_at())[axis]) > 1 - 1e-12]
    if len(caps) != 2:
        return None
    first, last = sorted(caps, key=lambda face: tuple(face.center())[axis], reverse=travel < 0)
    span = tuple(last.center())[axis] - tuple(first.center())[axis]
    if abs(span) < 1e-5 or len(first.edges()) > 128:
        return None

    def extrusion(length):
        return Solid.extrude(first, tuple(length if i == axis else 0 for i in range(3)))

    # A matched volume cannot rule out an interior slot or a sloping side.
    # Confirm the whole stock against the actual solid in both directions.
    base = extrusion(span)
    if not (base.is_valid and math.isclose(base.volume, moving.volume, rel_tol=1e-9)):
        return None
    if (boolean_solids(moving, base, common=False)
            or boolean_solids(base, moving, common=False)):
        return None
    swept = extrusion(span + travel)
    if swept.is_valid and math.isclose(swept.volume, first.area * abs(span + travel),
                                       rel_tol=1e-9):
        return swept
    return None


def stroke(moving, fixed, direction, req, data):
    """Check the space between samples. Return True, False or None for a clear path."""
    travel = req.travel_mm
    axis = "xyz".index(req.axis)
    delta = tuple(travel * n for n in direction)
    data["sweep"] = "unresolved"
    try:
        swept = _prism(moving, axis, travel)
        exact = swept is not None
        if not exact:
            swept = _sweep_box(moving, delta)
        data["sweep_method"] = "verified_prism" if exact else "bounding_box"
        hits = boolean_solids(swept, fixed, common=True)
        if overlap_volume(hits) > OVERLAP_TOLERANCE_MM3:
            # A swept-volume intersection is an upper bound, not the
            # simultaneous interference at any one pose. Replay a few
            # likely poses on the original shapes, including thin stops
            # that lie entirely between the regular 16 intervals.
            at = tuple(moving.bounding_box().center())[axis]
            for hit in sorted(hits, key=lambda h: h.volume, reverse=True)[:4]:
                offset = tuple(hit.bounding_box().center())[axis] - at
                t = min(1., max(0., offset / travel))
                if not 0 < t < 1:
                    continue
                placed = moving.translate(tuple(t * v for v in delta))
                data["samples"] += 1
                overlap = overlap_volume(boolean_solids(placed, fixed, common=True))
                if overlap > OVERLAP_TOLERANCE_MM3:
                    data.update(first_obstruction=t * travel, overlap_mm3=overlap, sweep="blocked")
                    return False, f"interference at {t * travel:.4g} mm ({overlap:.5g} mm³)"
            return None, "possible interference between sampled positions"

        data["sweep"] = "clear"
        if req.min_gap_mm:
            gap = float(swept.distance_to(fixed))
            if not math.isfinite(gap) or gap < 0:
                return None, "no reliable swept clearance"
            if exact:
                data["swept_min_gap_mm"] = gap
            if gap < req.min_gap_mm - 1e-6:
                if not exact:
                    return None, "swept bounding box cannot establish minimum clearance"
                return False, f"swept gap {gap:.4g} mm below {req.min_gap_mm:g} mm minimum"
        data["sampled_only"] = req.max_gap_mm is not None or req.side_axis is not None
        return True, f"swept stroke clear through {travel:g} mm"
    except Exception:  # noqa: BLE001 - kernel uncertainty cannot establish a stop or a clear path
        data["sweep"] = "unresolved"
        return None, "continuous stroke could not be measured"
