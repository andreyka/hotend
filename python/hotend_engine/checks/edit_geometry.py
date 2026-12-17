"""Optional B-rep witnesses for narrowly scoped edits to measured dimensions."""

from __future__ import annotations


def sloped_top(shape):
    """Recognize a straight slope between opposite ends of a rectangular base.

    Return only the geometry that must stay put when the high end moves. A
    bounding box alone cannot distinguish a slope from a ledge or a flat top.
    """
    from build123d import GeomType
    from OCP.TopAbs import TopAbs_FACE
    from OCP.TopExp import TopExp_Explorer

    # Stop early on complex parts instead of constructing every face wrapper.
    faces = TopExp_Explorer(shape.wrapped, TopAbs_FACE)
    count = 0
    while faces.More():
        count += 1
        if count > 6:
            return None
        faces.Next()
    if (count not in (5, 6) or len(shape.solids()) != 1 or not shape.is_valid
            or any(f.geom_type != GeomType.PLANE for f in shape.faces())
            or any(e.geom_type != GeomType.LINE for e in shape.edges())):
        return None

    # Work at the same precision as the stored geometry measurements.
    points = [tuple(round(c, 6) for c in vertex) for vertex in shape.vertices()]
    if len(points) != 2 * count - 4:
        return None
    xs, ys, zs = (sorted(set(values)) for values in zip(*points, strict=True))
    if len(xs) != 2 or len(ys) != 2 or len(zs) != count - 3:
        return None
    base, high = zs[0], zs[-1]
    low = zs[-2]  # A triangular prism tapers all the way to the base.
    corners = [(x, y) for x in xs for y in ys]
    bottom = {(x, y, base) for x, y in corners}
    for axis, ends in enumerate((xs, ys)):
        for side, end in zip(("min", "max"), ends, strict=True):
            top = {(x, y, high if (x, y)[axis] == end else low) for x, y in corners}
            if set(points) == bottom | top:
                return {"axis": "xy"[axis], "high": side, "base": base,
                        "x": xs, "y": ys, "low": low}
    return None
