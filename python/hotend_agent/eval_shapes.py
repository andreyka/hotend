"""Shapes the benchmark reads from a version's exact geometry (`versions/<n>/model.step`),
for briefs whose own checks need more than the engine's check rows: today the countersunk
screw holes of a part screwed to something. Read only; nothing here judges a design.

A countersunk hole is a cylinder and a cone on the same axis: the cylinder's diameter is
the screw's (up to `HOLE_SLACK_MM` over it, a clearance hole), the cone opens at 35 to 50
degrees a side (the usual 90 degree countersink is 45) to at least `HEAD_FACTOR` times the
screw's diameter. Holes on one mounting face open the same way and their wide ends lie in
one plane (within `PLANE_MM`).
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

HOLE_SLACK_MM = 1.2
HEAD_FACTOR = 1.5
HALF_ANGLE_DEG = (35.0, 50.0)
AXIS_MM = 0.05
PLANE_MM = 0.5


def _axis(ax: Any) -> tuple[tuple[float, float, float], tuple[float, float, float]]:
    p, d = ax.Location(), ax.Direction()
    return (p.X(), p.Y(), p.Z()), (d.X(), d.Y(), d.Z())


def _sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _dot(a, b) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def _off_axis(point, origin, direction) -> float:
    v = _sub(point, origin)
    along = _dot(v, direction)
    return math.sqrt(max(_dot(v, v) - along * along, 0.0))


def _inward(face, origin, direction) -> bool:
    offset = _sub(tuple(face.position_at(0.5, 0.5)), origin)
    normal = tuple(face.normal_at(0.5, 0.5))
    return _dot(offset, normal) - _dot(offset, direction) * _dot(normal, direction) < 0


def holes_in(path: Path) -> list[dict[str, Any]]:
    """Every cylinder-and-cone pair on one axis in the STEP file: `{d_mm, head_mm,
    half_angle_deg, axis (toward the wide end), at (a point of the wide end)}`."""
    from build123d import Axis, import_step
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.GeomAbs import GeomAbs_Cone, GeomAbs_Cylinder

    solids = import_step(str(path)).solids()
    # This brief specifies one printed part. A separate plate cannot supply
    # the mounting holes of an otherwise unrelated hook.
    if len(solids) != 1:
        return []
    body = solids[0]
    cylinders, cones = [], []
    for face in body.faces():
        surface = BRepAdaptor_Surface(face.wrapped)
        kind = surface.GetType()
        if kind == GeomAbs_Cylinder:
            origin, direction = _axis(surface.Cylinder().Axis())
            # Exterior bosses have the opposite normal to a bore.
            if _inward(face, origin, direction):
                cylinders.append((surface.Cylinder().Radius(), origin, direction,
                                  [tuple(v) for v in face.vertices()]))
        elif kind == GeomAbs_Cone:
            cone = surface.Cone()
            origin, direction = _axis(cone.Axis())
            apex = cone.Apex()
            points = [(v.X, v.Y, v.Z) for v in face.vertices()]
            if not points or not _inward(face, origin, direction):
                continue
            radii = [_off_axis(point, origin, direction) for point in points]
            wide = points[radii.index(max(radii))]
            # The axis pointed from the apex to the wide end.
            toward = _sub(wide, (apex.X(), apex.Y(), apex.Z()))
            if _dot(toward, direction) < 0:
                direction = (-direction[0], -direction[1], -direction[2])
            # Store the centre of each end, so split faces cannot count twice.
            narrow = points[radii.index(min(radii))]
            along = _dot(_sub(wide, origin), direction)
            center = tuple(a + along * b for a, b in zip(origin, direction, strict=True))
            cones.append((max(radii), math.degrees(cone.SemiAngle()), origin,
                          direction, center, narrow, min(radii)))
    found = []
    for head, half, origin, direction, wide, narrow, throat in cones:
        for radius, c_origin, c_direction, ends in cylinders:
            if abs(abs(_dot(direction, c_direction)) - 1.0) > 1e-6:
                continue
            if _off_axis(c_origin, origin, direction) > AXIS_MM:
                continue
            if abs(radius - throat) > AXIS_MM or not any(
                    abs(_dot(_sub(point, narrow), direction)) <= AXIS_MM for point in ends):
                continue
            # A blind recess cannot take a mounting screw through the part.
            # Check the centreline through the entire solid, even behind the bore.
            axis = Axis(wide, direction)
            if body.find_intersection_points(axis):
                continue
            found.append({"d_mm": 2 * radius, "head_mm": 2 * head,
                          "half_angle_deg": abs(half), "axis": list(direction),
                          "at": list(wide)})
            break
    return found


def countersunk(holes: list[dict[str, Any]], screw_mm: float) -> list[dict[str, Any]]:
    """The holes that take a countersunk screw of this diameter."""
    low, high = HALF_ANGLE_DEG
    return [hole for hole in holes
            if screw_mm <= hole["d_mm"] + 0.01 <= screw_mm + HOLE_SLACK_MM + 0.01
            and low <= hole["half_angle_deg"] <= high
            and hole["head_mm"] >= HEAD_FACTOR * screw_mm]


def on_one_face(holes: list[dict[str, Any]]) -> int:
    """The most holes that open the same way with their wide ends in one plane."""
    best = 0
    for first in holes:
        axis = first["axis"]
        same = []
        for hole in holes:
            if (_dot(hole["axis"], axis) > 1 - 1e-6
                    and abs(_dot(_sub(hole["at"], first["at"]), axis)) <= PLANE_MM
                    and all(_off_axis(hole["at"], seen, axis) > AXIS_MM for seen in same)):
                same.append(hole["at"])
        best = max(best, len(same))
    return best
