"""Local diameter changes on a single, measured cylindrical span."""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any

from .bores import inward_cylinder

# The selector accepts the XYZ/diameter and direction precision of measure.
# Construct and remeasure the edit with native geometry, never rounded inputs.
_PICK_MM = 0.001
_PICK_SIN = 0.0001
_NATIVE = 1e-6


@dataclass(frozen=True)
class _Bore:
    center: Any
    axis: Any
    radius: float
    length: float
    # Areas of the two planar faces touching the rims, in axis order.
    ends: tuple[float, float]


def _vector(values, name):
    from build123d import Vector

    try:
        x, y, z = values
        if all(math.isfinite(v) and not isinstance(v, bool) for v in (x, y, z)):
            return Vector(x, y, z)
    except (TypeError, ValueError):
        pass
    raise ValueError(f"Bore {name} needs three finite XYZ values.")


def _locate(solid, center, axis, diameter, *, mm=_PICK_MM, angle=_PICK_SIN):
    from build123d import GeomType, Vector

    faces = solid.faces()
    matches = []
    other_spans = []
    for face in faces:
        pair = inward_cylinder(face)
        if pair is None:
            continue
        surface, cylinder = pair
        radius = cylinder.Radius()
        direction = Vector(cylinder.Axis().Direction().Coord())
        if abs(2 * radius - diameter) > mm or direction.cross(axis).length > angle:
            continue
        low, high = surface.FirstVParameter(), surface.LastVParameter()
        mid = Vector(cylinder.Location().Coord()) + direction * ((low + high) / 2)
        if (mid - center).length > mm:
            other_spans.append(mid)
            continue
        if direction.dot(axis) < 0:
            direction = -direction
        matches.append((face, mid, direction, radius, high - low))
    if not matches:
        raise ValueError("No matching bore. Check the current diameter, axis and wall midpoint "
                         "with measure kind holes. A span across a gap is not a single wall.")

    # STEP often stores the wall as two semicylinders. Require one common
    # span at native precision, with its full lateral area and both rims.
    _, mid, direction, radius, length = matches[0]
    if any((c - mid).length > _NATIVE or (v - direction).length > _NATIVE
           or abs(r - radius) > _NATIVE or abs(h - length) > _NATIVE
           for _, c, v, r, h in matches):
        raise ValueError("Ambiguous bore. Select one continuous wall on one solid.")
    # A measurement can span a wider cavity. A central face alone can
    # share that measurement's midpoint even when it is much shorter.
    if any((p - mid).cross(direction).length <= _PICK_MM for p in other_spans):
        raise ValueError("The same diameter occurs on separate coaxial walls. "
                         "Inspect a section and model the intended spans explicitly.")
    area = sum(f.area for f, *_ in matches)
    if not math.isclose(area, math.tau * radius * length, rel_tol=1e-8):
        raise ValueError("The bore wall is incomplete or intersects another feature.")

    rims = [set(), set()]
    for face, *_ in matches:
        for edge in face.edges():
            if edge.geom_type == GeomType.LINE:
                continue  # axial seam
            if edge.geom_type != GeomType.CIRCLE:
                raise ValueError("The bore needs two complete circular rims.")
            offset = (edge.arc_center - mid).dot(direction)
            if abs(abs(offset) - length / 2) > _NATIVE:
                raise ValueError("The bore has an interrupted wall.")
            rims[int(offset > 0)].add(edge)
    ends = []
    for rim in rims:
        if not math.isclose(sum(e.length for e in rim), math.tau * radius, rel_tol=1e-8):
            raise ValueError("The bore needs two complete circular rims.")
        neighbors = [f for f in faces if f.geom_type == GeomType.PLANE
                     and rim.issubset(f.edges())]
        if len(neighbors) != 1 or neighbors[0].normal_at().cross(direction).length > _NATIVE:
            raise ValueError("Resize needs flat lands. Model chamfers, threads or tapers separately.")
        ends.append(neighbors[0].area)
    return _Bore(mid, direction, radius, length, (ends[0], ends[1]))


def resize_bore(solid, *, center, axis, diameter, new_diameter):
    """Return a new solid. Keep the bore's location, axial span and both shoulders."""
    from build123d import Plane, Solid

    from .checks.intersect import boolean_solids

    center = _vector(center, "center")
    axis = _vector(axis, "axis")
    if not math.isfinite(axis.length) or axis.length < _NATIVE:
        raise ValueError("Bore axis must be nonzero.")
    if not all(isinstance(d, (int, float)) and not isinstance(d, bool)
               and math.isfinite(d) and d > _NATIVE for d in (diameter, new_diameter)):
        raise ValueError("Bore diameters must be finite positive numbers in mm.")
    if not isinstance(solid, Solid) or not solid.is_valid or solid.volume <= 0:
        raise ValueError("Select one valid Solid from the model with .solids() before resizing.")
    before = _locate(solid, center, axis.normalized(), diameter)
    radius = new_diameter / 2
    if abs(before.radius - radius) <= _NATIVE:
        raise ValueError("The measured bore already has this diameter. No resize was made.")

    start = before.center - before.axis * (before.length / 2)
    plane = Plane(start, z_dir=before.axis)
    old = Solid.make_cylinder(before.radius, before.length, plane)
    new = Solid.make_cylinder(radius, before.length, plane)
    # Limit the operation to the annulus. Even an internal boss or a coaxial
    # recess on the far side of a blind floor must never be drilled out.
    widening = radius > before.radius
    annulus = new.cut(old) if widening else old.cut(new)
    # A tiny enclosed cavity can be invisible to a relative volume test.
    # Require the entire ring to be stock (widening) or air (narrowing).
    if boolean_solids(annulus, solid, common=not widening):
        raise ValueError("The resize crosses a cavity, an edge or another feature.")
    modified = solid.cut(annulus) if widening else solid.fuse(annulus)
    bodies = modified.solids()
    if len(bodies) != 1 or not bodies[0].is_valid:
        raise ValueError("Resizing would break the solid. Check the surrounding material.")
    result = bodies[0]
    after = _locate(result, before.center, before.axis, new_diameter, mm=_NATIVE, angle=_NATIVE)
    change = math.pi * (radius**2 - before.radius**2)
    if (abs(before.length - after.length) > _NATIVE
            or not math.isclose(solid.volume - result.volume, change * before.length,
                                abs_tol=1e-5, rel_tol=1e-7)
            or not all(math.isclose(abs(a - b), abs(change), abs_tol=1e-6, rel_tol=1e-7)
                       for a, b in zip(before.ends, after.ends, strict=True))):
        raise ValueError("Resize would affect another feature. Check the bore depth, "
                         "nearby cavities and both shoulders.")
    return result
