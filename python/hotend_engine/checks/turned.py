"""Read a plain journal, integral end stops or a blind seat in the assembled pose.

Use the entire B-rep, including the planes which close the cylindrical walls.
A diameter alone cannot establish stock shape, a stop or a pocket floor.
"""

from __future__ import annotations

import itertools
import math
from dataclasses import dataclass

from ..bores import complete_faces

_EPS = 1e-6  # mm, matching assembly coordinates across STEP seams


@dataclass(frozen=True)
class _Wall:
    center: tuple[float, float, float]
    r: float
    lo: float
    hi: float

    @property
    def volume(self):
        return math.pi * self.r ** 2 * (self.hi - self.lo)


@dataclass(frozen=True)
class _Profile:
    lo: float
    hi: float
    size: list[float]
    bore: _Wall | None
    outside: list[_Wall]


def _same(a, b):
    return abs(a - b) <= _EPS


def _aligned(u, v, axis):
    return all(_same(u[i], v[i]) for i in range(3) if i != axis)


def _walls(faces, axis, center, inward):
    for surface, cylinder in complete_faces(faces, inward=inward):
        direction = cylinder.Axis().Direction().Coord()
        origin = cylinder.Location().Coord()
        if (any(abs(x) > 1e-10 for i, x in enumerate(direction) if i != axis)
                or not _aligned(origin, center, axis)):
            continue
        ends = (origin[axis] + t * direction[axis]
                for t in (surface.FirstVParameter(), surface.LastVParameter()))
        lo, hi = sorted(ends)
        if hi - lo > _EPS and cylinder.Radius() > _EPS:
            yield _Wall(origin, cylinder.Radius(), lo, hi)


def _profile(shape, axis):
    from build123d import GeomType

    faces = shape.faces()
    if not 3 <= len(faces) <= 8 or len(shape.solids()) != 1 or not shape.is_valid:
        return None
    box = shape.bounding_box()
    lo, hi = tuple(box.min)[axis], tuple(box.max)[axis]
    size = list(box.size)
    center = tuple(box.center())
    if not all(math.isfinite(x) for x in [lo, hi, *center, *size]) or min(size) <= _EPS:
        return None
    outside = sorted(_walls(faces, axis, center, False), key=lambda w: w.lo)
    inside = list(_walls(faces, axis, center, True))
    planes = [f for f in faces if f.geom_type == GeomType.PLANE]
    if (len(inside) > 1 or len(outside) > (1 if inside else 3)
            or len(outside) + len(inside) + len(planes) != len(faces)):
        return None
    bore = inside[0] if inside else None
    if bore and not (_same(bore.lo, lo) or _same(bore.hi, hi)):
        return None  # sealed void
    blind = bore and not (_same(bore.lo, lo) and _same(bore.hi, hi))
    # The complete walls, closed by just their end caps and annular steps,
    # determine a unique solid. Reject split walls, keys, hidden voids and cuts.
    if outside:
        if not (_same(outside[0].lo, lo) and _same(outside[-1].hi, hi)):
            return None
        if any(not _same(a.hi, b.lo) for a, b in itertools.pairwise(outside)):
            return None
        if bore and bore.r >= outside[0].r - _EPS:
            return None
        axial = [lo, *(w.hi for w in outside)]
        volume = math.fsum(w.volume for w in outside)
    elif bore:
        if any(d / 2 <= bore.r + _EPS for i, d in enumerate(size) if i != axis):
            return None
        axial = [lo, hi]
        volume = math.prod(size)
    else:
        return None
    if blind:
        axial.append(bore.hi if _same(lo, bore.lo) else bore.lo)
    # A box must have one exterior plane at each transverse bound. In every
    # shape, each axial station must have exactly one capping plane.
    expected = [(axis, v) for v in axial]
    if not outside:
        expected += [(i, v) for bound in (box.min, box.max)
                     for i, v in enumerate(bound) if i != axis]
    if len(planes) != len(expected):
        return None
    for face in planes:
        normal, point = tuple(face.normal_at()), tuple(face.center())
        for j, (i, v) in enumerate(expected):
            if _same(v, point[i]) and all(abs(x) <= 1e-10 for k, x in enumerate(normal) if k != i):
                expected.pop(j)
                break
        else:
            return None
    volume -= bore.volume if bore else 0.0
    if not (0 < volume < math.inf
            and math.isclose(shape.volume, volume, rel_tol=1e-9, abs_tol=1e-9)):
        return None
    return _Profile(lo, hi, size, bore, outside)


