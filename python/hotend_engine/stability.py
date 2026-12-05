"""Whether a stand stays up with the thing on it (the contract requirement `stability`,
docs/PROTOCOL.md section 4.6): plain statics on the built parts and the placed thing.

- The stand stands on its lowest level; it touches the table where its mesh comes within
  FOOT_MM of that level, and the convex hull of those points is the footprint.
- Its weight is its volume at a share of solid; the print's fill is not known when the
  model is built, so the check works it out at a sparse and a solid print.
- The thing's weight is a stated number with its provenance, never guessed; its centre is
  the centre of its volume where the reference fit placed it.
- Tip: the combined centre must lie so far inside every edge of the footprint that the stand
  leans at least the minimum angle before it tips.
- Tap: a tap on a screen pushes into the thing's face. A thing has a face when it is flat:
  its smallest extent at most a share of the middle one; the face normal is that thinnest
  axis, taken pointing upward as placed. The tap is a horizontal force at the height of the
  thing's centre, against the horizontal part of that normal (backwards, on a steep stand
  and on a low one alike), against the footprint edge on that side, measured from the
  combined centre along that direction; the weight's moment must outweigh the tap's by a
  factor. The downward part of a real tap is left out, which errs on the safe side. Not
  tapped, and only the tip counts: a thing with no flat face, and a face within a few
  degrees of upright (which way is in is not known) or of flat (nothing to push sideways).

Hotend does not compute friction, a soft material bending or a cable pulling. Every
threshold is a guess with its reason (`hotend_fit.materials`).
"""

from __future__ import annotations

import math

import numpy as np

# The stand touches the table where it comes within this of its lowest level (mm).
FOOT_MM = 0.2
G = 9.81


def footprint(points: np.ndarray, floor: float) -> np.ndarray:
    """The convex hull, counter-clockwise, of the points (x, y, z) within FOOT_MM of
    `floor`, as (x, y) corners; fewer than 3 corners when the stand stands on a line or a
    point."""
    low = points[points[:, 2] <= floor + FOOT_MM][:, :2]
    unique = sorted({(round(float(x), 6), round(float(y), 6)) for x, y in low})
    if len(unique) < 3:
        return np.array(unique, dtype=np.float64).reshape(-1, 2)

    def cross(o, a, b):
        return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])

    lower: list = []
    for p in unique:
        while len(lower) >= 2 and cross(lower[-2], lower[-1], p) <= 0:
            lower.pop()
        lower.append(p)
    upper: list = []
    for p in reversed(unique):
        while len(upper) >= 2 and cross(upper[-2], upper[-1], p) <= 0:
            upper.pop()
        upper.append(p)
    return np.array(lower[:-1] + upper[:-1], dtype=np.float64)


def inside_by(point: np.ndarray, hull: np.ndarray) -> float:
    """How far `point` (x, y) lies inside the counter-clockwise `hull`: the distance to its
    nearest edge, negative outside; minus infinity for a hull with no area."""
    if len(hull) < 3:
        return -math.inf
    nearest = math.inf
    for a, b in zip(hull, np.roll(hull, -1, axis=0), strict=True):
        edge = b - a
        length = float(np.linalg.norm(edge))
        if length > 1e-12:
            nearest = min(nearest, float(edge[0] * (point[1] - a[1])
                                         - edge[1] * (point[0] - a[0])) / length)
    return nearest


def to_edge(point: np.ndarray, direction: np.ndarray, hull: np.ndarray) -> float | None:
    """How far from `point`, inside the hull, along the unit `direction` (x, y) the hull's
    edge is; None when the point is not inside."""
    if inside_by(point, hull) <= 0:
        return None
    best = None
    for a, b in zip(hull, np.roll(hull, -1, axis=0), strict=True):
        edge = b - a
        denominator = direction[0] * edge[1] - direction[1] * edge[0]
        if abs(denominator) < 1e-12:
            continue
        offset = a - point
        t = (offset[0] * edge[1] - offset[1] * edge[0]) / denominator
        s = (offset[0] * direction[1] - offset[1] * direction[0]) / denominator
        if t > 0 and -1e-9 <= s <= 1 + 1e-9 and (best is None or t < best):
            best = float(t)
    return best


def face(rotation: np.ndarray, extents: np.ndarray, *, flat_share: float,
         near_deg: float) -> tuple[float | None, np.ndarray | None, str | None]:
    """The face a tap presses on, from the rotation of the thing's placement (its axes as
    columns) and its own extents along those axes: (the face's angle from upright in
    degrees, the horizontal direction (x, y) a tap pushes the thing, why it is not tapped).
    The thing is flat when its smallest extent is at most `flat_share` of the middle one;
    its face normal is the thinnest axis, taken pointing upward, and a tap pushes against
    the normal's horizontal part. Not tapped: `no_face` (not flat; no angle), `upright` (the
    face within `near_deg` of vertical) or `flat` (within `near_deg` of horizontal)."""
    order = np.argsort(np.asarray(extents, dtype=np.float64), kind="stable")
    if extents[order[0]] > flat_share * extents[order[1]]:
        return None, None, "no_face"
    normal = np.asarray(rotation, dtype=np.float64)[:, order[0]]
    normal = normal / float(np.linalg.norm(normal))
    normal = normal if normal[2] >= 0 else -normal
    tilt = math.degrees(math.asin(min(1.0, float(normal[2]))))
    if tilt < near_deg:
        return tilt, None, "upright"
    if tilt > 90.0 - near_deg:
        return tilt, None, "flat"
    across = -normal[:2]
    return tilt, across / float(np.linalg.norm(across)), None


def mesh_centre(vertices: np.ndarray, triangles: np.ndarray) -> np.ndarray:
    """The centre of the volume a closed triangle mesh encloses."""
    tri = vertices[triangles]
    signed = np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2])) / 6.0
    total = float(signed.sum())
    if abs(total) < 1e-12:
        return vertices.mean(axis=0)
    return (signed[:, None] * tri.sum(axis=1) / 4.0).sum(axis=0) / total


def stands(stand_g: float, stand_centre: np.ndarray, thing_g: float, thing_centre: np.ndarray,
           floor: float, hull: np.ndarray, leaning: np.ndarray | None, *, tip_min_deg: float,
           tap_n: float, tap_factor: float) -> dict:
    """Whether the stand of `stand_g` grams stays up with the thing on it: the combined
    centre, how far inside the footprint it lies, the angle the stand leans before it tips,
    and (when the thing has a face to tap, `leaning` the way a tap pushes it) the moments of
    its weight and of the tap about the edge on that side."""
    total = stand_g + thing_g
    centre = (stand_g * stand_centre + thing_g * thing_centre) / total
    inside = inside_by(centre[:2], hull)
    height = max(float(centre[2]) - floor, 1e-9)
    tip = math.degrees(math.atan2(inside, height)) if math.isfinite(inside) else -90.0
    tips = tip < tip_min_deg - 1e-9
    found = {"mass_g": total, "centre": [float(v) for v in centre],
             "inside_mm": inside if math.isfinite(inside) else None, "tip_deg": tip,
             "tips_at_angle": tips, "tap_checked": leaning is not None}
    tapped = False
    if leaning is not None:
        back = to_edge(centre[:2], leaning, hull)
        weight = total / 1000.0 * G * (back or 0.0) / 1000.0
        tap = tap_n * max(float(thing_centre[2]) - floor, 0.0) / 1000.0
        tapped = weight < tap_factor * tap - 1e-12
        found.update({"back_mm": back, "weight_nm": weight, "tap_nm": tap,
                      "tips_at_tap": tapped})
    found["stands"] = not tips and not tapped
    return found
