"""Local cylindrical geometry in the assembled pose, independent of design intent."""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

from .bores import complete_faces, full_cylinders

# Optional evidence must not let a large assembly dominate a build or a review.
_MAX_FACES = 4096
_MAX_WALLS = 96
_MAX_ROWS = 12


@dataclass(frozen=True)
class Wall:
    axis: np.ndarray
    start: np.ndarray
    end: np.ndarray
    radius: float

    @classmethod
    def from_surface(cls, surface, cylinder):
        a, b = surface.FirstVParameter(), surface.LastVParameter()
        origin = np.array(cylinder.Location().Coord())
        axis = np.array(cylinder.Axis().Direction().Coord())
        return cls(axis, origin + a * axis, origin + b * axis, cylinder.Radius())


def walls(shape, inward):
    """Explicit joint checks always inspect the complete solid without sampling limits."""
    for surface, cylinder in full_cylinders(shape, inward=inward):
        yield Wall.from_surface(surface, cylinder)


def span(pin: Wall, bore: Wall):
    """Project a parallel pair onto the bore axis, including reversed parameterizations."""
    offsets = [p - bore.start for p in (pin.start, pin.end)]
    lo, hi = sorted(float(d @ bore.axis) for d in offsets)
    low = max(lo, 0.0)
    high = min(hi, math.dist(bore.start, bore.end))
    offset = max(float(np.linalg.norm(np.cross(d, bore.axis))) for d in offsets)
    centre = bore.start + (high + low) / 2 * bore.axis
    return high - low, offset, centre


def _pairs(outers, bores):
    for host, bore in bores:
        for name, outer in outers:
            if name == host or outer.radius > bore.radius + 1e-6:
                continue
            if np.linalg.norm(np.cross(outer.axis, bore.axis)) > 1e-9:
                continue
            overlap, offset, centre = span(outer, bore)
            gap = bore.radius - outer.radius - offset
            if overlap <= 1e-6 or gap < -1e-6:
                continue
            dims = (outer.radius, bore.radius, overlap, offset, *centre, *bore.axis)
            if not all(map(math.isfinite, dims)):
                continue
            # A bearing within a sleeve can yield more than one pair on a
            # common axis. These are surface spans, never claims of a joint.
            yield gap, {
                "parts": [name, host], "axis": bore.axis.tolist(), "center": centre.tolist(),
                "outer_mm": 2 * outer.radius, "bore_mm": 2 * bore.radius,
                "overlap_mm": overlap, "axis_offset_mm": offset,
            }


def cylindrical_interfaces(parts, summaries):
    """Measure parallel outer and inner walls without requiring a script declaration.

    A complete wall can come from a hollow part. A local difference in radii
    does not establish assembly access or exclude material between the walls.
    """
    if len(parts) < 2 or sum(s["faces"] for s in summaries) > _MAX_FACES:
        return []
    outers, bores = [], []
    try:
        for part, info in zip(parts, summaries, strict=True):
            if info["solids"] != 1 or not info["is_valid"] or not info["is_manifold"]:
                continue
            faces = part.shape.faces()
            for inward, target in ((False, outers), (True, bores)):
                for surface, cylinder in complete_faces(faces, inward=inward):
                    if len(outers) + len(bores) >= _MAX_WALLS:
                        return []
                    target.append((part.name, Wall.from_surface(surface, cylinder)))
        # Bring closer pairs first. Do not let repeated features hide other interfaces.
        rows = sorted(_pairs(outers, bores), key=lambda item: (item[0], -item[1]["overlap_mm"]))
    except Exception:  # noqa: BLE001 - optional OCCT inventory, never a verification verdict
        return []
    selected, extra = {}, []
    for _, row in rows:
        key = tuple(row["parts"])
        if key in selected:
            extra.append(row)
        else:
            selected[key] = row
    return [*selected.values(), *extra][:_MAX_ROWS]
