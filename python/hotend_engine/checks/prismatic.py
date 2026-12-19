"""Recover a rectangular guide or socket from assembled solids in world coordinates.

Exterior stock and a single straight opening are reconstructed and compared with
the entire B-rep. A wall at one station cannot certify an unobstructed channel.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

from ..bores import full_journals
from .intersect import boolean_solids

_EPS = 1e-6
_AXES = "xyz"


@dataclass(frozen=True)
class _Bounds:
    low: tuple
    high: tuple

    @property
    def center(self):
        return [(u + v) / 2 for u, v in zip(self.low, self.high, strict=True)]

    @property
    def size(self):
        return [v - u for u, v in zip(self.low, self.high, strict=True)]

    def box(self):
        from build123d import Plane, Solid

        return Solid.make_box(*self.size, Plane(origin=self.low))


def _bounds(shape):
    if (len(shape.solids()) != 1 or len(shape.faces()) > 32 or not shape.is_valid
            or not 0 < shape.volume < math.inf):
        raise ValueError("need one simple solid")
    bb = shape.bounding_box()
    extents = _Bounds(tuple(bb.min), tuple(bb.max))
    if not (all(math.isfinite(x) for x in (*extents.low, *extents.high, *extents.center))
            and all(_EPS < x < math.inf for x in extents.size)):
        raise ValueError("invalid bounds")
    return extents


def _matches(actual, reference):
    return (reference.is_valid and math.isclose(actual.volume, reference.volume, rel_tol=1e-9)
            and not boolean_solids(reference, actual, common=False)
            and not boolean_solids(actual, reference, common=False))


def _opening(fixed, bounds, along, include_blind):
    """An inner face normal points into the opening. A missing wall is an
    open side only if the entire residual solid matches the resulting channel.
    """
    from build123d import GeomType, Plane, Solid

    low, high = list(bounds.low), list(bounds.high)
    walls = set()
    curved = False
    opening_sign = None
    for face in fixed.faces():
        if face.geom_type == GeomType.CYLINDER:
            curved = True
            continue
        if face.geom_type != GeomType.PLANE:
            return None
        normal = tuple(face.normal_at())
        i = max(range(3), key=lambda j: abs(normal[j]))
        if any(abs(n) > 1e-10 for j, n in enumerate(normal) if i != j):
            return None
        pos = tuple(face.center())[i]
        if abs(pos - bounds.low[i]) <= _EPS or abs(pos - bounds.high[i]) <= _EPS:
            continue
        side = ("-" if normal[i] > 0 else "+") + _AXES[i]
        if side in walls or not bounds.low[i] < pos < bounds.high[i]:
            return None
        if i == along:
            # A blind pocket has one interior end plane facing the mouth.
            # Reject enclosed voids and slots with more than one end stop.
            if not include_blind or opening_sign is not None:
                return None
            opening_sign = 1 if normal[i] > 0 else -1
        walls.add(side)
        (low if normal[i] > 0 else high)[i] = pos

    across = [i for i in range(3) if i != along]
    missing = {sign + _AXES[i] for i in across for sign in "-+"} - walls
    aperture = _Bounds(tuple(low), tuple(high))
    if len(missing) > 1 or (opening_sign and missing) or min(aperture.size) <= _EPS:
        return None
    if curved:
        journals = list(full_journals(fixed))
        if missing or len(journals) != 1 or journals[0][0] != along:
            return None
        _, origin, diameter, start, end = journals[0]
        # Reject slots that break out of the barrel, even near a corner.
        corner = math.hypot(*(max(abs(low[i] - origin[i]), abs(high[i] - origin[i]))
                              for i in across))
        if corner >= diameter / 2 - _EPS:
            return None
        base = tuple(start if i == along else origin[i] for i in range(3))
        direction = tuple(int(i == along) for i in range(3))
        stock = Solid.make_cylinder(diameter / 2, end - start, Plane(origin=base, z_dir=direction))
    else:
        stock = bounds.box()
    residual = boolean_solids(stock, aperture.box(), common=False)
    if len(residual) != 1 or not _matches(fixed, residual[0]):
        return None
    return aperture, next(iter(missing), None), "cylinder" if curved else "box", opening_sign


def _contact(bar, opening, across, overlap):
    """A centered square of side a sweeps a span a(cos t + sin t).
    The first face hit in either direction is at the smaller aperture span.
    A tangency at 45 degrees does not stop the shaft.
    """
    u, v = across
    if (overlap <= _EPS or abs(bar.size[u] - bar.size[v]) > _EPS
            or any(abs(bar.center[i] - opening.center[i]) > _EPS for i in across)):
        return None
    a = bar.size[u]
    span = min(opening.size[u], opening.size[v])
    if span < a - _EPS or span >= math.sqrt(2) * a - _EPS:
        return None
    # An exact line-to-line fit can round to a tiny negative angle.
    radians = math.pi / 4 - math.acos(max(a, span) / (math.sqrt(2) * a))
    return max(0., math.degrees(radians))


def inspect_prismatic(moving, fixed, axis: str, *, include_blind=False) -> dict | None:
    """World-axis slide or square drive evidence in mm and degrees.

    Each signed axial margin measures remaining travel before an end overhangs.
    Engagement is axial overlap. A negative side gap indicates interference.
    Missing walls have no gap. play_deg is symmetric about the bar centerline
    and omitted as evidence when a square drive cannot be confirmed.
    With include_blind, also measure a closed rectangular pocket, its solid
    floor, signed seating gap and insert flush offset (positive if proud).
    """
    if axis not in ("x", "y", "z"):
        return None
    along = _AXES.index(axis)
    across = [i for i in range(3) if i != along]
    try:
        bar = _bounds(moving)
        if not _matches(moving, bar.box()):
            return None
        stock = _bounds(fixed)
        section = _opening(fixed, stock, along, include_blind)
        if not section:
            return None
        aperture, open_side, kind, sign = section
        if any(min(bar.high[i], aperture.high[i]) - max(bar.low[i], aperture.low[i]) <= _EPS
               for i in across):
            return None
        gaps = {}
        for i in across:
            gaps["-" + _AXES[i]] = bar.low[i] - aperture.low[i]
            gaps["+" + _AXES[i]] = aperture.high[i] - bar.high[i]
        if open_side:
            gaps[open_side] = None
        axial = min(aperture.high[along], bar.high[along]) - max(aperture.low[along], bar.low[along])
        margins = {"-" + axis: bar.low[along] - aperture.low[along],
                   "+" + axis: aperture.high[along] - bar.high[along]}
        pocket = {}
        if sign is not None:
            bottom, mouth = ("-", "+") if sign == 1 else ("+", "-")
            depth = aperture.size[along]
            pocket = {"kind": "blind", "opening_sign": sign,
                      "seat_depth_mm": depth, "floor_mm": stock.size[along] - depth,
                      "seat_gap_mm": margins[bottom + axis], "flush_mm": -margins[mouth + axis]}
        return {
            "axis": axis, "closed": open_side is None, "open_side": open_side, "stock": kind,
            "moving_center": bar.center, "moving_size": bar.size,
            "fixed_center": stock.center, "fixed_size": stock.size,
            "opening_center": aperture.center, "opening_size": aperture.size,
            "gaps_mm": gaps, "engagement_mm": max(0., axial),
            "margins_mm": margins, **pocket,
            "play_deg": None if open_side else _contact(bar, aperture, across, axial),
        }
    except Exception:  # noqa: BLE001 - an unsuccessful kernel comparison cannot verify a profile
        return None
