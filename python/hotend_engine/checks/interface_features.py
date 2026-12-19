"""Recognize a coaxial working span on two solids without depending on face IDs."""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

from ..bores import inward_cylinder, outer_cylinder
from ..interfaces import Wall, span

_EPS = 1e-5


@dataclass(frozen=True)
class RotationAxis:
    pin: str
    socket: str
    center: tuple[float, float, float]
    axis: str


@dataclass(frozen=True)
class Journal(RotationAxis):
    length: float
    radius: float
    gap: float
    continuous_walls: bool


def _surfaces(shape, inward):
    extract = inward_cylinder if inward else outer_cylinder
    faces = shape.faces()
    if len(faces) > 512:
        raise ValueError("too many faces for automatic axis recognition")
    for face in faces:
        pair = extract(face)
        # A D bore is not a complete cylindrical face. Ignore small corner fillets.
        if pair and pair[0].LastUParameter() - pair[0].FirstUParameter() >= math.pi - 1e-7:
            # Extrema alone can overstate bearing length at a cross hole,
            # a notch or a tapered cut. Require a full rectangular patch in
            # cylindrical coordinates over more than half a turn.
            wall = Wall.from_surface(*pair)
            arc = pair[0].LastUParameter() - pair[0].FirstUParameter()
            area = arc * wall.radius * math.dist(wall.start, wall.end)
            full = arc > math.pi + 1e-7 and math.isclose(face.area, area, rel_tol=1e-9)
            yield wall, full


def _axis_conflict(pin, host, outer, bore, center, axis, origin):
    """Compare lines at the middle of the overlap, ignoring axial shifts of origin."""
    i = "xyz".index(axis)
    pin_center = outer.start + ((center - outer.start) @ outer.axis) * outer.axis

    def offset(point):
        return math.hypot(*(point[j] - origin[j] for j in range(3) if j != i))

    pin_miss, bore_miss = offset(pin_center), offset(center)
    sine = math.hypot(*(bore.axis[j] for j in range(3) if j != i))
    # An eccentric pin can still turn on its own axis or around the bore axis.
    if sine <= 1e-7 and min(pin_miss, bore_miss) <= _EPS:
        return None
    return {"pin": pin, "socket": host, "pin_center": pin_center.tolist(),
            "bore_center": center.tolist(), "pin_offset_mm": pin_miss,
            "bore_offset_mm": bore_miss, "angle_deg": math.degrees(math.asin(min(1.0, sine)))}


def rotation_features(shapes, names, *, axis, origin):
    """Find coaxial journals and, for an explicit pivot, conflicting wall geometry.

    A small eccentricity or an oblique assembly can hide a pin inside its bore
    from world-axis journal recognition. Tipping that pin or orbiting it into
    the wall can look like a drive. Keep this evidence separate from journals
    so it never selects an automatic pivot or certifies engagement.
    """
    matches, other = [], []
    for pin, host in (names, names[::-1]):
        outer = list(_surfaces(shapes[pin], False))
        inner = list(_surfaces(shapes[host], True))
        if len(outer) * len(inner) > 256:
            raise ValueError("too many potential journals")
        for a, full_pin in outer:
            i = int(np.argmax(np.abs(a.axis)))
            label = "xyz"[i]
            direction = np.eye(3)[i]
            world = math.dist(abs(a.axis), direction) <= 1e-7
            for b, full_socket in inner:
                cardinal = world and math.dist(abs(b.axis), direction) <= 1e-7
                if not cardinal and (
                        origin is None or np.linalg.norm(np.cross(a.axis, b.axis)) > 1e-7):
                    continue
                length, error, center = span(a, b)
                if length < 0.01 or b.radius < a.radius - _EPS:
                    continue
                if not all(math.isfinite(v) for v in (*center, length, error, a.radius, b.radius)):
                    raise ValueError("non-finite cylindrical wall")
                if cardinal and error <= _EPS:
                    matches.append(Journal(pin, host, tuple(float(v) for v in center), label,
                                           length, a.radius, b.radius - a.radius,
                                           full_pin and full_socket))
                elif (origin is not None and full_pin and full_socket
                      and error <= b.radius - a.radius + _EPS):
                    other.append((pin, host, a, b, center))
    if not matches and len(other) == 1:
        return matches, _axis_conflict(*other[0], axis, origin)
    return matches, None


