"""Continuous tests for one linear move relative to another.

Use exact rationals for interval endpoints and volume comparisons, including
the sign at an irrational stationary point. Only the final collision pose is
rounded to a float for independent replay on the two original solids.
"""

from __future__ import annotations

import math
from fractions import Fraction
from functools import cache
from itertools import product

Bounds = tuple[tuple[Fraction, Fraction], ...]
Travel = tuple[Fraction, ...]


def _enclosure(shape) -> Bounds:
    """Outward bounds of the B-rep including shape tolerances, without mesh data."""
    from OCP.Bnd import Bnd_Box
    from OCP.BRepBndLib import BRepBndLib

    box = Bnd_Box()
    BRepBndLib.Add_s(shape.wrapped, box, False)
    if box.IsVoid() or box.IsOpen():
        raise ValueError("no finite swept bounds")
    return tuple((Fraction(math.nextafter(lo, -math.inf)),
                  Fraction(math.nextafter(hi, math.inf)))
                 for lo, hi in zip(box.CornerMin().Coord(), box.CornerMax().Coord(), strict=True))


def outside_assembly(move, shapes) -> bool:
    """A removed part must pass the rest and keep separating along the ray."""
    current = _enclosure(shapes[move.part])
    others = [_enclosure(s) for part, s in shapes.items() if part != move.part]
    for i, offset in enumerate(move.translate):
        lo, hi = current[i]
        if offset > 0 and all(lo + Fraction(offset) > b[i][1] for b in others):
            return True
        if offset < 0 and all(hi + Fraction(offset) < b[i][0] for b in others):
            return True
    return False


def _box(shape) -> Bounds | None:
    """Certify a rectangular solid. Never infer this from volume or bounds alone.

    Require the eight corners, twelve straight edges and six untrimmed
    rectangular plane patches in the world frame. Exact coordinate checks
    deliberately leave ambiguous or nearly aligned shapes to the sampler.
    """
    from build123d import GeomType
    from OCP.BRepAdaptor import BRepAdaptor_Curve, BRepAdaptor_Surface

    solid, = shape.solids()
    faces = solid.faces()
    if len(faces) != 6 or len(solid.shells()) != 1:
        return None
    if len(shape.faces()) != 6 or len(shape.edges()) != 12 or len(shape.vertices()) != 8:
        return None
    corners = {tuple(v) for v in solid.vertices()}
    axes = [sorted(set(axis)) for axis in zip(*corners, strict=True)]
    if (len(axes) != 3 or any(len(axis) != 2 for axis in axes)
            or corners != set(product(*axes))):
        return None

    edges = solid.edges()
    if len(edges) != 12:
        return None
    for edge in edges:
        if edge.geom_type != GeomType.LINE or len(edge.vertices()) != 2:
            return None
        p, q = (tuple(v) for v in edge.vertices())
        line = BRepAdaptor_Curve(edge.wrapped).Line()
        direction = line.Direction().Coord()
        origin = line.Location().Coord()
        # A line must lie on two distinct boundary planes of the box.
        fixed = [i for i in range(3) if p[i] == q[i] == origin[i] and direction[i] == 0]
        if len(fixed) != 2:
            return None

    sides = set()
    for face in faces:
        if (face.geom_type != GeomType.PLANE or len(face.wires()) != 1
                or len(face.edges()) != 4):
            return None
        plane = BRepAdaptor_Surface(face.wrapped).Plane()
        normal = plane.Axis().Direction().Coord()
        dimensions = [i for i in range(3) if normal[i] != 0]
        if len(dimensions) != 1:
            return None
        dim, = dimensions
        coord = plane.Location().Coord()[dim]
        wanted = {v for v in corners if v[dim] == coord}
        if len(wanted) != 4 or {tuple(v) for v in face.vertices()} != wanted:
            return None
        sides.add((dim, coord))
    expected = math.prod(hi - lo for lo, hi in axes)
    if len(sides) != 6 or not math.isclose(solid.volume, expected, rel_tol=1e-10):
        return None
    return tuple((Fraction(lo), Fraction(hi)) for lo, hi in axes)


def _apart(a: Bounds, b: Bounds, travel: Travel) -> bool:
    """Intersect times of possible overlap on the three axes, not spatial unions."""
    enter, leave = Fraction(0), Fraction(1)
    for (lo, hi), (other_lo, other_hi), distance in zip(a, b, travel, strict=True):
        if distance == 0:
            if hi <= other_lo or other_hi <= lo:
                return True
            continue
        t0, t1 = (other_lo - hi) / distance, (other_hi - lo) / distance
        enter = max(enter, min(t0, t1))
        leave = min(leave, max(t0, t1))
    return enter >= leave


