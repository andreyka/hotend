"""Analytic bore surfaces shared by the design checks and STEP readback."""

from __future__ import annotations


def inward_cylinder(face):
    """Return the trimmed surface and cylinder for a concave cylindrical face.

    A curved wall alone is only a candidate. A slot end has the same surface.
    The caller must check how much of the bore remains and what blocks it.
    """
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.GeomAbs import GeomAbs_Cylinder
    from OCP.TopAbs import TopAbs_REVERSED

    surface = BRepAdaptor_Surface(face.wrapped)
    if surface.GetType() != GeomAbs_Cylinder:
        return None
    cylinder = surface.Cylinder()
    # The normal of a cylinder points away from its axis. A hole reverses it.
    # A left-handed axis system reverses it a second time.
    inward = face.wrapped.Orientation() == TopAbs_REVERSED
    if not cylinder.Position().Direct():
        inward = not inward
    return (surface, cylinder) if inward else None