def _measure(pin, socket, axis, pin_first):
    bore = socket.bore
    if not bore or pin.bore:
        return None
    sections = pin.outside
    shaft = min(sections, key=lambda w: w.r)
    if len(sections) == 3 and shaft is not sections[1]:
        return None
    if any(w.r <= shaft.r + _EPS for w in sections if w is not shaft):
        return None
    if not all(_aligned(w.center, bore.center, axis) for w in sections):
        return None
    engagement = min(shaft.hi, bore.hi) - max(shaft.lo, bore.lo)
    if engagement <= _EPS:
        return None
    center = list(bore.center)
    center[axis] = (bore.lo + bore.hi) / 2
    gap = bore.r - shaft.r
    projection = [bore.lo - shaft.lo, shaft.hi - bore.hi]
    heads = []
    for wall, extension in zip((sections[0], sections[-1]), projection, strict=True):
        if wall is shaft:
            heads.append(None)
            continue
        overlap = wall.r - bore.r
        heads.append({"diameter_mm": 2 * wall.r, "thickness_mm": wall.hi - wall.lo,
                      "shoulder_overlap_mm": overlap,
                      "play_mm": extension if overlap > _EPS else None})
    floor = depth = seat_gap = flush = sign = None
    if not (_same(bore.lo, socket.lo) and _same(bore.hi, socket.hi)):
        if len(sections) != 1:
            return None
        depth = bore.hi - bore.lo
        floor = socket.hi - socket.lo - depth
        if _same(bore.hi, socket.hi):
            sign, seat_gap, flush = 1, -projection[0], projection[1]
        else:
            sign, seat_gap, flush = -1, -projection[1], projection[0]
    return {
        "kind": "blind" if sign else "through", "axis": "xyz"[axis],
        "pin": "moving" if pin_first else "fixed", "socket": "fixed" if pin_first else "moving",
        "center": center, "shaft_diameter_mm": 2 * shaft.r, "bore_diameter_mm": 2 * bore.r,
        "shaft_span_mm": [shaft.lo, shaft.hi], "bore_span_mm": [bore.lo, bore.hi],
        "pin_span_mm": [pin.lo, pin.hi], "socket_span_mm": [socket.lo, socket.hi],
        "socket_stock": "cylinder" if socket.outside else "box", "socket_size_mm": socket.size,
        "pin_size_mm": pin.size,
        "socket_diameter_mm": 2 * socket.outside[0].r if socket.outside else None,
        "engagement_mm": engagement, "radial_gap_mm": gap, "min_radial_gap_mm": gap,
        "max_radial_gap_mm": gap, "projection_mm": projection, "heads": heads,
        "floor_mm": floor, "seat_depth_mm": depth, "seat_gap_mm": seat_gap,
        "flush_mm": flush, "opening_sign": sign,
    }


def inspect_turned(moving, fixed, axis: str) -> dict | None:
    """Measure concentric stock along a world axis, independent of part order.

    Intervals and pairs run from low to high coordinates. Negative clearance
    or stop travel denotes interference. Positive flush offset means proud.
    A missing play value means the end does not provide a radial stop.
    This does not establish load capacity or a feasible assembly sequence.
    """
    if axis not in ("x", "y", "z"):
        return None
    i = "xyz".index(axis)
    try:
        a, b = _profile(moving, i), _profile(fixed, i)
        if not a or not b:
            return None
        return _measure(b, a, i, False) if a.bore else _measure(a, b, i, True)
    except Exception:  # noqa: BLE001 - an OCCT inspection failure is inconclusive
        return None
