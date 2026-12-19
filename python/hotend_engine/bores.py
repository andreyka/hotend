"""Analytic bore surfaces shared by the design checks and STEP readback."""

from __future__ import annotations


def inward_cylinder(face):
    """Return the trimmed surface and cylinder for a concave cylindrical face.

    A curved wall alone is only a candidate. A slot end has the same surface.
    The caller must check how much of the bore remains and what blocks it.
    """
    return _cylindrical_face(face, inward=True)


def outer_cylinder(face):
    """A convex cylindrical surface, possibly trimmed by a flat or keyway."""
    return _cylindrical_face(face, inward=False)


def _cylindrical_face(face, *, inward):
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.GeomAbs import GeomAbs_Cylinder
    from OCP.TopAbs import TopAbs_REVERSED

    surface = BRepAdaptor_Surface(face.wrapped)
    if surface.GetType() != GeomAbs_Cylinder:
        return None
    cylinder = surface.Cylinder()
    # The normal of a cylinder points away from its axis. A hole reverses it.
    # A left-handed axis system reverses it a second time.
    concave = face.wrapped.Orientation() == TopAbs_REVERSED
    if not cylinder.Position().Direct():
        concave = not concave
    return (surface, cylinder) if concave == inward else None


def full_cylinders(shape, *, inward):
    """Complete cylindrical walls, in assembly coordinates.

    The extrema of the parameter range alone cannot rule out a flat,
    keyway or cross-hole. Require the entire lateral surface area as well.
    A split face is inconclusive, which is safe for optional edit evidence.
    """
    if len(shape.solids()) != 1 or not shape.is_valid:
        return
    yield from complete_faces(shape.faces(), inward=inward)


def complete_faces(faces, *, inward):
    """Extract complete cylinders from the faces of an already validated solid."""
    import math

    for face in faces:
        pair = _cylindrical_face(face, inward=inward)
        if pair is None:
            continue
        surface, cylinder = pair
        if not math.isclose(surface.LastUParameter() - surface.FirstUParameter(), math.tau):
            continue
        height = surface.LastVParameter() - surface.FirstVParameter()
        if not math.isclose(face.area, math.tau * cylinder.Radius() * height):
            continue
        yield surface, cylinder


def full_journals(shape):
    """Complete exterior cylinders parallel to a world axis."""
    for surface, cylinder in full_cylinders(shape, inward=False):
        direction = cylinder.Axis().Direction().Coord()
        axis = max(range(3), key=lambda i: abs(direction[i]))
        if any(abs(v) > 1e-10 for i, v in enumerate(direction) if i != axis):
            continue
        origin = cylinder.Location().Coord()
        a, b = (origin[axis] + v * direction[axis] for v in
                (surface.FirstVParameter(), surface.LastVParameter()))
        yield axis, origin, 2 * cylinder.Radius(), min(a, b), max(a, b)