def _interior_peak(left, right, limit: Fraction) -> Fraction | None:
    """Find a witness above limit strictly inside a single affine segment.

    The three overlap widths are nonnegative and linear in local time u.
    Their product is log-concave wherever positive. After testing the two
    endpoints, there can be at most one interior maximum to check.
    """
    if any(x == y == 0 for x, y in zip(left, right, strict=True)):
        return None
    x, y, z = left
    dx, dy, dz = (end - start for start, end in zip(left, right, strict=True))
    # Volume minus the tolerance = a*u^3 + b*u^2 + c*u + d.
    a = dx * dy * dz
    b = dx * dy * z + dx * y * dz + x * dy * dz
    c = dx * y * z + x * dy * z + x * y * dz
    d = x * y * z - limit
    if (all(left) and c <= 0) or (all(right) and 3 * a + 2 * b + c >= 0):
        return None
    if not a:
        if b >= 0:
            return None
        u = -c / (2 * b)
        return u if 0 < u < 1 and (b * u + c) * u + d > 0 else None

    # The maximum is at (-b - sqrt(q))/(3a). Substitution gives its
    # signed height times 27*a^2 as m + 2*q*sqrt(q). Compare exactly
    # before approximating the location, so tangency at the limit passes.
    q = b * b - 3 * a * c
    m = 2 * b**3 - 9 * a * b * c + 27 * a * a * d
    if q <= 0 or (m < 0 and m * m >= 4 * q**3):
        return None
    lo, hi = Fraction(0), Fraction(1)
    for _ in range(60):
        u = (lo + hi) / 2
        if (3 * a * u + 2 * b) * u + c > 0:
            lo = u
        else:
            hi = u
    return (lo + hi) / 2


def _witness(a: Bounds, b: Bounds, travel: Travel, limit: Fraction) -> Fraction | None:
    """The overlap changes form only as two opposing face coordinates meet."""
    cuts = {Fraction(0), Fraction(1)}
    for first, second, distance in zip(a, b, travel, strict=True):
        if distance:
            for x, y in product(first, second):
                t = (y - x) / distance
                if 0 < t < 1:
                    cuts.add(t)

    def widths(t):
        return tuple(max(Fraction(0), min(hi + t * distance, other_hi)
                         - max(lo + t * distance, other_lo))
                     for (lo, hi), (other_lo, other_hi), distance in zip(a, b, travel, strict=True))

    times = sorted(cuts)
    values = [widths(t) for t in times]
    # Prefer a substantial overlap for the kernel replay. A first crossing
    # barely above tolerance can be numerically harder to reproduce.
    best, witness = limit, None
    for t, value in zip(times, values, strict=True):
        volume = math.prod(value)
        if volume > best:
            best, witness = volume, t
    for i in range(len(times) - 1):
        u = _interior_peak(values[i], values[i + 1], best)
        if u is not None:
            t = times[i] + u * (times[i + 1] - times[i])
            # The exact maximum may exceed the limit even when the nearest
            # replay time yields a slightly smaller volume. Still replay it.
            volume = math.prod(widths(t))
            if witness is None or volume > best:
                best, witness = max(best, volume), t
    return witness


def coverage(path, shapes, pairs, tolerance: float):
    """Count pair proofs and select one potential hit for the worker to replay."""
    moves = {move.part: move for move in path.moves}
    rotating = {move.part for move in path.moves if move.rotate}

    @cache
    def bounds(name):
        return _enclosure(shapes[name])

    @cache
    def box(name):
        return _box(shapes[name])

    @cache
    def offset(name):
        return tuple(map(Fraction, moves[name].translate if name in moves else (0, 0, 0)))

    bounded = certified = 0
    hit = None
    for a, b in pairs:
        if a in rotating or b in rotating:
            continue
        relative = tuple(x - y for x, y in zip(offset(a), offset(b), strict=True))
        if _apart(bounds(a), bounds(b), relative):
            bounded += 1
        elif box(a) is not None and box(b) is not None:
            certified += 1
            t = _witness(box(a), box(b), relative, Fraction(tolerance))
            if t is not None and (hit is None or t < hit[0]):
                hit = t, a, b
    continuous = bounded + certified
    complete = continuous == len(pairs)
    return {
        "scope": "continuous_translation" if complete else "sampled_rigid_motion",
        "continuous": complete,
        "continuous_pairs": continuous,
        "sampled_only_pairs": len(pairs) - continuous,
        "bounds_pairs": bounded,
        "box_pairs": certified,
    }, hit