def journals(shapes, names, *, axis=None):
    """Report all opposed spans. Multiple spans are evidence of ambiguity."""
    matches, _ = rotation_features(shapes, names, axis=axis, origin=None)
    return [j for j in matches if axis is None or j.axis == axis]


def aligned(journal, origin):
    direction = "xyz".index(journal.axis)
    return math.hypot(*(p - q for i, (p, q) in enumerate(zip(journal.center, origin, strict=True))
                        if i != direction)) <= _EPS


def _profile(shape, j):
    """Recognize a round or single-flat shaft over the engaged length only.

    Confirm the candidate cross-section with two material differences. An
    unrelated flat elsewhere on the shaft must not become a keyed joint.
    """
    from build123d import Box, Cylinder, GeomType, Plane, Pos

    from .engagement import overlap_volume
    from .intersect import boolean_solids
    from .mechanical_fit import _frame

    u, v, w = _frame(j.axis, 0)
    r = j.radius
    length = j.length - 0.002
    candidates = []
    for face in shape.faces():
        if face.geom_type != GeomType.PLANE:
            continue
        normal = np.array(tuple(face.normal_at()))
        if abs(normal @ w) > 1e-7:
            continue
        delta = np.array(tuple(face.center())) - j.center
        d = float(normal @ delta)
        if 0 < d < r and abs(delta @ w) <= length / 2 + face.bounding_box().diagonal:
            candidates.append((d, math.atan2(normal @ v, normal @ u)))
    if len(candidates) > 1:
        return None
    flat, angle = candidates[0] if candidates else (None, 0.0)
    frame = Plane(origin=j.center, x_dir=_frame(j.axis, angle)[0], z_dir=w).location
    # The slab includes any protrusions, including a key or a tab.
    size = 2 * (shape.bounding_box().diagonal + r + 1)
    clipped = list(boolean_solids(shape, frame * Box(size, size, length), common=True))
    if len(clipped) != 1:
        return None
    expected = Cylinder(r, length)
    if flat is not None:
        expected = expected.cut(Pos(flat + r, 0, 0) * Box(2 * r, 3 * r, length + 1))
    expected = frame * expected
    for a, b in ((expected, clipped[0]), (clipped[0], expected)):
        if overlap_volume(boolean_solids(a, b, common=False)) > 1e-6:
            return None
    return flat, angle, length


def profile_play(env, journal, limit):
    """Run the existing D-drive gauge with *measured* pin dimensions."""
    from hotend_fit.contract import DShaft

    from .mechanical_fit import d_shaft

    j = journal
    shape = next(p.shape for p in env.parts if p.name == j.pin)
    profile = _profile(shape, j)
    if not profile:
        return None
    flat, angle, length = profile
    if flat is None:
        return False, "round pin over the working span, no positive drive there", {
            "profile": "round"}
    req = DShaft(id="profile", kind="d_shaft", provenance="guessed", part=j.socket,
                 center=j.center, axis=j.axis, diameter=2 * j.radius, flat=flat,
                 flat_angle_deg=math.degrees(angle), length=length, min_gap=0,
                 max_gap=100_000, max_play_deg=limit)
    ok, text, measured = d_shaft(env, req)
    # These were permissive gauge limits, not the maker's clearance targets.
    measured.pop("min_gap", None)
    measured.pop("max_gap", None)
    if "play_positive_deg" in measured:
        play = max(measured["play_positive_deg"], measured["play_negative_deg"])
        text = f"measured D profile, centered play up to {play:.4g}° per side (limit {limit:g}°)"
    return ok, text, {**measured, "profile": "D"}
