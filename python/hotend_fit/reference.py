"""References: real things a printed part is fitted to (docs/PROTOCOL.md section 4.6).

A reference is a thing that exists outside the model: a figure the user prints from somebody
else's file, a phone, a bought board. The model does not print it; it builds a part around
it. Two kinds reach a model the same way, as a `Reference`:

- a reference object: the request lists a file (`context.references`), the engine reads it
  as hostile input and hands the shape over as `ctx.references["name"]`, provenance
  `measured` (it is the user's real file);
- a bought device: `ctx.component("sample_phone")` loads a component from
  `hotend_fit.components`; its body is `component.reference`, and every number of it
  carries its own provenance and source.

What a model does with a reference:

    dumpling = ctx.references["dumpling"]
    dumpling.size                      # (x, y, z) in mm, exact from the file
    dumpling.volume, dumpling.bbox
    dumpling.hull()                    # the convex hull as a Solid
    dumpling.section(20.0)             # the outline 20 mm above its lowest point (Sketch)
    dumpling.silhouette()              # its largest horizontal outline (Sketch)

    pocket = dumpling.pocket("cradle", ctx=ctx, shape="cylinder")   # room for it, from ctx.fit
    basket = pocket.cut(basket, at=Pos(0, 0, floor))                # the cavity, open at the top
    pocket.radius, pocket.depth, pocket.gap                         # to size the walls with

Frame of a reference object: it stands on z = 0 with the centre of its footprint on the Z
axis, turned as the file has it. `at` (a Location, a Plane or an (x, y, z) position) is
where that frame sits in the model.

A pocket is one joint between a printed part and a real thing, the counterpart of a feature
card for a thing that is not printed:

- It takes no clearance argument. The room around the thing comes from `ctx.fit` for the
  named fit class (`cradle`, `stretch`, `loose`, `slide`, `snug`) and the thing's size; the
  thing is not printed here, so only the printed side is compensated. The printer's
  shrinkage is compensated as a scale of the whole pocket (a long pocket grows more than a
  short one) and the offsets as a uniform gap; `pocket.gap` is the resulting gap per side
  at the thing's widest point, which is the resolver's number.
- `shape` says what is kept free: `silhouette` (the thing's outline seen along the
  insertion direction, extruded over its height), `hull` (its convex hull), `cylinder` (the
  smallest upright cylinder around it) or `box`. All of them contain the thing.
- `direction` is the way the thing is taken out, in the reference's frame (`+z`, `-z`,
  `+x`, ... or a vector); it rests against the pocket's seat at the other end, where no gap
  is drawn.
- `pocket.cut(part, at)` cuts the room from a part and returns the new part (by default
  open along the direction for a clearance fit, closed for a `stretch` fit, whose opening
  the model makes itself). `pocket.place(at)` only says where the thing sits when the
  model shapes the cavity itself. Either is called once.
- The engine's `reference_fit` check then proves, on the solids and with its own copy of
  the reference, that no part reaches into that room (the clearance holds all round),
  that the thing can be put in and taken out along the direction (nothing is in the way
  except parts named `removable`, such as a lid), and for a `stretch` fit that the
  material is flexible, that the pocket grips at least half of the thing's rim and that
  the lip it is pushed past is not deeper than the material stretches.
- A `hold` pocket (a lip that reaches over the thing) is drawn as `stretch` in a flexible
  family and as `snug` in a stiff one; the check reads its lip per band of the rim and holds
  the thing on two opposite sides or all four corners, and in a stiff family lets it in only
  through `cards.spring_lip` cuts whose bend passes, or a frame named `removable`.
- `pocket.gauge()` is the smallest print that tests the fit before the product is printed:
  a ring that the thing must drop through (`cradle`) or a thin band of the pocket's rim
  that must stretch over the thing and stay on (`stretch`).

Guarantees:
- Every envelope contains the thing. A silhouette taken from a mesh is simplified only
  outwards and the result is checked to contain the exact outline; how far it may lie
  outside is `Pocket.envelope_tolerance` (mm).
- A reference is never a part: it is not in the B-rep, the exports or the plates. The
  viewer mesh shows it as a ghost.
- Nothing here reads a file. The engine reads reference files (`hotend_engine.reference_io`)
  and component data is read by `hotend_fit.components`.
"""

from __future__ import annotations

import contextlib
import math
import os
import re
import sys
import traceback
from dataclasses import dataclass, field
from typing import Any

import numpy as np

from .fit import HOLD, Clearance, FitError, FitResolver, resolver_of, spec_of

NAME_RE = re.compile(r"[a-z][a-z0-9_]{0,31}\Z")
KINDS = ("rigid", "soft")
SHAPES = ("silhouette", "hull", "cylinder", "box")
POCKET_FITS = ("cradle", "stretch", "loose", "slide", "snug", "hold")
AXES = {"+x": (1.0, 0.0, 0.0), "-x": (-1.0, 0.0, 0.0), "+y": (0.0, 1.0, 0.0),
        "-y": (0.0, -1.0, 0.0), "+z": (0.0, 0.0, 1.0), "-z": (0.0, 0.0, -1.0)}

# A silhouette taken from a mesh is simplified until it has at most this many corners.
MAX_OUTLINE_VERTICES = 160
OUTLINE_TOLERANCES_MM = (0.02, 0.05, 0.1, 0.2, 0.4, 0.8, 1.6)
# Planes a convex hull is described with: this many spread evenly, the six axis directions,
# and the flat faces of the exact hull that each make up 2 % of its surface or more.
HULL_PLANES = 384
HULL_FACES = 32
HULL_FACE_SHARE = 0.02
# Round corners of an offset outline are drawn with this many segments to the full turn.
ROUND_SEGMENTS = 64
# The room a pocket must keep free is tested this much smaller than it is drawn, so that
# faces which lie exactly on it (the pocket's own walls) are contact, not intrusion.
PROOF_TOLERANCE_MM = 0.005
OVERLAP_TOLERANCE_MM3 = 1e-3
# A wall counts as holding the thing where material starts within this of the drawn gap.
GRIP_PROBE_MM = 0.05
GRIP_STATIONS = 240
GRIP_LEVELS = (0.3, 0.5, 0.7)
# A stretch fit must touch at least this share of the thing's rim. A guess: a shell with
# every button and port cut open still holds about three quarters of a phone's rim.
MIN_GRIP_COVERAGE = 0.5
MAX_DECLARED_POCKETS = 64
# Gauges: the height of the test ring and band (Qidi's advice for a TPU case: "print a 5 mm
# test ring first", https://qidi3d.com/blogs/print-lab/tpu-phone-cases) and their wall.
GAUGE_HEIGHT_MM = 5.0
GAUGE_WALL_MM = 2.0
# The held check of a `hold` fit (`_verify_hold`). Design choices, reported in the data: the
# lip is read at these heights past the thing's far end, by rays inward from the thing's
# outline as far as HOLD_PROBE_MM; a station lies in a corner band when it is in the outer
# fifth of the outline's extent along both axes, otherwise in the side its normal faces. The
# side bands are the straight length the side rule reads (materials.HOLD_SIDE_SHARE).
HOLD_HEIGHTS_MM = (0.05, 0.5, 1.0, 1.5, 2.0)
HOLD_PROBE_MM = 6.0
HOLD_CORNER_SHARE = 0.8
HOLD_SIDES = ("+x", "-x", "+y", "-y")
HOLD_CORNERS = ("+x+y", "+x-y", "-x+y", "-x-y")
HOLD_BANDS = HOLD_SIDES + HOLD_CORNERS
HOLD_PAIRS = (("+x", "-x"), ("+y", "-y"))
# A ray starts this far outside the outline, so a face that lies on it is found (mm).
HOLD_EPS_MM = 1e-4
# How finely a part is meshed for the held check's rays: (mm, radians).
HOLD_MESH = (0.002, 0.1)
# A declared spring_lip: at most this many slots, each given by 4 numbers.
MAX_SPRING_CUTS = 12
MAX_SPRING_MM = 1000.0
# The sentences of the held check and of spring_lip, shared with the contract check.
NOT_AT_CORNERS = ("the spring cuts are not all at the corners, so Hotend cannot work out "
                  "the bend")
CORNER_LIP = ("the lip reaches over the corners, where the wall is curved and this estimate "
              "does not hold; keep the lip on the straight sides")
WALL_NOT_MEASURED = "the wall could not be measured"
# Where a slot is probed across the wall (shares of the declared wall, from its inner face):
# near the inner face, in the middle, near the outer face; the highest bottom found counts.
SLOT_PROBE_SHARES = (0.15, 0.5, 0.85)
# The slots are probed again across the measured wall when it is thicker than the declared
# one by more than this (mm).
SLOT_SPAN_TOLERANCE_MM = 0.05
# Where an arm's wall is measured: shares along its side band, and shares of the arm's height
# between its root and the lip; the thickest reading counts.
WALL_STATIONS = (0.25, 0.5, 0.75)
WALL_LEVELS = (0.25, 0.5, 0.75)
# Lip shorter than this past the outline does not count (mm).
HOLD_TOLERANCE_MM = 1e-6


class ReferenceProblem(ValueError):
    """A reference or a pocket cannot be used as asked. The message says what to change."""


def parse_direction(direction: Any) -> tuple[float, float, float]:
    """A direction as a unit vector: `+x` ... `-z`, or three numbers (not all zero)."""
    if isinstance(direction, str):
        if direction not in AXES:
            raise ReferenceProblem(
                f"direction must be one of {', '.join(AXES)} or a vector, got {direction!r}")
        return AXES[direction]
    try:
        vector = tuple(float(c) for c in direction)
    except (TypeError, ValueError):
        vector = ()
    length = math.sqrt(sum(c * c for c in vector)) if len(vector) == 3 else 0.0
    if not math.isfinite(length) or length < 1e-9:
        raise ReferenceProblem(f"direction must be a vector of three numbers, got {direction!r}")
    unit = tuple(c / length for c in vector)
    for axis in AXES.values():  # an axis given as a vector is exactly that axis
        if all(abs(a - b) < 1e-12 for a, b in zip(unit, axis, strict=True)):
            return axis
    return unit


def _rotation_to_z(direction: tuple[float, float, float]) -> np.ndarray:
    """The rotation R with R @ direction = +Z. Exact for the six axis directions."""
    exact = {
        AXES["+z"]: ((1, 0, 0), (0, 1, 0), (0, 0, 1)),
        AXES["-z"]: ((1, 0, 0), (0, -1, 0), (0, 0, -1)),
        AXES["+x"]: ((0, 0, -1), (0, 1, 0), (1, 0, 0)),
        AXES["-x"]: ((0, 0, 1), (0, 1, 0), (-1, 0, 0)),
        AXES["+y"]: ((1, 0, 0), (0, 0, -1), (0, 1, 0)),
        AXES["-y"]: ((1, 0, 0), (0, 0, 1), (0, -1, 0)),
    }
    if direction in exact:
        return np.array(exact[direction], dtype=np.float64)
    d = np.array(direction)
    axis = np.cross(d, (0.0, 0.0, 1.0))
    sine, cosine = float(np.linalg.norm(axis)), float(d[2])
    k = axis / sine
    cross = np.array([[0, -k[2], k[1]], [k[2], 0, -k[0]], [-k[1], k[0], 0]])
    return np.eye(3) + sine * cross + (1 - cosine) * (cross @ cross)


def _turn(rotation: np.ndarray) -> np.ndarray:
    """A rotation as the 3 x 4 matrix manifold3d transforms with."""
    return np.ascontiguousarray(np.hstack([rotation, np.zeros((3, 1))]), dtype=np.float64)


def _location(rotation: np.ndarray, translation: Any = (0.0, 0.0, 0.0)) -> Any:
    from build123d import Location
    from OCP.gp import gp_Trsf

    transformation = gp_Trsf()
    values = [float(v) for row, t in zip(rotation, translation, strict=True) for v in (*row, t)]
    transformation.SetValues(*values)
    return Location(transformation)


def _matrix_of(location: Any) -> tuple[np.ndarray, np.ndarray]:
    transformation = location.wrapped.Transformation()
    rows = [[transformation.Value(r, c) for c in (1, 2, 3, 4)] for r in (1, 2, 3)]
    matrix = np.array(rows, dtype=np.float64)
    return matrix[:, :3], matrix[:, 3]


def _signed_area(polygon: np.ndarray) -> float:
    x, y = polygon[:, 0], polygon[:, 1]
    return 0.5 * float(np.dot(x, np.roll(y, -1)) - np.dot(np.roll(x, -1), y))


def _outer(section: Any) -> Any:
    """A cross-section without its holes: what a thing's outline keeps other things out of."""
    import manifold3d

    polygons = [np.array(p, dtype=np.float64) for p in section.to_polygons()]
    kept = [p for p in polygons if len(p) >= 3 and _signed_area(p) > 0]
    return manifold3d.CrossSection(kept, manifold3d.FillRule.Positive) if kept else section


def _grown(section: Any, delta: float) -> Any:
    """`section` offset by `delta` with round corners. Outwards the corner arcs are drawn
    around the true arc, so the result contains the exact offset."""
    import manifold3d

    if abs(delta) < 1e-12:
        return section
    if delta > 0:
        delta = delta / math.cos(math.pi / ROUND_SEGMENTS)
    return section.offset(delta, manifold3d.JoinType.Round, 2.0, ROUND_SEGMENTS)


def _circle_through(points: list[np.ndarray]) -> tuple[np.ndarray, float]:
    """The smallest circle with up to three given points on its edge: (centre, radius)."""
    if not points:
        return np.zeros(2), 0.0
    if len(points) == 1:
        return points[0], 0.0
    if len(points) == 2:
        centre = (points[0] + points[1]) / 2.0
        return centre, float(np.linalg.norm(points[0] - centre))
    a, b, c = points
    d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]))
    if abs(d) < 1e-12:
        # Three points in a line: the two that lie farthest apart span the circle.
        pairs = [(a, b), (a, c), (b, c)]
        p, q = max(pairs, key=lambda pair: float(np.linalg.norm(pair[0] - pair[1])))
        return _circle_through([p, q])
    aa, bb, cc = float(a @ a), float(b @ b), float(c @ c)
    centre = np.array([
        (aa * (b[1] - c[1]) + bb * (c[1] - a[1]) + cc * (a[1] - b[1])) / d,
        (aa * (c[0] - b[0]) + bb * (a[0] - c[0]) + cc * (b[0] - a[0])) / d,
    ])
    return centre, float(np.linalg.norm(a - centre))


def _enclosing_circle(points: np.ndarray) -> tuple[float, float, float]:
    """The smallest circle around 2D points: (centre x, centre y, radius). Exact (Welzl's
    construction, written as loops): a circle that is merely close to the smallest one
    makes every round room and every part sized from it larger than the fit asks for. The
    radius is then taken from the farthest point, so the circle always contains them all."""
    points = np.unique(np.asarray(points, dtype=np.float64).reshape(-1, 2), axis=0)
    if len(points) == 0:
        return 0.0, 0.0, 0.0
    # Working about the middle keeps the arithmetic small; the fixed order keeps the
    # result the same from run to run.
    middle = (points.min(axis=0) + points.max(axis=0)) / 2.0
    scale = max(float(np.abs(points - middle).max()), 1e-12)
    work = (points - middle) / scale
    work = work[np.random.default_rng(20261117).permutation(len(work))]
    eps = 1e-12

    def outside(centre: np.ndarray, radius: float, point: np.ndarray) -> bool:
        return float(np.linalg.norm(point - centre)) > radius + eps

    centre, radius = work[0], 0.0
    for i in range(1, len(work)):
        if not outside(centre, radius, work[i]):
            continue
        centre, radius = work[i], 0.0
        for j in range(i):
            if not outside(centre, radius, work[j]):
                continue
            centre, radius = _circle_through([work[i], work[j]])
            for k in range(j):
                if outside(centre, radius, work[k]):
                    centre, radius = _circle_through([work[i], work[j], work[k]])
    centre = centre * scale + middle
    radius = float(np.sqrt(((points - centre) ** 2).sum(axis=1).max()))
    return float(centre[0]), float(centre[1]), radius


def _prism(polygons: list[np.ndarray], z_low: float, z_high: float) -> Any:
    """Upright prisms over 2D polygons, as one build123d shape."""
    from build123d import Compound, Face, Solid, Wire

    if z_high - z_low <= 1e-9:
        raise ReferenceProblem("the room for the reference has no height")
    solids = []
    for polygon in polygons:
        points = [(float(x), float(y), float(z_low)) for x, y in polygon]
        face = Face(Wire.make_polygon(points, close=True))
        solids.append(Solid.extrude(face, (0.0, 0.0, float(z_high - z_low))))
    if not solids:
        raise ReferenceProblem("the room for the reference is empty")
    return solids[0] if len(solids) == 1 else Compound(solids)


def tidy_polygon(polygon: np.ndarray, tolerance: float = 1e-3) -> np.ndarray:
    """A convex polygon without the corners that do not shape it: a corner closer than
    `tolerance` to the line through its neighbours is dropped (the short arcs an offset
    draws at every corner, points on a straight edge). The result lies inside the
    polygon by less than the tolerance and can be inset corner for corner."""
    points = [np.asarray(point, dtype=np.float64) for point in polygon]
    changed = True
    while changed and len(points) > 3:
        changed = False
        index = 0
        while index < len(points) and len(points) > 3:
            before, here, after = points[index - 1], points[index], points[(index + 1) % len(points)]
            chord = after - before
            length = float(np.linalg.norm(chord))
            away = (abs(float(chord[0] * (here - before)[1] - chord[1] * (here - before)[0])) / length
                    if length > 1e-12 else float(np.linalg.norm(here - before)))
            if away < tolerance:
                del points[index]
                changed = True
            else:
                index += 1
    return np.array(points)


def inset_polygon(polygon: np.ndarray, inset: float) -> np.ndarray | None:
    """A convex polygon (counter-clockwise) with every edge moved inwards by `inset`, corner
    for corner, so the result has the same number of points in the same order. None when
    an edge would vanish (the inset is larger than a corner's radius allows)."""
    points = np.asarray(polygon, dtype=np.float64)
    if abs(inset) < 1e-12:
        return points.copy()
    following = np.roll(points, -1, axis=0)
    edge = following - points
    length = np.linalg.norm(edge, axis=1)
    if np.any(length < 1e-9):
        return None
    normal = np.column_stack([edge[:, 1], -edge[:, 0]]) / length[:, None]  # outwards
    level = (normal * points).sum(axis=1) - inset
    before_normal, before_level = np.roll(normal, 1, axis=0), np.roll(level, 1)
    determinant = before_normal[:, 0] * normal[:, 1] - before_normal[:, 1] * normal[:, 0]
    moved = np.empty_like(points)
    straight = np.abs(determinant) < 1e-9
    safe = np.where(straight, 1.0, determinant)
    moved[:, 0] = (before_level * normal[:, 1] - before_normal[:, 1] * level) / safe
    moved[:, 1] = (before_normal[:, 0] * level - before_level * normal[:, 0]) / safe
    moved[straight] = points[straight] - inset * normal[straight]
    new_edge = np.roll(moved, -1, axis=0) - moved
    if np.any((new_edge * edge).sum(axis=1) <= 1e-9):
        return None
    return moved


def stacked_rings(rings: list[np.ndarray], heights: list[float]) -> tuple[np.ndarray, np.ndarray]:
    """A closed triangle mesh over rings of equal point count stacked at `heights` (rising):
    flat ends, and one band of two triangles per edge between neighbouring rings."""
    count = len(rings[0])
    vertices = np.concatenate([
        np.column_stack([ring, np.full(count, float(height))])
        for ring, height in zip(rings, heights, strict=True)])
    index = np.arange(count)
    following = (index + 1) % count
    triangles = []
    for level in range(len(rings) - 1):
        low, high = level * count, (level + 1) * count
        triangles.append(np.column_stack([low + index, low + following, high + following]))
        triangles.append(np.column_stack([low + index, high + following, high + index]))
    fan = np.arange(1, count - 1)
    top = (len(rings) - 1) * count
    triangles.append(np.column_stack([np.zeros(count - 2, dtype=int), fan + 1, fan]))
    triangles.append(np.column_stack([np.full(count - 2, top), top + fan, top + fan + 1]))
    return vertices, np.concatenate(triangles)


def solid_from_mesh(vertices: np.ndarray, triangles: np.ndarray) -> Any:
    """A closed triangle mesh as a build123d Solid, with coplanar triangles merged into
    faces. Meant for small convex meshes (a hull described by about a hundred planes)."""
    from build123d import Solid
    from OCP.BRepBuilderAPI import (
        BRepBuilderAPI_MakeFace,
        BRepBuilderAPI_MakePolygon,
        BRepBuilderAPI_MakeSolid,
        BRepBuilderAPI_Sewing,
    )
    from OCP.gp import gp_Pnt
    from OCP.ShapeUpgrade import ShapeUpgrade_UnifySameDomain
    from OCP.TopAbs import TopAbs_SHELL
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopoDS import TopoDS

    sewing = BRepBuilderAPI_Sewing(1e-6)
    points = [gp_Pnt(*(float(c) for c in vertex)) for vertex in vertices]
    for a, b, c in triangles:
        wire = BRepBuilderAPI_MakePolygon(points[a], points[b], points[c], True).Wire()
        sewing.Add(BRepBuilderAPI_MakeFace(wire, True).Face())
    sewing.Perform()
    explorer = TopExp_Explorer(sewing.SewedShape(), TopAbs_SHELL)
    if not explorer.More():
        raise ReferenceProblem("the hull of the reference could not be closed into a solid")
    solid = BRepBuilderAPI_MakeSolid(TopoDS.Shell(explorer.Current())).Solid()
    unify = ShapeUpgrade_UnifySameDomain(solid, True, True, False)
    unify.Build()
    result = Solid(TopoDS.Solid(unify.Shape()))
    if result.volume < 0:
        result = Solid(TopoDS.Solid(result.wrapped.Reversed()))
    return result


def _within_cylinder(solid: Any, cx: float, cy: float, radius: float, z_low: float,
                     z_high: float) -> Any:
    """The part of a convex `solid` inside the upright cylinder of `radius` about (cx, cy).
    A solid that is inside already is returned as it is."""
    from build123d import Align, Cylinder, Pos

    if radius <= 0:
        raise ReferenceProblem("the fit's interference is larger than the reference")
    corners = np.array([(v.X - cx, v.Y - cy) for v in solid.vertices()])
    if float(np.hypot(corners[:, 0], corners[:, 1]).max()) <= radius:
        return solid
    bar = Pos(cx, cy, z_low - 1.0) * Cylinder(
        radius, z_high - z_low + 2.0, align=(Align.CENTER, Align.CENTER, Align.MIN))
    common = solid.intersect(bar)
    solids = [s for item in (common or []) for s in item.solids()]
    if len(solids) != 1:
        raise ReferenceProblem("the room around the reference could not be built")
    return solids[0]


def _hull_directions() -> np.ndarray:
    """Unit vectors spread evenly over the sphere (a Fibonacci lattice) plus the six axes."""
    index = np.arange(HULL_PLANES) + 0.5
    polar = np.arccos(1 - 2 * index / HULL_PLANES)
    azimuth = np.pi * (1 + 5 ** 0.5) * index
    lattice = np.stack([np.cos(azimuth) * np.sin(polar), np.sin(azimuth) * np.sin(polar),
                        np.cos(polar)], axis=1)
    return np.concatenate([np.array(list(AXES.values())), lattice])


@dataclass
class _Frame:
    """A reference seen along one direction: local coordinates in which the direction is +Z."""

    direction: tuple[float, float, float]
    rotation: np.ndarray  # local = rotation @ reference
    z0: float
    z1: float
    exact: Any  # CrossSection: the outline seen along the direction, holes filled
    base: Any  # CrossSection the room is grown from; contains `exact`
    tolerance: float  # how far `base` may lie outside `exact` (mm)
    circle: tuple[float, float, float]
    bounds: tuple[float, float, float, float]
    hull_points: np.ndarray  # the hull's corners in local coordinates
    from_hull: bool  # the outline is the hull's because the mesh is not closed

    @property
    def centre(self) -> tuple[float, float]:
        return ((self.bounds[0] + self.bounds[2]) / 2, (self.bounds[1] + self.bounds[3]) / 2)

    @property
    def to_reference(self) -> Any:
        return _location(self.rotation.T)


class Reference:
    """A real thing a printed part is fitted to: its shape, exact measures and provenance.

    Made by the engine from a file the request lists (`ctx.references[name]`) or by a
    component from its data (`ctx.component(id).reference`); a model never constructs one.

    Measures (mm, in the reference's own frame): `bbox` ((min), (max)), `size`, `center`,
    `volume` and `area` of its surface, `closed` (False when the file's mesh has holes; the
    volume is then an estimate and outlines are taken from the convex hull), `hull_volume`.
    `kind` is `rigid` or `soft` (a squishy thing: fit it with the `cradle` class).
    `provenance` is `measured` for a reference object; `source` says where it came from.
    """

    def __init__(self, name: str, vertices: Any, triangles: Any, *, kind: str = "rigid",
                 provenance: str = "measured", source: dict | None = None,
                 notes: Any = (), outlines: dict | None = None,
                 outline_tolerance: float = 0.0, label: str | None = None,
                 profiles: dict | None = None) -> None:
        if not isinstance(name, str) or not NAME_RE.match(name):
            raise ReferenceProblem(
                f"reference name {name!r} is not allowed; use lower-case letters, digits "
                "and underscores, starting with a letter, at most 32 characters")
        if kind not in KINDS:
            raise ReferenceProblem(f"reference kind must be one of {', '.join(KINDS)}")
        self.name, self.kind, self.provenance = name, kind, provenance
        self.label = label or name
        self.source = dict(source or {})
        self.notes = list(notes)
        self.vertices = np.ascontiguousarray(vertices, dtype=np.float64).reshape(-1, 3)
        self.triangles = np.ascontiguousarray(triangles, dtype=np.int64).reshape(-1, 3)
        if len(self.triangles) == 0:
            raise ReferenceProblem(f"the reference '{name}' has no surface")
        # Exact outlines a component knows (direction -> polygons), with their tolerance.
        self._outlines = dict(outlines or {})
        self._outline_tolerance = float(outline_tolerance)
        # The section of the body's edge a component knows (direction -> points (inset
        # from the outline, height above the seat), rising): its rounded shoulders.
        self._profiles = {parse_direction(key): [(float(d), float(z)) for d, z in value]
                          for key, value in (profiles or {}).items()}
        self._frames: dict[tuple, _Frame] = {}
        self._manifold: Any = None
        self._manifold_tried = False
        self._hull: Any = None

    # ---- measures -------------------------------------------------------------------

    @property
    def bbox(self) -> tuple[tuple[float, ...], tuple[float, ...]]:
        return (tuple(float(v) for v in self.vertices.min(axis=0)),
                tuple(float(v) for v in self.vertices.max(axis=0)))

    @property
    def size(self) -> tuple[float, float, float]:
        low, high = self.bbox
        return tuple(h - lo for lo, h in zip(low, high, strict=True))

    @property
    def center(self) -> tuple[float, float, float]:
        low, high = self.bbox
        return tuple((lo + h) / 2 for lo, h in zip(low, high, strict=True))

    def _solid(self) -> Any:
        """The mesh as a manifold3d.Manifold, or None when it is not a closed surface."""
        if not self._manifold_tried:
            import manifold3d

            self._manifold_tried = True
            candidate = manifold3d.Manifold(manifold3d.Mesh64(
                vert_properties=np.array(self.vertices, dtype=np.float64, order="C"),
                tri_verts=np.array(self.triangles, dtype=np.uint64, order="C"),
            ))
            if candidate.status() == manifold3d.Error.NoError and not candidate.is_empty():
                self._manifold = candidate
        return self._manifold

    @property
    def closed(self) -> bool:
        return self._solid() is not None

    @property
    def volume(self) -> float:
        solid = self._solid()
        if solid is not None:
            return float(solid.volume())
        tri = self.vertices[self.triangles]
        return abs(float(np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2])).sum())) / 6

    @property
    def area(self) -> float:
        tri = self.vertices[self.triangles]
        return 0.5 * float(np.linalg.norm(
            np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1).sum())

    def _hull_manifold(self) -> Any:
        if self._hull is None:
            import manifold3d

            self._hull = manifold3d.Manifold.hull_points(
                np.array(self.vertices, dtype=np.float64, order="C"))
        return self._hull

    def _hull_face_normals(self) -> np.ndarray:
        """Unit normals of the large flat faces of the exact hull (coplanar triangles
        counted as one face), in the reference's frame."""
        mesh = self._hull_manifold().to_mesh64()
        corners = np.array(mesh.vert_properties)[:, :3][np.array(mesh.tri_verts)]
        cross = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
        doubled = np.linalg.norm(cross, axis=1)
        keep = doubled > 0
        normals = np.round(cross[keep] / doubled[keep][:, None], 6)
        unique, inverse = np.unique(normals, axis=0, return_inverse=True)
        area = np.zeros(len(unique))
        np.add.at(area, inverse.ravel(), doubled[keep])
        # Only real faces: a facet of a round thing is no better than the even spread.
        order = np.argsort(-area, kind="stable")[:HULL_FACES]
        largest = unique[order][area[order] >= HULL_FACE_SHARE * area.sum()]
        return largest / np.linalg.norm(largest, axis=1)[:, None]

    @property
    def hull_volume(self) -> float:
        return float(self._hull_manifold().volume())

    # ---- outlines -------------------------------------------------------------------

    def _frame(self, direction: Any = "+z") -> _Frame:
        unit = parse_direction(direction)
        if unit in self._frames:
            return self._frames[unit]
        import manifold3d

        rotation = _rotation_to_z(unit)
        hull_points = np.array(self._hull_manifold().to_mesh64().vert_properties)[:, :3] @ rotation.T
        z0, z1 = float(hull_points[:, 2].min()), float(hull_points[:, 2].max())
        from_hull = False
        if unit in self._outlines:
            exact = manifold3d.CrossSection(
                [np.array(p, dtype=np.float64) for p in self._outlines[unit]],
                manifold3d.FillRule.Positive)
            base, tolerance = exact, self._outline_tolerance
        else:
            solid = self._solid()
            if solid is None:
                from_hull = True
                exact = manifold3d.CrossSection.hull_points(
                    np.array(hull_points[:, :2], dtype=np.float64, order="C"))
            else:
                exact = _outer(solid.transform(_turn(rotation)).project())
            base, tolerance = self._simplified(exact)
        if exact.is_empty():
            raise ReferenceProblem(f"the reference '{self.name}' has no outline along {direction!r}")
        corners = np.concatenate([np.array(p) for p in base.to_polygons()])
        frame = _Frame(unit, rotation, z0, z1, exact, base, tolerance,
                       _enclosing_circle(corners), tuple(float(v) for v in exact.bounds()),
                       hull_points, from_hull)
        self._frames[unit] = frame
        return frame

    @staticmethod
    def _simplified(exact: Any) -> tuple[Any, float]:
        """An outline with few corners that contains `exact`, and how far outside it may
        lie. Simplifying moves an outline by up to its tolerance either way, so the
        outline is first grown by that much and the result is checked to contain the
        original; the tolerance is raised until the corner count fits."""
        best = (exact, 0.0)
        if exact.num_vert() <= MAX_OUTLINE_VERTICES:
            return best
        area = exact.area()
        for tolerance in OUTLINE_TOLERANCES_MM:
            for grow in (1.0, 2.0, 4.0):
                candidate = _outer(_grown(exact, grow * tolerance).simplify(tolerance))
                if (exact - candidate).area() <= 1e-9 * max(area, 1.0):
                    best = (candidate, (grow + 1.0) * tolerance)
                    break
            if best[0].num_vert() <= MAX_OUTLINE_VERTICES:
                break
        return best

    def _sketch(self, section: Any, frame: _Frame, z: float) -> Any:
        from build123d import Face, Sketch, Wire

        faces, holes = [], []
        for polygon in section.to_polygons():
            polygon = np.array(polygon)
            if len(polygon) < 3:
                continue
            face = Face(Wire.make_polygon([(float(x), float(y), float(z)) for x, y in polygon],
                                          close=True))
            (faces if _signed_area(polygon) > 0 else holes).append(face)
        if not faces:
            raise ReferenceProblem(f"the reference '{self.name}' has no outline there")
        sketch = Sketch(faces)
        if holes:
            sketch = sketch - Sketch(holes)
        return frame.to_reference * sketch

    def silhouette(self, direction: Any = "+z") -> Any:
        """The thing's largest outline seen along `direction` (its shadow), as a build123d
        Sketch lying at its lowest point along that direction, holes filled. For a
        reference object the outline has at most 160 corners and contains the exact
        shadow. `silhouette_points` gives the same outline as numbers."""
        frame = self._frame(direction)
        return self._sketch(frame.base, frame, frame.z0)

    def silhouette_points(self, direction: Any = "+z") -> list[list[tuple[float, float]]]:
        """The outline of `silhouette` as lists of (x, y) points, counter-clockwise, in the
        plane across `direction` (for `+z`: the reference's own x and y)."""
        return [[(float(x), float(y)) for x, y in polygon]
                for polygon in self._frame(direction).base.to_polygons()]

    def silhouette_size(self, direction: Any = "+z") -> dict:
        """Numbers of the silhouette along `direction`: `area` (mm2), `size` (its two
        extents), `radius` and `center` of the smallest circle around it, and `height`
        (the thing's extent along the direction)."""
        frame = self._frame(direction)
        x0, y0, x1, y1 = frame.bounds
        return {"area": float(frame.exact.area()), "size": (x1 - x0, y1 - y0),
                "radius": frame.circle[2], "center": frame.circle[:2],
                "height": frame.z1 - frame.z0}

    def section_points(self, height: float, direction: Any = "+z") -> list[list[tuple[float, float]]]:
        """The cross-section `height` mm above the thing's lowest point along `direction`,
        as lists of (x, y) points: outer outlines counter-clockwise, holes clockwise.
        Needs a closed mesh."""
        frame = self._frame(direction)
        solid = self._solid()
        if solid is None:
            raise ReferenceProblem(
                f"the reference '{self.name}' is not a closed surface, so it has no "
                "cross-sections; use its silhouette or hull")
        if not 0.0 <= height <= frame.z1 - frame.z0:
            raise ReferenceProblem(
                f"height {height!r} is outside the reference '{self.name}', which is "
                f"{frame.z1 - frame.z0:.2f} mm tall along this direction")
        section = solid.transform(_turn(frame.rotation)).slice(frame.z0 + float(height))
        return [[(float(x), float(y)) for x, y in polygon] for polygon in section.to_polygons()]

    def section(self, height: float, direction: Any = "+z", tolerance: float = 0.05) -> Any:
        """The cross-section `height` mm above the thing's lowest point along `direction`,
        as a build123d Sketch at that height. Corners closer than `tolerance` to a straight
        line are left out (a section of a fine mesh has thousands). Needs a closed mesh."""
        import manifold3d

        frame = self._frame(direction)
        polygons = [np.array(p) for p in self.section_points(height, direction)]
        section = manifold3d.CrossSection(polygons, manifold3d.FillRule.EvenOdd)
        if tolerance > 0:
            section = section.simplify(float(tolerance))
        return self._sketch(section, frame, frame.z0 + float(height))

    def hull(self) -> Any:
        """The convex hull as a build123d Solid in the reference's frame. It is described
        by planes (an even spread of directions and the large flat faces of the exact
        hull), so it contains the exact hull and lies a fraction of a millimetre outside
        it where the thing is round; `hull_volume` is the exact hull's volume."""
        return self._room(self._frame("+z"), "hull", 0.0, 0.0, 0.0, 0.0, 1.0)

    # ---- the room around the thing ----------------------------------------------------

    def _lateral(self, frame: _Frame, shape: str, offset: float, scale: float) -> Any:
        """The outline of the room across the direction, scaled about its centre and grown
        by `offset`, as a CrossSection."""
        import manifold3d

        if shape == "silhouette":
            section = frame.base
        elif shape == "hull":
            section = frame.base.hull()
        elif shape == "box":
            x0, y0, x1, y1 = frame.bounds
            cx, cy = frame.centre
            hx, hy = (x1 - x0) / 2 * scale + offset, (y1 - y0) / 2 * scale + offset
            if hx <= 0 or hy <= 0:
                raise ReferenceProblem("the fit's interference is larger than the reference")
            return manifold3d.CrossSection.square((2 * hx, 2 * hy)).translate((cx - hx, cy - hy))
        else:
            cx, cy, radius = frame.circle
            if radius * scale + offset <= 0:
                raise ReferenceProblem("the fit's interference is larger than the reference")
            return manifold3d.CrossSection.circle(radius * scale + offset, 256).translate((cx, cy))
        cx, cy = frame.centre
        section = section.translate((-cx, -cy)).scale((scale, scale)).translate((cx, cy))
        section = _outer(_grown(section, offset))
        if section.is_empty():
            raise ReferenceProblem("the fit's interference is larger than the reference")
        return section

    def has_profile(self, direction: Any = "+z") -> bool:
        """Whether the section of the body's edge is known along `direction` (a component
        whose maker states it): `Pocket.room(fitted=True)` then follows the rounded edges."""
        return parse_direction(direction) in self._profiles

    def _fitted_room(self, frame: _Frame, offset: float, top: float, sweep: float,
                     inset: float, scale: float) -> Any | None:
        """The room of `_room` for the `silhouette` shape, following the section of the
        body's edge: the outline's rings, each moved in by the section's inset, stacked.
        Below the widest level the rings stay where the seat puts them; from the widest
        level up they are raised by `top` and `sweep`, so the room holds the thing wherever
        the gap lets it go. None when the outline cannot be inset corner for corner."""
        profile = self._profiles[frame.direction]
        polygons = [np.array(p) for p in self._lateral(frame, "silhouette", offset, scale).to_polygons()]
        if len(polygons) != 1 or _signed_area(polygons[0]) <= 0:
            return None
        base = tidy_polygon(polygons[0])
        insets = [d for d, _ in profile]
        widest = min(insets)
        first = insets.index(widest)
        last = len(insets) - 1 - insets[::-1].index(widest)
        rings, heights = [], []
        for index, (d, z) in enumerate(profile):
            ring = inset_polygon(base, (d - widest) * scale)
            if ring is None:
                return None
            if index <= first:
                levels = [frame.z0 + inset + z * scale]
                if index == first == last:
                    levels.append(frame.z0 + z * scale + top + sweep)
            else:
                levels = [frame.z0 + z * scale + top + sweep] if index >= last else []
            for level in levels:
                rings.append(ring)
                heights.append(level)
        kept_rings, kept_heights = [rings[0]], [heights[0]]
        for ring, height in zip(rings[1:], heights[1:], strict=True):
            if height > kept_heights[-1] + 1e-9:
                kept_rings.append(ring)
                kept_heights.append(height)
        if len(kept_rings) < 2:
            raise ReferenceProblem("the room for the reference has no height")
        return solid_from_mesh(*stacked_rings(kept_rings, kept_heights))

    def _room(self, frame: _Frame, shape: str, offset: float, top: float, sweep: float,
              inset: float, scale: float, fitted: bool = False) -> Any:
        """The room around the thing in the reference's frame: the shape scaled by `scale`
        about the seat's centre, grown sideways by `offset`, by `top` at the far end and
        raised by `inset` at the seat, and extended by `sweep` along the direction. With
        `fitted`, a silhouette room follows the section of the body's edge where it is
        known (`has_profile`); otherwise it is the upright prism over the outline."""
        z_low = frame.z0 + inset
        z_high = frame.z0 + (frame.z1 - frame.z0) * scale + top + sweep
        if fitted and shape == "silhouette" and frame.direction in self._profiles:
            solid = self._fitted_room(frame, offset, top, sweep, inset, scale)
            if solid is not None:
                return frame.to_reference * solid
        if shape == "hull":
            solid = self._hull_room(frame, offset, z_low, z_high, sweep, scale)
            # The hull is described by planes, and on a round thing they meet outside the
            # circle around it. The thing and its gap lie inside that circle, so the room
            # ends there too: a round cavity of `Pocket.radius` holds it, as documented.
            cx, cy, radius = frame.circle
            solid = _within_cylinder(solid, cx, cy, radius * scale + offset, z_low, z_high)
        elif shape == "cylinder":
            from build123d import Align, Cylinder, Pos

            cx, cy, radius = frame.circle
            if radius * scale + offset <= 0 or z_high <= z_low:
                raise ReferenceProblem("the fit's interference is larger than the reference")
            solid = Pos(cx, cy, z_low) * Cylinder(
                radius * scale + offset, z_high - z_low,
                align=(Align.CENTER, Align.CENTER, Align.MIN))
        else:
            section = self._lateral(frame, shape, offset, scale)
            polygons = [np.array(p) for p in section.to_polygons()]
            solid = _prism([p for p in polygons if len(p) >= 3], z_low, z_high)
        return frame.to_reference * solid

    def _hull_room(self, frame: _Frame, offset: float, z_low: float, z_high: float,
                   sweep: float, scale: float) -> Any:
        import manifold3d

        directions = np.concatenate([_hull_directions(), self._hull_face_normals() @ frame.rotation.T])
        cx, cy = frame.centre
        points = (frame.hull_points - (cx, cy, frame.z0)) * scale + (cx, cy, frame.z0)
        supports = (points @ directions.T).max(axis=0) + offset
        low = points.min(axis=0) - abs(offset) - 1.0
        high = points.max(axis=0) + abs(offset) + 1.0
        room = manifold3d.Manifold.cube(tuple(float(v) for v in high - low)).translate(
            tuple(float(v) for v in low))
        for normal, support in zip(directions, supports, strict=True):
            if tuple(normal) == AXES["+z"]:
                support = z_high - sweep
            elif tuple(normal) == AXES["-z"]:
                support = -z_low
            room = room.trim_by_plane(tuple(float(-v) for v in normal), float(-support))
        if room.is_empty():
            raise ReferenceProblem("the fit's interference is larger than the reference")
        if sweep > 0:
            # The room moved along the direction is the hull of the room where it starts
            # and where it ends: exactly as wide as the room. (Adding the sweep to each
            # plane instead lets the planes that lean upwards drift outwards, so the swept
            # room came out wider than the room above its widest level, and a round
            # cavity that held the room was reported as trapping the thing.)
            room = manifold3d.Manifold.batch_hull(
                [room, room.translate((0.0, 0.0, float(sweep)))])
        mesh = room.to_mesh64()
        return solid_from_mesh(np.array(mesh.vert_properties)[:, :3], np.array(mesh.tri_verts))

    def envelope(self, fit: str, ctx: Any, *, shape: str = "silhouette",
                 direction: Any = "+z") -> Any:
        """The room this thing needs with the named fit class, as a build123d Solid in the
        reference's frame: its `shape` (`silhouette`, `hull`, `cylinder` or `box`) grown by
        the clearance `ctx.fit` resolves, never by a typed number. Cutting it by hand is not
        verified (the `fit_pairs` check warns about a clearance taken without a card or a
        pocket); use `pocket(...)` to have the fit proven."""
        return Pocket(self, fit, ctx=ctx, shape=shape, direction=direction,
                      _declare=False).envelope

    def pocket(self, fit: str = "cradle", *, ctx: Any, shape: str = "silhouette",
               direction: Any = "+z", removable: Any = (), name: str | None = None) -> Pocket:
        """A pocket for this thing: `Pocket(self, fit, ctx=ctx, ...)`."""
        return Pocket(self, fit, ctx=ctx, shape=shape, direction=direction,
                      removable=removable, name=name)

    # ---- reporting ------------------------------------------------------------------

    def report(self) -> dict:
        """The reference as data for a result: where it came from and its measures."""
        low, high = self.bbox
        outline = self.silhouette_size("+z")
        return {
            "name": self.name, "label": self.label, "kind": self.kind,
            "provenance": self.provenance, "source": self.source,
            "bbox": {"min": [round(v, 4) for v in low], "max": [round(v, 4) for v in high]},
            "size": [round(v, 4) for v in self.size],
            "volume": round(self.volume, 3), "area": round(self.area, 3),
            "closed": self.closed, "hull_volume": round(self.hull_volume, 3),
            "vertices": len(self.vertices), "triangles": len(self.triangles),
            "silhouette": {
                "direction": "+z", "area": round(outline["area"], 3),
                "size": [round(v, 4) for v in outline["size"]],
                "radius": round(outline["radius"], 4),
                "center": [round(v, 4) for v in outline["center"]],
            },
            "notes": list(self.notes),
        }


class Pocket:
    """A pocket: the room a printed part keeps for a real thing, with a proven fit.

        pocket = ctx.references["dumpling"].pocket("cradle", ctx=ctx, shape="cylinder")
        basket = pocket.cut(basket, at=Pos(0, 0, floor))

    `fit` is `cradle` (a soft thing dropped into a rigid holder, generous room), `stretch`
    (a flexible shell that grips a rigid thing; the material must be flexible), or one of
    the clearance classes `loose`, `slide`, `snug` for a rigid thing in a rigid part, or
    `hold` (a part whose lip reaches over the thing and keeps it in: drawn as `stretch` in a
    flexible family, as `snug` in a stiff one, which needs `cards.spring_lip` cuts or a frame
    named in `removable` to let the thing in). `shape` is `silhouette`, `hull`, `cylinder` or `box`; `direction` the way the thing is
    taken out, in the reference's frame; `removable` names parts that are taken off first
    (a lid): they may close the way out but must still stay out of the room.

    Numbers for sizing the part around it (mm): `gap` (per side at the widest point, from
    the fit resolver), `radius` and `center` (the circle around the room's outline, about
    the direction), `size` (the room's extents: two across, one along the direction),
    `depth` (the thing's own height along the direction), `top_gap` (room kept beyond the
    thing's far end). `envelope` is the room as a Solid in the reference's frame.

    `cut(part, at)` or `place(at)` is called once; `at` is where the reference's frame sits
    in the model. The `reference_fit` check verifies the result.
    """

    kind = "pocket"

    def __init__(self, reference: Reference, fit: str = "cradle", *, ctx: Any,
                 shape: str = "silhouette", direction: Any = "+z", removable: Any = (),
                 name: str | None = None, _declare: bool = True,
                 _clearance: Clearance | None = None) -> None:
        if not isinstance(reference, Reference):
            raise ReferenceProblem(
                "a pocket is made for a reference: ctx.references[name] or "
                f"ctx.component(id).reference, got {type(reference).__name__}")
        if fit not in POCKET_FITS:
            raise ReferenceProblem(
                f"a pocket's fit must be one of {', '.join(POCKET_FITS)}, got {fit!r}")
        if shape not in SHAPES:
            raise ReferenceProblem(f"a pocket's shape must be one of {', '.join(SHAPES)}, got {shape!r}")
        if isinstance(removable, str):
            removable = (removable,)
        removable = tuple(removable)
        if not all(isinstance(part, str) and NAME_RE.match(part) for part in removable):
            raise ReferenceProblem("removable must name parts of the model")
        self.resolver: FitResolver = resolver_of(ctx)
        self.reference, self.fit, self.shape = reference, fit, shape
        self.direction = parse_direction(direction)
        self.removable = removable
        self._frame = reference._frame(self.direction)
        x0, y0, x1, y1 = self._frame.bounds
        height = self._frame.z1 - self._frame.z0
        self.nominal = max(x1 - x0, y1 - y0, height)
        try:
            self.clearance = _clearance or self.resolver.clearance(
                fit, self.nominal, printed_peg=False)
        except FitError as exc:
            raise ReferenceProblem(str(exc)) from exc
        # The resolver compensates shrinkage as half the nominal size times the ratio; a
        # pocket applies the same ratio as a scale, so every dimension of it gets its own.
        self.shrink = float(self.resolver.calibration.xy_shrink.value)
        self.scale = 1.0 + self.shrink
        self.offset = self.clearance.gap - self.shrink * self.nominal / 2.0
        self.top_gap = max(self.offset, 0.0)
        self.at: Any = None
        self.through: bool | None = None
        # The spring cuts of a `hold` pocket (`cards.spring_lip`): cuts, cut_depth, cut_width,
        # wall and `at` (per slot its point on the outline and its outward direction, in the
        # pocket's own frame), or None.
        self.spring_lip: dict | None = None
        self._declare = _declare
        if name is None:
            name = f"pocket_{len(self.resolver.pockets) + 1}"
        if not isinstance(name, str) or not NAME_RE.match(name):
            raise ReferenceProblem(
                f"pocket name {name!r} is not allowed; use lower-case letters, digits and "
                "underscores, starting with a letter, at most 32 characters")
        self.name = name
        if _declare:
            if len(self.resolver.pockets) >= MAX_DECLARED_POCKETS:
                raise ReferenceProblem(f"a model has at most {MAX_DECLARED_POCKETS} pockets")
            self.resolver.pockets.append(self)
            self.resolver.references.setdefault(reference.name, reference)

    # ---- numbers ---------------------------------------------------------------------

    @property
    def drawn_as(self) -> str:
        """The class whose numbers draw this pocket: its fit, or for `hold` the class its
        family takes (`stretch` or `snug`)."""
        return self.clearance.resolved_as or self.fit

    @property
    def gap(self) -> float:
        """The gap per side between the thing and the pocket's wall at the thing's widest
        point, as drawn: the printed gap the fit aims for (`clearance.target`, negative
        for a stretch fit) plus what this printer takes away."""
        return self.clearance.gap

    @property
    def depth(self) -> float:
        return self._frame.z1 - self._frame.z0

    @property
    def radius(self) -> float:
        """The radius of the smallest circle around the room's outline (about `direction`):
        a round cavity of this radius holds the thing with the fit's gap."""
        return self._frame.circle[2] * self.scale + self.offset

    @property
    def center(self) -> tuple[float, float, float]:
        """The centre of that circle at the seat, in the reference's frame."""
        cx, cy, _ = self._frame.circle
        point = self._frame.rotation.T @ np.array([cx, cy, self._frame.z0])
        return tuple(float(v) for v in point)

    @property
    def size(self) -> tuple[float, float, float]:
        """The room's extents: two across the direction and one along it."""
        x0, y0, x1, y1 = self._frame.bounds
        return ((x1 - x0) * self.scale + 2 * self.offset, (y1 - y0) * self.scale + 2 * self.offset,
                self.depth * self.scale + self.top_gap)

    @property
    def envelope_tolerance(self) -> float:
        """How far the room's outline may lie outside the exact one (mm): 0 for `cylinder`
        and `box` and for a bought device, a few hundredths for a mesh silhouette."""
        return 0.0 if self.shape in ("cylinder", "box") else self._frame.tolerance

    # ---- solids ----------------------------------------------------------------------

    def room(self, *, inset: float = 0.0, sweep: float = 0.0, offset: float | None = None,
             top: float | None = None, fitted: bool = False) -> Any:
        """The room in the reference's frame, optionally `inset` on every side (a test
        solid), extended by `sweep` along the direction, or with another sideways offset.
        It is the upright prism over the outline: what `cut` removes, and with another
        `offset` the shape of walls and lips. `fitted=True` gives the room that follows
        the rounded edges of a component whose maker states their section (`fitted` is
        True on the pocket then): the room the `reference_fit` check proves free, so a
        lip may lean into the corner a rounded edge leaves, down to that room."""
        lateral = self.offset if offset is None else offset
        return self.reference._room(
            self._frame, self.shape, lateral - inset,
            (self.top_gap if top is None else top) - inset, sweep, inset, self.scale,
            fitted=fitted)

    def taper(self, low: float, high: float, inset: float, *, offset: float | None = None) -> Any:
        """The room's outline as a frustum, in the reference's frame: at `low` mm above
        the seat the outline (with the pocket's offset, or another `offset`), at `high`
        the same outline moved in by `inset` mm, corner for corner (negative: moved out).
        For a lip that leans over a rounded edge at an angle that prints without support,
        or a bevel around an opening: every face of it is flat. Not for the `hull`,
        `cylinder` and `box` shapes."""
        if self.shape != "silhouette":
            raise ReferenceProblem("a taper is made from a silhouette pocket's outline")
        if not all(isinstance(v, (int, float)) and math.isfinite(v) for v in (low, high, inset)) \
                or high - low <= 1e-6:
            raise ReferenceProblem("a taper needs two heights, the lower first, and an inset")
        lateral = self.offset if offset is None else float(offset)
        polygons = [np.array(q) for q in self.reference._lateral(
            self._frame, self.shape, lateral, self.scale).to_polygons()]
        base = tidy_polygon(polygons[0]) if len(polygons) == 1 else None
        ring = inset_polygon(base, float(inset)) if base is not None else None
        if ring is None:
            raise ReferenceProblem(
                "the outline cannot be moved in that far corner for corner; use a smaller inset")
        z0 = self._frame.z0
        return self._frame.to_reference * solid_from_mesh(
            *stacked_rings([base, ring], [z0 + float(low), z0 + float(high)]))

    @property
    def fitted(self) -> bool:
        """Whether `room(fitted=True)` differs from the prism: the reference states the
        section of its edge along the pocket's direction and the shape is `silhouette`."""
        return self.shape == "silhouette" and self.reference.has_profile(self.direction)

    @property
    def envelope(self) -> Any:
        """The room as a build123d Solid in the reference's frame."""
        return self.room()

    def _placed(self, at: Any) -> Any:
        from .cards.base import as_location

        if self.at is not None:
            raise ReferenceProblem(
                f"{self.name} was already placed; a pocket is one joint, so make one pocket "
                "for each thing a part holds")
        try:
            return as_location(at)
        except ValueError as exc:
            raise ReferenceProblem(str(exc)) from exc

    def place(self, at: Any = None) -> Pocket:
        """Say where the thing sits (the reference's frame in the model) without cutting
        anything: for a model that shapes the cavity itself. The check still proves the
        room is free and the way out is clear."""
        self.at = self._placed(at)
        self.through = False
        return self

    def cut(self, part: Any, at: Any = None, *, through: bool | None = None) -> Any:
        """Cut the room from `part` with the reference's frame at `at`; returns the new
        part. `through` extends the cut along the direction until it leaves the part, so
        the thing can be put in (default: yes for a clearance fit, no for `stretch`)."""
        from build123d import Part

        from .cards.base import as_shape

        try:
            shape = as_shape(part)
        except ValueError as exc:
            raise ReferenceProblem(str(exc)) from exc
        frame = self._placed(at)
        if through is None:
            through = self.fit not in ("stretch", HOLD)
        sweep = 0.0
        if through:
            rotation, translation = _matrix_of(frame)
            along = rotation @ np.array(self.direction)
            box = shape.bounding_box()
            corners = np.array([[x, y, z] for x in (box.min.X, box.max.X)
                                for y in (box.min.Y, box.max.Y) for z in (box.min.Z, box.max.Z)])
            seat = float(along @ translation) + self._frame.z0
            reach = float((corners @ along).max()) - seat
            # Until the seat of the room has left the part: a room that narrows towards
            # its far end (a hull) is only out once its widest level is.
            sweep = max(reach, 0.0) + 1.0
        result = shape - frame * self.room(sweep=sweep)
        if not result.solids():
            raise ReferenceProblem(f"cutting {self.name} left nothing of the part")
        if not isinstance(result, Part):
            result = Part(result.wrapped)
        for attribute in ("label", "color"):
            value = getattr(shape, attribute, None)
            if value:
                setattr(result, attribute, value)
        self.at, self.through = frame, bool(through)
        return result

    # ---- data ------------------------------------------------------------------------

    def _args(self) -> dict:
        return {"reference": self.reference.name, "fit": self.fit, "shape": self.shape,
                "direction": list(self.direction)}

    def declaration(self) -> dict:
        """The pocket as plain JSON data, for a process that verifies it without having
        run the model: which reference, fit, shape and direction, the removable parts, where
        it was placed (12 numbers, or null when it never was) and its spring cuts (null
        without)."""
        from .cards.base import frame_to_json

        return {
            "pocket": self.name, **self._args(), "removable": list(self.removable),
            "frame": None if self.at is None else frame_to_json(self.at),
            "through": bool(self.through),
            "spring_lip": None if self.spring_lip is None else {
                **self.spring_lip, "at": [list(slot) for slot in self.spring_lip["at"]]},
        }

    # ---- the gauge -------------------------------------------------------------------

    def gauge_set(self) -> Any:
        """The test print of this pocket as one named part lying on the bed: a ring whose
        inside is the pocket's outline, 5 mm tall with a 2 mm wall. For a `cradle` the
        thing must drop through it; for a `stretch` fit it is a band of the pocket's rim
        that must stretch over the thing and stay on. `dimensions` says what to measure
        with a caliper (the two inside widths), for the `calibrate` op."""
        from build123d import Align, Cylinder, Pos

        from .cards.base import Gauge

        frame = self._frame
        if self.shape == "cylinder":
            cx, cy, radius = frame.circle
            inner_radius = radius * self.scale + self.offset
            ring = Pos(cx, cy, 0) * (
                Cylinder(inner_radius + GAUGE_WALL_MM, GAUGE_HEIGHT_MM,
                         align=(Align.CENTER, Align.CENTER, Align.MIN))
                - Cylinder(inner_radius, GAUGE_HEIGHT_MM,
                           align=(Align.CENTER, Align.CENTER, Align.MIN)))
            widths = (2 * inner_radius, 2 * inner_radius)
        else:
            inner = self.reference._lateral(frame, self.shape, self.offset, self.scale)
            outer = self.reference._lateral(frame, self.shape, self.offset + GAUGE_WALL_MM,
                                            self.scale)
            ring = (_prism([np.array(p) for p in outer.to_polygons()], 0.0, GAUGE_HEIGHT_MM)
                    - _prism([np.array(p) for p in inner.to_polygons()], 0.0, GAUGE_HEIGHT_MM))
            x0, y0, x1, y1 = inner.bounds()
            widths = (x1 - x0, y1 - y0)
        box = ring.bounding_box()
        ring = Pos(-box.min.X, -(box.min.Y + box.max.Y) / 2, -box.min.Z) * ring
        what = ("the thing must drop through the ring without being squeezed"
                if self.drawn_as != "stretch" else
                "the band must stretch over the thing and stay on when it is shaken")
        dimensions = [
            {"id": f"inside_{axis}", "half": "ring", "feature": "hole", "drawn": float(width),
             "what": f"the inside of the ring across its {words} ({what})"}
            for axis, width, words in (("a", widths[0], "first width"),
                                       ("b", widths[1], "second width"))
        ]
        return Gauge(self.kind, {"gauge_ring": ring}, [], dimensions)

    def gauge(self) -> Any:
        """The smallest print that tests this fit: the ring of `gauge_set`."""
        return self.gauge_set().parts["gauge_ring"]


# --------------------------------------------------------------------------------------
# declarations of another process
# --------------------------------------------------------------------------------------


def restore_components(resolver: FitResolver, declarations: Any) -> list[str]:
    """Load the components a model's process says it used onto `resolver`, from this
    process's own component data. Returns one sentence per entry that could not be."""
    from .components import MAX_FEATURES, ComponentError, use_component

    if not isinstance(declarations, list) or len(declarations) > 32:
        return ["the list of components the model used is malformed"]
    problems = []
    for raw in declarations:
        try:
            if (not isinstance(raw, dict) or set(raw) != {"id", "features"}
                    or not isinstance(raw["id"], str) or not isinstance(raw["features"], list)
                    or len(raw["features"]) > MAX_FEATURES
                    or not all(isinstance(f, str) for f in raw["features"])):
                raise ComponentError("it is not a component declaration")
            component = use_component(resolver, raw["id"])
            for feature in raw["features"]:
                component.feature(feature)
        except Exception as exc:  # noqa: BLE001 - untrusted data may break anywhere
            problems.append(f"a component the model used could not be loaded: {str(exc)[:200]}")
    return problems


def restore_pockets(resolver: FitResolver, declarations: Any) -> list[str]:
    """Rebuild pockets from `Pocket.declaration()` data on `resolver`, as if a build had
    made them: each is made for this resolver's own reference of that name, with this
    resolver's clearance. The data is untrusted; only the names, the fit, the shape, the
    direction and the frame are read. Returns one sentence per pocket that could not be
    rebuilt."""
    from .cards.base import frame_from_json

    if not isinstance(declarations, list):
        return ["the declared pockets are not a list"]
    problems = []
    if len(declarations) > MAX_DECLARED_POCKETS:
        problems.append(f"{len(declarations)} pockets were declared; only the first "
                        f"{MAX_DECLARED_POCKETS} are verified")
    keys = {"pocket", "reference", "fit", "shape", "direction", "removable", "frame", "through",
            "spring_lip"}
    for index, raw in enumerate(declarations[:MAX_DECLARED_POCKETS]):
        label = f"declared pocket {index + 1}"
        try:
            if not isinstance(raw, dict) or set(raw) != keys:
                raise ReferenceProblem("it is not a pocket declaration")
            reference = resolver.references.get(raw["reference"]) if isinstance(
                raw["reference"], str) else None
            if reference is None:
                raise ReferenceProblem(
                    f"the request has no reference named {str(raw['reference'])[:40]!r}")
            direction = raw["direction"]
            if (not isinstance(direction, list) or len(direction) != 3
                    or not all(isinstance(c, (int, float)) and not isinstance(c, bool)
                               for c in direction)):
                raise ReferenceProblem("its direction is not three numbers")
            removable = raw["removable"]
            if not isinstance(removable, list) or len(removable) > 64:
                raise ReferenceProblem("its removable parts are malformed")
            if not isinstance(raw["through"], bool):
                raise ReferenceProblem("its through flag is not a flag")
            pocket = Pocket(reference, raw["fit"], ctx=resolver, shape=raw["shape"],
                            direction=direction, removable=removable, name=raw["pocket"])
            if raw["frame"] is not None:
                pocket.at = frame_from_json(raw["frame"])
            pocket.through = raw["through"]
            pocket.spring_lip = _restored_spring(raw["spring_lip"])
        except Exception as exc:  # noqa: BLE001 - untrusted data may break a pocket anywhere
            problems.append(f"{label} could not be rebuilt: {str(exc)[:200]}")
    return problems


def _restored_spring(raw: Any) -> dict | None:
    """A pocket's declared spring cuts, read as untrusted data: null, or the card's numbers
    and per slot four finite numbers. Where the slots really are is found on the solids."""
    if raw is None:
        return None

    def number(value: Any) -> bool:
        return (isinstance(value, (int, float)) and not isinstance(value, bool)
                and math.isfinite(value) and abs(value) <= MAX_SPRING_MM)

    keys = {"cuts", "cut_depth", "cut_width", "wall", "at"}
    if not isinstance(raw, dict) or set(raw) != keys:
        raise ReferenceProblem("its spring cuts are not a spring_lip declaration")
    cuts, at = raw["cuts"], raw["at"]
    if (not isinstance(cuts, int) or isinstance(cuts, bool) or not 2 <= cuts <= MAX_SPRING_CUTS
            or not isinstance(at, list) or len(at) != cuts
            or not all(isinstance(slot, list) and len(slot) == 4 and all(map(number, slot))
                       for slot in at)
            or not all(number(raw[key]) and raw[key] > 0
                       for key in ("cut_depth", "cut_width", "wall"))):
        raise ReferenceProblem("its spring cuts are malformed")
    return {"cuts": cuts, "cut_depth": float(raw["cut_depth"]),
            "cut_width": float(raw["cut_width"]), "wall": float(raw["wall"]),
            "at": [tuple(float(v) for v in slot) for slot in at]}


# --------------------------------------------------------------------------------------
# verification
# --------------------------------------------------------------------------------------


@dataclass
class PocketReport:
    """What the verification of one pocket found. `problems` make it fail, `cautions` make
    it a warning (nothing is proven wrong, but something is not proven)."""

    pocket: Pocket
    problems: list[str] = field(default_factory=list)
    cautions: list[str] = field(default_factory=list)
    data: dict = field(default_factory=dict)

    @property
    def ok(self) -> bool:
        return not self.problems

    @property
    def status(self) -> str:
        return "fail" if self.problems else ("warn" if self.cautions else "pass")

    @property
    def message(self) -> str:
        pocket = self.pocket
        what = f"The {pocket.fit} pocket '{pocket.name}' for '{pocket.reference.label}'"
        if self.problems:
            return f"{what} is not proven: " + "; ".join(self.problems) + "."
        target, drawn = pocket.clearance.target, pocket.offset
        if pocket.drawn_as != "stretch":
            said = (f"{what} targets {target:.2f} mm of printed clearance per side (drawn "
                    f"{drawn:.2f} mm larger per side plus {100 * pocket.shrink:.1f} % for "
                    "shrinkage, from the fit resolver)")
        else:
            said = (f"{what} is designed to print {-target:.2f} mm smaller per side (from "
                    "the fit resolver) and is nowhere tighter")
        # Put unresolved entry ahead of the offsets so it survives short check summaries.
        held = self.data.get("held") or {}
        if (self.data.get("clearance_proven") is True and self.data.get("path_clear") is False
                and not self.data.get("goes_on") and held.get("way") == "spring_cuts"
                and (held.get("bound") or {}).get("state") == "not_decided"):
            said = ("The seated part clears in CAD. Straight insertion is blocked. "
                    "Test the spring lip before printing the whole part. " + said)
        if self.data.get("path_clear"):
            said += f". In CAD the part goes in and out along {_direction_words(pocket.direction)}"
            if pocket.removable:
                said += f" once {', '.join(repr(p) for p in pocket.removable)} is off"
        if self.data.get("grip_coverage") is not None:
            said += f"; it holds {100 * self.data['grip_coverage']:.0f} % of the rim"
        if self.data.get("goes_on"):
            said += f"; the thing {self.data['goes_on']}"
        if self.cautions:
            said += ". But: " + "; ".join(self.cautions)
        return said + "."

    def to_json(self) -> dict:
        pocket = self.pocket
        return {
            "kind": "pocket", "pocket": pocket.name, "reference": pocket.reference.name,
            "reference_kind": pocket.reference.kind,
            "reference_provenance": pocket.reference.provenance,
            "fit_class": pocket.fit,
            **({"resolved_as": pocket.clearance.resolved_as}
               if pocket.clearance.resolved_as else {}),
            "shape": pocket.shape, "direction": list(pocket.direction),
            "removable": list(pocket.removable), "nominal": pocket.nominal,
            "expected": pocket.clearance.gap, "target": pocket.clearance.target,
            "offset": pocket.offset, "scale": pocket.scale,
            "envelope_tolerance": pocket.envelope_tolerance,
            "provenance": pocket.clearance.provenance,
            "offsets_provenance": pocket.clearance.offsets_provenance,
            "target_provenance": pocket.clearance.target_provenance,
            "problems": list(self.problems), "cautions": list(self.cautions), **self.data,
        }


def _direction_words(direction: tuple[float, float, float]) -> str:
    for name, axis in AXES.items():
        if axis == direction:
            return name.upper()
    return "(" + ", ".join(f"{c:.2f}" for c in direction) + ")"


def _shared(shape: Any, solid: Any) -> tuple[float, Any]:
    """(volume two shapes share, the shared solids or None)."""
    box_a, box_b = shape.bounding_box(), solid.bounding_box()
    if any(lo_a > hi_b + 1e-6 or lo_b > hi_a + 1e-6
           for lo_a, hi_a, lo_b, hi_b in zip(tuple(box_a.min), tuple(box_a.max),
                                              tuple(box_b.min), tuple(box_b.max), strict=True)):
        return 0.0, None
    # An incomplete boolean cannot certify that a room or release path is empty.
    from hotend_engine.checks.intersect import boolean_solids

    solids = boolean_solids(solid, shape, common=True)
    volumes = [float(s.volume) for s in solids]
    if any(not math.isfinite(v) or v < -OVERLAP_TOLERANCE_MM3 for v in volumes):
        raise ReferenceProblem("the intersection volume could not be measured")
    return math.fsum(max(0.0, v) for v in volumes), solids


def _depth_inside(points: np.ndarray, polygons: list[np.ndarray]) -> float:
    """How far the deepest of `points` lies inside the outline `polygons` (0 when none is
    inside): its distance to the outline's edge."""
    if not len(points):
        return 0.0
    deepest = 0.0
    for polygon in polygons:
        a, b = polygon, np.roll(polygon, -1, axis=0)
        edge = b - a
        length = (edge ** 2).sum(axis=1)
        relative = points[:, None, :] - a[None, :, :]
        t = np.clip((relative * edge).sum(axis=2) / np.where(length > 0, length, 1.0), 0.0, 1.0)
        distance = np.linalg.norm(relative - t[..., None] * edge[None], axis=2).min(axis=1)
        # Inside by the crossing rule.
        x, y = points[:, 0][:, None], points[:, 1][:, None]
        crosses = ((a[:, 1] > y) != (b[:, 1] > y)) & (
            x < (b[:, 0] - a[:, 0]) * (y - a[:, 1]) / np.where(
                b[:, 1] != a[:, 1], b[:, 1] - a[:, 1], 1.0) + a[:, 0])
        inside = crosses.sum(axis=1) % 2 == 1
        if inside.any():
            deepest = max(deepest, float(distance[inside].max()))
    return deepest


def _stations(polygons: list[np.ndarray], count: int) -> np.ndarray:
    """`count` points spread evenly along the outlines."""
    segments = np.concatenate([
        np.stack([polygon, np.roll(polygon, -1, axis=0)], axis=1) for polygon in polygons])
    lengths = np.linalg.norm(segments[:, 1] - segments[:, 0], axis=1)
    edges = np.concatenate([[0.0], np.cumsum(lengths)])
    marks = (np.arange(count) + 0.5) * edges[-1] / count
    index = np.clip(np.searchsorted(edges, marks, side="right") - 1, 0, len(segments) - 1)
    t = (marks - edges[index]) / np.where(lengths[index] > 0, lengths[index], 1.0)
    return segments[index, 0] + t[:, None] * (segments[index, 1] - segments[index, 0])


def _inside_any(points: np.ndarray, shapes: list[Any]) -> np.ndarray:
    """For every point: does it lie in the material of one of the shapes."""
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.gp import gp_Pnt
    from OCP.TopAbs import TopAbs_IN, TopAbs_ON

    inside = np.zeros(len(points), dtype=bool)
    for shape in shapes:
        for solid in shape.solids():
            box = solid.bounding_box()
            low, high = np.array(tuple(box.min)) - 1e-6, np.array(tuple(box.max)) + 1e-6
            near = ((points >= low) & (points <= high)).all(axis=1) & ~inside
            if not near.any():
                continue
            classifier = BRepClass3d_SolidClassifier(solid.wrapped)
            for index in np.flatnonzero(near):
                classifier.Perform(gp_Pnt(*(float(c) for c in points[index])), 1e-7)
                inside[index] = classifier.State() in (TopAbs_IN, TopAbs_ON)
    return inside


def _thing_tolerance(pocket: Pocket) -> float:
    """How much the thing itself may differ per side across the pocket's direction, from
    the tolerances its source states for its sizes (a bought component's envelope): half
    the largest. 0 for a reference object, whose file states none."""
    stated = pocket.reference.source.get("tolerance") if isinstance(
        pocket.reference.source, dict) else None
    if not isinstance(stated, dict):
        return 0.0
    names = ("width", "height", "depth")
    along = int(np.argmax(np.abs(np.array(pocket.direction))))
    across = [float(value) for path, value in stated.items()
              if path.rsplit(".", 1)[-1] in names
              and names.index(path.rsplit(".", 1)[-1]) != along
              and isinstance(value, (int, float))]
    return max(across) / 2.0 if across else 0.0


def _release_obstructions(pocket: Pocket, staying: list, reach: float, allowance: float) -> list:
    """Require a continuous open core beyond the seated device. Only the perimeter band
    covered by the bend estimate may flex. Intersect the actual parts, including the lip
    carrier, so a bridge or roof cannot hide between probes or inside a face."""
    local = pocket._frame
    far = local.z0 + (local.z1 - local.z0) * pocket.scale
    inner = _grown(local.base, -allowance - PROOF_TOLERANCE_MM)
    core = _prism([np.array(p) for p in inner.to_polygons()],
                  far + PROOF_TOLERANCE_MM, max(far, reach) + 1.0)
    probe = pocket.at * local.to_reference * core
    blocked = []
    for name, shape in staying:
        volume, _ = _shared(shape, probe)
        if volume > OVERLAP_TOLERANCE_MM3:
            blocked.append({"part": name, "volume": volume})
    return blocked


def _obstruction_reason(blocked: list) -> str:
    worst = max(blocked, key=lambda entry: entry["volume"])
    return (f"'{worst['part']}' blocks the opening beyond the flexible rim "
            f"({worst['volume']:.2f} mm3 in the way). Clear the opening above the device")


def verify_pocket(pocket: Pocket, parts: list[tuple[str, Any]]) -> PocketReport:
    """Prove one pocket on the built solids (`parts`: name and build123d shape of every
    part). See the module documentation for what is proven."""
    report = PocketReport(pocket)
    resolver, data = pocket.resolver, report.data
    spec = spec_of(pocket.clearance)
    facts = resolver.material
    robustness = resolver.robustness(pocket.clearance)
    data.update({"robustness": robustness, "material_flexible": facts.flexible,
                 "placed": pocket.at is not None})
    if spec.flexible_only and not facts.flexible:
        named = resolver.material_family or resolver.material_id or "this material"
        report.problems.append(
            f"a stretch fit needs a flexible material such as TPU, and {named} is rigid: the "
            "part would crack or never go over the thing. Print it in TPU, or give a rigid "
            "part room with the slide or loose class and hold the thing another way")
    if not resolver.was_issued(pocket.clearance):
        report.problems.append(
            "its clearance did not come from this build's fit resolver")
    if pocket.at is None:
        report.problems.append(
            "it was never placed: call cut(part, at) or place(at) so the fit can be checked")
        return report
    names = [name for name, _ in parts]
    unknown = [name for name in pocket.removable if name not in names]
    if unknown:
        report.problems.append(
            f"it names removable part(s) {', '.join(map(repr, unknown))} that the model "
            "does not have")
    frame, local = pocket.at, pocket._frame
    rotation, translation = _matrix_of(frame)
    to_local = local.rotation @ rotation.T  # model -> the pocket's local coordinates

    # 1. Nothing reaches into the room: the clearance holds all round.
    room = frame * pocket.room(inset=PROOF_TOLERANCE_MM, fitted=True)
    data["room"] = "fitted to the stated edge section" if pocket.fitted else "outline prism"
    intrusions = []
    for name, shape in parts:
        volume, _ = _shared(shape, room)
        if volume > OVERLAP_TOLERANCE_MM3:
            intrusions.append({"part": name, "volume": volume})
    data["intrusions"] = intrusions
    data["clearance_proven"] = not intrusions
    if intrusions:
        worst = max(intrusions, key=lambda entry: entry["volume"])
        if not spec.flexible_only:
            report.problems.append(
                f"'{worst['part']}' reaches {worst['volume']:.1f} mm3 into the room the thing "
                f"needs, so it has less than the {pocket.clearance.target:.2f} mm the "
                f"{pocket.fit} fit asks for")
        else:
            report.problems.append(
                f"'{worst['part']}' is {worst['volume']:.1f} mm3 tighter around the thing "
                f"than the {pocket.fit} fit allows")

    # How far the parts reach beyond the thing along the way out.
    reach = 0.0
    for _, shape in parts:
        box = shape.bounding_box()
        corners = np.array([[x, y, z] for x in (box.min.X, box.max.X)
                            for y in (box.min.Y, box.max.Y) for z in (box.min.Z, box.max.Z)])
        heights = (corners - translation) @ to_local.T
        reach = max(reach, float(heights[:, 2].max()))
    staying = [(name, shape) for name, shape in parts if name not in pocket.removable]

    if not spec.flexible_only:
        # 2. The way out is free: the room moved along the direction meets no part.
        # The whole room has to leave, not only its far end: a hull-shaped room is
        # widest low down, and a rim above it that is narrower than that traps the thing.
        way_out = max(reach - local.z0, 0.0) + 1.0
        path = frame * pocket.room(inset=PROOF_TOLERANCE_MM, sweep=way_out, fitted=True)
        blocked = []
        for name, shape in staying:
            volume, _ = _shared(shape, path)
            if volume > OVERLAP_TOLERANCE_MM3:
                blocked.append({"part": name, "volume": volume})
        data["blocked"] = blocked
        data["path_clear"] = not blocked
        trapped = [entry for entry in blocked
                   if entry["part"] not in {i["part"] for i in intrusions}]
        # The lip is read on every part, a removable frame's included: it holds while on.
        held = _verify_hold(pocket, report, parts, frame, facts) if pocket.fit == HOLD else None
        springs = _springs_on(held, trapped) if trapped and held is not None else None
        if trapped and held and held["way"] == "spring_cuts" and springs is None:
            # The bend may pass on its own while a different part blocks release.
            # Keep that bend state, but never credit the whole way out in USE.
            bound = held["bound"]
            other = [entry for entry in trapped if entry["part"] != bound.get("carrier")]
            if other and bound["state"] in ("passes", "not_decided"):
                data["release_obstructions"] = other
                bound.update(ok=False, said=None, reason=_obstruction_reason(other))
        if springs is not None:
            bound = held["bound"]
            obstructions = _release_obstructions(pocket, staying, reach, bound["y_drawn_mm"])
            data["release_obstructions"] = obstructions
            if obstructions:
                bound.update(ok=False, state="fails", said=None, reason=_obstruction_reason(obstructions))
                springs = None
        if springs == "passes":
            # A stiff lip on corner spring cuts whose bend passes at the tightest gap lets the
            # thing in; nothing else changes the trapped verdict.
            data["goes_on"] = held["bound"]["said"]
        elif springs == "not_decided":
            # The bend passes as drawn but not at the tightest gap this printer may print:
            # whether the thing goes in is not decided, which is no failure on a guess.
            report.cautions.append(held["bound"]["reason"])
        elif trapped:
            worst = max(trapped, key=lambda entry: entry["volume"])
            report.problems.append(
                f"the thing is trapped: '{worst['part']}' has {worst['volume']:.1f} mm3 of "
                f"material in its way out along {_direction_words(pocket.direction)} (an "
                "undercut or a rim narrower than the thing). Open the pocket along that "
                "direction, or name a part that is taken off first in `removable`")
            if held is not None:
                report.cautions += _hold_cautions(pocket, held, resolver)
    else:
        _verify_stretch(pocket, report, staying, frame, reach, facts)
        if pocket.fit == HOLD:
            _verify_hold(pocket, report, parts, frame, facts)

    if not robustness["ok"]:
        (report.problems if robustness["offsets_provenance"] == "calibrated"
         and pocket.clearance.target_provenance != "guessed" else report.cautions).append(
            f"across this printer's spread the fit is not sure ({robustness['reason']}); "
            "print the pocket's gauge before the product")
    elif pocket.clearance.provenance == "guessed" and pocket.drawn_as == "stretch":
        report.cautions.append(
            "the stretch fit's interference is a guess until its gauge (a 5 mm band of the "
            "rim) has been printed and tried on the thing")
    allowed = _thing_tolerance(pocket)
    if allowed > 0:
        # The thing itself varies: its maker's tolerance, per side, widens the spread.
        low, high = robustness["window"]
        printed = robustness["printed"].values()
        tightest, loosest = min(printed) - allowed, max(printed) + allowed
        outside = ((low is not None and tightest < low - 1e-9)
                   or (high is not None and loosest > high + 1e-9))
        data["thing_tolerance"] = {"per_side": allowed, "printed": [tightest, loosest],
                                   "window": [low, high], "ok": not outside}
        if outside:
            report.cautions.append(
                f"the maker allows '{pocket.reference.label}' itself {allowed:.2f} mm either "
                f"way per side; with that the printed gap runs from {tightest:+.2f} to "
                f"{loosest:+.2f} mm per side, which leaves the {pocket.fit} fit's window on "
                "a thing at the end of its tolerance: try the gauge on the real thing")
    if pocket.reference.provenance not in ("measured", "standard", "verified"):
        report.cautions.append(
            f"the size of '{pocket.reference.label}' is {pocket.reference.provenance}, not "
            "measured")
    return report


def _outline_stations(polygons: list[np.ndarray], count: int) -> tuple[np.ndarray, np.ndarray]:
    """`count` points spread evenly along counter-clockwise outlines, and at each the unit
    normal pointing out of the outline."""
    segments = np.concatenate([
        np.stack([polygon, np.roll(polygon, -1, axis=0)], axis=1) for polygon in polygons])
    vectors = segments[:, 1] - segments[:, 0]
    lengths = np.linalg.norm(vectors, axis=1)
    keep = lengths > 1e-12
    segments, vectors, lengths = segments[keep], vectors[keep], lengths[keep]
    edges = np.concatenate([[0.0], np.cumsum(lengths)])
    marks = (np.arange(count) + 0.5) * edges[-1] / count
    index = np.clip(np.searchsorted(edges, marks, side="right") - 1, 0, len(segments) - 1)
    t = (marks - edges[index]) / lengths[index]
    points = segments[index, 0] + t[:, None] * vectors[index]
    normals = np.column_stack([vectors[index, 1], -vectors[index, 0]]) / lengths[index][:, None]
    return points, normals


def _band(point: Any, normal: Any, bounds: tuple[float, float, float, float]) -> str:
    """The band of the rim a point of the outline belongs to: a corner (`+x+y` ...) when it
    lies in the outer part of the outline's extent along both axes (HOLD_CORNER_SHARE),
    otherwise the side (`+x` ...) its outward normal faces most."""
    x0, y0, x1, y1 = bounds
    u = (point[0] - (x0 + x1) / 2) / max((x1 - x0) / 2, 1e-9)
    v = (point[1] - (y0 + y1) / 2) / max((y1 - y0) / 2, 1e-9)
    if abs(u) >= HOLD_CORNER_SHARE and abs(v) >= HOLD_CORNER_SHARE:
        return f"{'+' if u > 0 else '-'}x{'+' if v > 0 else '-'}y"
    if abs(normal[0]) >= abs(normal[1]):
        return "+x" if normal[0] > 0 else "-x"
    return "+y" if normal[1] > 0 else "-y"


def _local_solids(parts: list, to_local: np.ndarray, translation: np.ndarray) -> list:
    """The parts as (name, manifold3d.Manifold) in the pocket's own frame, meshed
    finely (HOLD_MESH) with the vertices OCCT doubles along face edges welded."""
    import manifold3d

    solids = []
    for name, shape in parts:
        for solid in shape.solids():
            vertices, triangles = solid.tessellate(*HOLD_MESH)
            points = np.array([tuple(v) for v in vertices], dtype=np.float64)
            corners = np.array(triangles, dtype=np.int64).reshape(-1, 3)
            span = float(np.ptp(points, axis=0).max()) or 1.0
            keys = np.round(points / (span * 1e-9)).astype(np.int64)
            unique, inverse = np.unique(keys, axis=0, return_inverse=True)
            welded = np.zeros((len(unique), 3))
            welded[inverse.ravel()] = points
            tri = inverse.ravel()[corners]
            tri = tri[(tri[:, 0] != tri[:, 1]) & (tri[:, 1] != tri[:, 2]) & (tri[:, 0] != tri[:, 2])]
            local = (welded - translation) @ to_local.T
            candidate = manifold3d.Manifold(manifold3d.Mesh64(
                vert_properties=np.ascontiguousarray(local, dtype=np.float64),
                tri_verts=np.ascontiguousarray(tri, dtype=np.uint64)))
            if candidate.status() != manifold3d.Error.NoError or candidate.is_empty():
                raise ReferenceProblem(f"'{name}' could not be meshed for the held check")
            solids.append((name, candidate))
    return solids


def _run(solids: list, origin: np.ndarray, direction: np.ndarray) -> tuple[float, str | None]:
    """The length of the run of material that starts at `origin` along `direction` (0 in
    air), and the part it is in: rays on the meshes of `_local_solids`."""
    start = origin - direction * HOLD_EPS_MM
    end = origin + direction * 1000.0
    best, owner = 0.0, None
    for name, solid in solids:
        hits = [(float(np.dot(np.asarray(hit.position) - start, direction)),
                 float(np.dot(np.asarray(hit.normal), direction)))
                for hit in solid.ray_cast(tuple(map(float, start)), tuple(map(float, end)))]
        hits.sort()
        if not hits:
            continue
        run = None
        if hits[0][1] > 1e-9:  # the first face is left: the start is in the material
            run = hits[0][0]
        elif hits[0][0] <= 2 * HOLD_EPS_MM:  # material starts at the outline
            run = next((d for d, facing in hits[1:] if facing > 1e-9), None)
        if run is not None and run - HOLD_EPS_MM > best:
            best, owner = run - HOLD_EPS_MM, name
    return min(best, HOLD_PROBE_MM), owner


def _first_material(solids: list, origin: np.ndarray, direction: np.ndarray) -> tuple[float, float, str] | None:
    """Where a ray from `origin` (in air) first enters material and leaves it again:
    (distance in, distance out, part), or None when it meets none."""
    found = None
    for name, solid in solids:
        hits = sorted(
            (float(np.dot(np.asarray(hit.position) - origin, direction)),
             float(np.dot(np.asarray(hit.normal), direction)))
            for hit in solid.ray_cast(tuple(map(float, origin)),
                                      tuple(map(float, origin + direction * 1000.0))))
        entry = next(((i, d) for i, (d, facing) in enumerate(hits) if facing < -1e-9), None)
        if entry is None:
            continue
        out = next((d for d, facing in hits[entry[0] + 1:] if facing > 1e-9), entry[1])
        if found is None or entry[1] < found[0]:
            found = (entry[1], out, name)
    return found


def _hold_words(held_by: str | None, bands: list[str]) -> str:
    """How a lip holds, in the words of the contract row: two opposite sides, all four corners,
    or neither."""
    if held_by == "opposite_sides":
        return f"two opposite sides ({bands[0]} and {bands[1]})"
    if held_by == "corners":
        return "all four corners"
    return "neither two opposite sides nor all four corners"


def _held_by(holds: dict[str, bool], corners_count: bool) -> tuple[str | None, list[str]]:
    for a, b in HOLD_PAIRS:
        if holds[a] and holds[b]:
            return "opposite_sides", [a, b]
    if corners_count and all(holds[band] for band in HOLD_CORNERS):
        return "corners", list(HOLD_CORNERS)
    return None, []


def _verify_hold(pocket: Pocket, report: PocketReport, parts: list, frame: Any,
                 facts: Any) -> dict:
    """The held check of a `hold` fit, per band of the rim (docs/PROTOCOL.md section 4.6):
    how far the lip reaches over the thing at each of GRIP_STATIONS stations, what of it is
    left past the loosest printed gap, where a side's lip ends on the rounded part of the
    thing's edge (`_edge_rounding`, a fact reported, not taken from the reach), which bands
    hold (a side by its share and its longest gap, a corner by its share), whether
    the thing is held (two opposite sides, or all four corners), the openings at guessed
    positions on a side where the lip does not reach (`_guessed_openings`), whether its
    outline is verified, and the bound that lets the thing in. Stored as `held` in the
    pocket's data and returned."""
    from .materials import (
        HOLD_MARGIN_PROVENANCE,
        HOLD_MIN_SHARE,
        HOLD_MIN_SHARE_PROVENANCE,
        HOLD_SIDE_GAP,
        HOLD_SIDE_PROVENANCE,
        HOLD_SIDE_SHARE,
        hold_margin,
    )

    local, data = pocket._frame, report.data
    rotation, translation = _matrix_of(frame)
    to_local = local.rotation @ rotation.T
    polygons = [p for p in (np.array(q) for q in local.base.to_polygons())
                if len(p) >= 3 and _signed_area(p) > 0]
    stations, normals = _outline_stations(polygons, GRIP_STATIONS)
    bands = [_band(s, n, local.bounds) for s, n in zip(stations, normals, strict=True)]
    solids = _local_solids(parts, to_local, translation)
    reach = np.zeros(len(stations))
    for height in HOLD_HEIGHTS_MM:
        z = local.z1 + height
        for index, (point, normal) in enumerate(zip(stations, normals, strict=True)):
            run, _ = _run(solids, np.array([point[0], point[1], z]),
                          np.array([-normal[0], -normal[1], 0.0]))
            reach[index] = max(reach[index], run)
    printed = data["robustness"]["printed"].values()
    drawn, tight, loose = pocket.clearance.gap, min(printed), max(printed)
    margin = hold_margin(facts.flexible)
    rounding, rounding_from = _edge_rounding(pocket)
    overlap = reach + drawn - 2.0 * loose
    spring = pocket.spring_lip
    cut = not facts.flexible and spring is not None
    engaged, touching_at = overlap >= margin - 1e-9, overlap > 1e-6
    named = _guessed_openings(pocket, stations, bands, overlap, margin)
    spacing = sum(float(np.linalg.norm(np.roll(p, -1, axis=0) - p, axis=1).sum())
                  for p in polygons) / len(stations)
    rows, holds, touches = [], {}, {}
    for band in HOLD_BANDS:
        mine = np.array([b == band for b in bands])
        count = int(mine.sum())
        share = float(engaged[mine].mean()) if count else 0.0
        touching = float(touching_at[mine].mean()) if count else 0.0
        gap = None
        if band in HOLD_SIDES:
            order = _side_order(band, [int(i) for i in np.flatnonzero(mine)], stations)
            gap = _longest_gap([bool(engaged[i]) for i in order])
            holds[band] = (count > 0 and share >= HOLD_SIDE_SHARE - 1e-12
                           and gap <= HOLD_SIDE_GAP + 1e-12)
            touches[band] = (count > 0 and touching >= HOLD_SIDE_SHARE - 1e-12
                             and _longest_gap([bool(touching_at[i]) for i in order])
                             <= HOLD_SIDE_GAP + 1e-12)
        else:
            holds[band] = count > 0 and share >= HOLD_MIN_SHARE - 1e-12
            touches[band] = count > 0 and touching >= HOLD_MIN_SHARE - 1e-12
        rows.append({
            "band": band, "kind": "side" if band in HOLD_SIDES else "corner",
            "stations": count, "share": share,
            "longest_gap_share": gap,
            "longest_gap_mm": None if gap is None else gap * count * spacing,
            "openings_guessed": named.get(band, []),
            # The lip ends on the rounded part of a stated edge: it bears on a slope.
            "ends_on_rounding": bool(band in HOLD_SIDES and count and rounding_from == "stated"
                                     and float(reach[mine].max()) < rounding - 1e-9),
            "reach_min_mm": float(reach[mine].min()) if count else 0.0,
            "reach_max_mm": float(reach[mine].max()) if count else 0.0,
            "overlap_loose_mm": float(overlap[mine].max()) if count else None,
            "holds": holds[band]})
    held_by, held_bands = _held_by(holds, corners_count=not cut)
    touched_by, touched_bands = _held_by(touches, corners_count=not cut)
    outline = ("verified" if pocket.reference.provenance in ("measured", "standard", "verified")
               else "guessed")
    if outline == "guessed":
        verdict = "guessed_outline"
    elif held_by:
        verdict = "held"
    elif touched_by:
        verdict = "short"
    else:
        verdict = "not_held"
    way = ("stretch" if facts.flexible else "spring_cuts" if spring is not None
           else "split_frame" if pocket.removable else "none")
    family = facts.family or pocket.resolver.material_family or "this material"
    held = {
        "family": family, "flexible": facts.flexible, "way": way,
        "margin_mm": margin, "margin_provenance": HOLD_MARGIN_PROVENANCE,
        "min_share": HOLD_MIN_SHARE, "min_share_provenance": HOLD_MIN_SHARE_PROVENANCE,
        "side_share": HOLD_SIDE_SHARE, "side_gap": HOLD_SIDE_GAP,
        "side_provenance": HOLD_SIDE_PROVENANCE,
        "corner_share": HOLD_CORNER_SHARE,
        "edge": {"rounding_mm": rounding, "from": rounding_from},
        "gap_drawn_mm": drawn, "gap_tight_mm": tight, "gap_loose_mm": loose,
        "probe": {"heights_mm": list(HOLD_HEIGHTS_MM), "reach_cap_mm": HOLD_PROBE_MM,
                  "stations": len(stations)},
        "bands": rows, "held_by": held_by, "held_bands": held_bands,
        "held_words": _hold_words(held_by, held_bands),
        "touching_bands": touched_bands, "outline": outline, "verdict": verdict,
        # On the sides: a ray from a corner station can run along the next side's lip.
        "reach_max_mm": max((float(r) for r, b in zip(reach, bands, strict=True)
                             if b in HOLD_SIDES), default=0.0),
        "bound": None,
    }
    if facts.flexible:
        strain, limit = data.get("stretch_strain"), data.get("stretch_limit")
        ok = None if strain is None or limit is None else strain <= limit
        held["bound"] = {"kind": "stretch", "strain": strain, "limit": limit,
                         "ok": False if data.get("release_obstructions") else ok}
    elif spring is not None:
        held["bound"] = _spring_bound(pocket, spring, stations, normals, bands, reach,
                                      (drawn, tight), solids, family)
    data["held"] = held
    return held


def _edge_rounding(pocket: Pocket) -> tuple[float, str]:
    """How far in from its outline the thing's far end is rounded (mm), and where that comes
    from: `stated` (the section of the edge a component's maker or a declared thing states,
    read along the pocket's direction), `square` (a component or declared thing whose edges
    are stated square), `unknown` (a declared thing whose rounding was not given, or a
    stated section that is not read along this direction) or `mesh` (a reference file:
    Hotend does not read the rounding off a mesh). Only a stated rounding is reported against
    the reach: a lip that ends on it bears on a slope (docs/PROTOCOL.md section 4.6); the
    others say nothing and guess none."""
    reference, local = pocket.reference, pocket._frame
    if reference.has_profile(local.direction):
        profile = reference._profiles[local.direction]
        widest = min(d for d, _ in profile)
        return max(profile[-1][0] - widest, 0.0) * pocket.scale, "stated"
    source = reference.source if isinstance(reference.source, dict) else {}
    edge = source.get("edge")
    if (isinstance(edge, dict) and edge.get("radius") is None) or reference._profiles:
        return 0.0, "unknown"
    if isinstance(edge, dict) or "component" in source:
        return 0.0, "square"
    return 0.0, "mesh"


def _longest_gap(engaged: list[bool]) -> float:
    """The longest run of stations that do not count, as a share of a side's stations in
    their order along it; a run at either end counts from the end. 1 for no stations."""
    if not engaged:
        return 1.0
    longest = run = 0
    for flag in engaged:
        run = 0 if flag else run + 1
        longest = max(longest, run)
    return longest / len(engaged)


# An opening breaks the lip where the overlap at its station is at least this much below the
# side's median overlap (mm): a dip in the lip, not a lip that is short all along the side.
OPENING_DIP_MM = 0.05


def _guessed_openings(pocket: Pocket, stations: np.ndarray, bands: list[str],
                      overlap: np.ndarray, margin: float) -> dict[str, list[str]]:
    """The features of the pocket's component that the build used, whose own numbers are not
    verified (an opening cut where a guessed position puts it), and that lie on a side of the
    rim where the lip does not count at the nearest station because it dips there (its
    overlap OPENING_DIP_MM or more below the side's median), by side band."""
    from .components import FACES

    reference, local = pocket.reference, pocket._frame
    components = getattr(pocket.resolver, "components", None) or {}
    component = next((c for c in components.values()
                      if c.reference is reference or c.id == reference.name), None)
    if component is None:
        return {}
    found: dict[str, list[str]] = {}
    for feature_id in sorted(component.used_features):
        feature = component.features.get(feature_id)
        if feature is None or feature.face not in FACES or not feature.unverified():
            continue
        axis, sign = FACES[feature.face]
        normal = np.zeros(3)
        normal[axis] = sign
        if abs(float((local.rotation @ normal)[2])) > 0.5:
            continue  # on the far end or the floor: no side of the rim
        point = (local.rotation @ np.array(feature.center, dtype=np.float64))[:2]
        index = int(np.argmin(np.linalg.norm(stations - point, axis=1)))
        band = bands[index]
        if band not in HOLD_SIDES or overlap[index] >= margin - 1e-9:
            continue
        side = np.array([overlap[i] for i, b in enumerate(bands) if b == band])
        if overlap[index] <= float(np.median(side)) - OPENING_DIP_MM:
            found.setdefault(band, []).append(feature_id)
    return found


def _slot_bottom(solids: list, origin: np.ndarray, start: float, floor: float) -> tuple[float, str | None]:
    """The height of the first material below `origin` (x, y) on a ray from `start` straight
    down, and the part it is in; `floor` when the ray meets none."""
    found = _first_material(solids, np.array([origin[0], origin[1], start]),
                            np.array([0.0, 0.0, -1.0]))
    return (floor, None) if found is None else (start - found[0], found[2])


def _side_order(band: str, indices: list[int], stations: np.ndarray) -> list[int]:
    """The stations of a side band in their order along the side."""
    axis = 1 if band in ("+x", "-x") else 0
    return sorted(indices, key=lambda i: float(stations[i][axis]))


def _spring_bound(pocket: Pocket, spring: dict, stations: np.ndarray, normals: np.ndarray,
                  bands: list[str], reach: np.ndarray, gaps: tuple[float, float],
                  solids: list, family: str) -> dict:
    """Whether the spring cuts let the thing in. Every declared slot must lie in a corner band
    and every arm between two slots be one side. Probe the three stations across the thicker
    of measured and declared walls and intersect the slot volume on the meshed solids.
    Its bottom is the highest material found (a groove in the middle of the wall, or a slot
    cut through only part of it, is no cut); a slot whose bottom is not below the thing's far end is not
    cut. The arm bends from its root, the higher of the highest slot bottom and the pocket's
    floor, up to the lip underside, the thing's far end: L = z_lip - z_root. Its wall t is
    the thickest reading at three stations along each arm and three heights between root and
    lip, or the declared wall when that is thicker; an arm whose wall no ray finds leaves the
    bend unknown, as does lip left over a corner band. The bend 1.5 t y / L^2 is read with y
    the lip's reach at the tightest printed gap (passes), else as drawn (not decided), against
    the family's snap strain (guessed); failing as drawn, it fails."""
    import manifold3d

    from .cards.rules import thinnest_wall
    from .cards.spring_lip import DEFAULT_CUTS, SpringLip
    from .materials import SNAP_STRAIN_PROVENANCE, snap_strain

    local, resolver = pocket._frame, pocket.resolver
    drawn, tight = gaps
    slots = [tuple(slot) for slot in spring["at"]]
    # Rebuild the card layout from the verifier's own outline. Outlying points aimed
    # into air used to read as full-depth slots. A declaration cannot choose the probes.
    expected = SpringLip._layout(pocket, DEFAULT_CUTS)
    layout_ok = len(slots) == DEFAULT_CUTS and all(
        any(math.dist(slot[:2], target[:2]) <= PROOF_TOLERANCE_MM
            and math.dist(slot[2:], target[2:]) <= HOLD_TOLERANCE_MM for slot in slots)
        for target in expected)
    if layout_ok:
        slots = expected
    slot_bands = [_band(slot[:2], slot[2:], local.bounds) for slot in slots]
    nearest = [int(np.argmin(np.linalg.norm(stations - np.array(slot[:2]), axis=1)))
               for slot in slots]
    order = sorted(range(len(slots)), key=lambda k: nearest[k])
    arms: list[str | None] = []
    count = len(stations)
    for k, here in enumerate(order):
        start, stop = nearest[here], nearest[order[(k + 1) % len(order)]]
        between = [(start + step) % count for step in range(1, (stop - start) % count or count)]
        sides = {bands[i] for i in between} - set(HOLD_CORNERS)
        arms.append(sides.pop() if len(sides) == 1 else None)
    at_corners = (len(slots) >= 2 and all(band in HOLD_CORNERS for band in slot_bands)
                  and all(arm is not None for arm in arms))
    boxes = [solid.bounding_box() for _, solid in solids]
    start = max(box[5] for box in boxes) + 1.0  # where the rays down begin, above everything
    floor = min(box[2] for box in boxes) - 1.0
    z_lip = local.z1

    def probe_slots(span: float) -> tuple[list, list, list]:
        """Probe across both the slot width and wall thickness. Require both shoulders
        to reach the lip so that rays into empty space cannot prove a cut."""
        bottoms, rims, met = [], [], []
        for u, v, du, dv in slots:
            point, out = np.array([u, v]), np.array([du, dv])
            highest = floor
            tangent = np.array([-dv, du])
            for share in SLOT_PROBE_SHARES:
                probe = point + out * (pocket.offset + span * share)
                bottom, _ = _slot_bottom(solids, probe, start, floor)
                highest = max(highest, bottom)
            # A thin web between rays can still join the two sides. Intersect the
            # slot above the measured bottom, inset just enough to allow contact.
            width = spring["cut_width"] - 2 * PROOF_TOLERANCE_MM
            base = highest + PROOF_TOLERANCE_MM
            if layout_ok and width > 0 and base < z_lip:
                slot = manifold3d.Manifold.cube((span, width, start - base))
                slot = slot.translate((pocket.offset, -width / 2, base))
                slot = slot.rotate((0, 0, math.degrees(math.atan2(dv, du)))).translate((u, v, 0))
                for _, solid in solids:
                    hit = solid ^ slot
                    if hit.status() != manifold3d.Error.NoError or not math.isfinite(hit.volume()):
                        raise ReferenceProblem("the spring cut could not be measured")
                    if hit.volume() > OVERLAP_TOLERANCE_MM3:
                        highest = max(highest, hit.bounding_box()[5])
            bottoms.append(highest)
            # The rim beside the slot, for its depth as cut from there.
            middle = point + out * (pocket.offset + span / 2)
            along = tangent * (spring["cut_width"] / 2 + 0.5)
            beside = [_slot_bottom(solids, middle + sign * along, start, floor) for sign in (1, -1)]
            met.extend(part for _, part in beside if part is not None)
            levels = [z for z, _ in beside]
            rims.append(max(levels) if min(levels) >= z_lip - GRIP_PROBE_MM else None)
        return bottoms, rims, met

    def measure_walls(z_root: float, arm_mm: float) -> tuple[list, list, list]:
        """The wall readings along and up each arm, the arms no ray found, and the parts met."""
        walls, unmeasured, met = [], [], []
        for arm in sorted({arm for arm in arms if arm is not None}):
            mine = _side_order(arm, [i for i, band in enumerate(bands) if band == arm], stations)
            found_here = []
            for share in WALL_STATIONS:
                i = mine[round(share * (len(mine) - 1))]
                point, normal = stations[i], normals[i]
                for level in WALL_LEVELS:
                    origin = np.array([point[0] - normal[0] * HOLD_PROBE_MM,
                                       point[1] - normal[1] * HOLD_PROBE_MM,
                                       z_root + level * arm_mm])
                    found = _first_material(solids, origin, np.array([normal[0], normal[1], 0.0]))
                    if found is not None:
                        found_here.append(found[1] - found[0])
                        met.append(found[2])
            walls += found_here
            if not found_here:
                unmeasured.append(arm)
        return walls, unmeasured, met

    # The slots are probed across the declared wall, then again across the measured one when
    # that is thicker: a slot that does not open the whole wall is no cut.
    span = spring["wall"]
    while True:
        bottoms, rims, carriers = probe_slots(span)
        slot_root = max(bottoms) if bottoms else floor
        z_root = max(slot_root, local.z0)
        root_by = "slot" if slot_root >= local.z0 else "floor"
        arm_mm = z_lip - z_root
        walls, unmeasured, wall_parts = measure_walls(z_root, arm_mm)
        wall_measured = max(walls) if walls else 0.0
        if wall_measured > span + SLOT_SPAN_TOLERANCE_MM and span == spring["wall"]:
            span = wall_measured
            continue
        break
    carriers += wall_parts
    uncut = [k for k, bottom in enumerate(bottoms) if not bottom < z_lip - GRIP_PROBE_MM]
    wall = max(wall_measured, spring["wall"])
    sides = [i for i, band in enumerate(bands) if band in HOLD_SIDES]
    corners = [i for i, band in enumerate(bands) if band in HOLD_CORNERS]
    y_tight = max(0.0, float((reach[sides] + drawn - tight).max())) if sides else 0.0
    y_drawn = max(0.0, float(reach[sides].max())) if sides else 0.0
    # Lip left over a corner at the tightest gap: where a lip starts at the outline there.
    corner_lip = any(reach[i] > HOLD_TOLERANCE_MM and reach[i] + drawn - tight > HOLD_TOLERANCE_MM
                     for i in corners)
    limit = snap_strain({"id": resolver.material_id, "family": resolver.material_family})
    carrier = carriers[0] if len(set(carriers)) == 1 else None
    computable = arm_mm > GRIP_PROBE_MM
    strain = 1.5 * wall * y_tight / arm_mm ** 2 if computable else None
    strain_drawn = 1.5 * wall * y_drawn / arm_mm ** 2 if computable else None
    bound = {
        "kind": "spring_cuts", "slots": [
            {"at": [slot[0], slot[1]], "band": band, "bottom_mm": bottom,
             "cut_depth_measured_mm": None if rim is None else rim - bottom}
            for slot, band, bottom, rim in zip(slots, slot_bands, bottoms, rims, strict=True)],
        "arms": arms, "at_corners": at_corners, "uncut_slots": len(uncut),
        "z_lip_mm": z_lip, "z_root_mm": z_root, "root_by": root_by, "arm_mm": arm_mm,
        "y_tight_mm": y_tight, "y_drawn_mm": y_drawn, "corner_lip": corner_lip,
        "wall_mm": wall, "wall_measured_mm": wall_measured, "wall_declared_mm": spring["wall"],
        "wall_unmeasured": unmeasured, "slot_span_mm": span,
        "cut_depth_declared_mm": spring["cut_depth"],
        "strain": strain, "strain_drawn": strain_drawn, "limit": limit,
        "limit_provenance": SNAP_STRAIN_PROVENANCE, "carrier": carrier,
        "state": None, "ok": None, "reason": None, "said": None,
    }
    if uncut:
        bound["ok"] = False
        bound["reason"] = (f"spring_lip declares {len(slots)} cuts but {len(uncut)} of them are "
                           f"not in {carrier or 'the part'}; cut them with apply_a")
    elif not at_corners:
        bound["reason"] = NOT_AT_CORNERS
    elif not layout_ok or spring["cut_width"] < thinnest_wall(resolver) - 1e-9:
        bound["ok"] = False
        bound["reason"] = "spring_lip needs four printable slots at the measured corners"
    elif not computable:
        bound["reason"] = ("the spring cuts end no lower than the lip, so Hotend cannot work out "
                           "the bend")
    elif unmeasured:
        bound["reason"] = WALL_NOT_MEASURED
    elif None in rims or carrier is None:
        bound["ok"] = False
        bound["reason"] = "spring_lip needs a wall on both sides of each slot on the same part"
    elif limit is None:
        bound["reason"] = (f"{family} has no spring strain Hotend knows, so its lip cannot "
                           "spring: split the frame (a part named in removable) or print in TPU.")
    elif corner_lip:
        bound["reason"] = CORNER_LIP
    elif strain <= limit + 1e-12:
        bound["state"], bound["ok"] = "passes", True
        bound["said"] = (f"goes on by the spring cuts: {100 * strain:.1f} % bend at the "
                         f"tightest gap, under {100 * limit:g} % for {family} (a guess)")
    elif strain_drawn <= limit + 1e-12:
        bound["state"] = "not_decided"
        bound["reason"] = (f"Whether the thing goes in is not decided: the spring cuts bend "
                           f"{100 * strain_drawn:.1f} % as drawn and {100 * strain:.1f} % at the "
                           f"tightest gap this printer may print; {family} is taken to allow "
                           f"{100 * limit:g} % (a guess). Print the lip test piece or calibrate "
                           "the printer")
    else:
        bound["state"], bound["ok"] = "fails", False
        # Cutting deeper helps only while the slots end above the pocket's floor.
        advice = ("The arm already reaches the pocket's floor: make the lip shallower or the "
                  "wall thinner" if root_by == "floor" else
                  f"Cut deeper than {arm_mm:.1f} mm below the lip, make the lip shallower or "
                  "the wall thinner")
        bound["reason"] = (f"the spring cuts bend {100 * strain:.1f} % at the tightest gap; "
                           f"{family} is taken to allow {100 * limit:g} % (a guess). {advice}")
    return bound


def _springs_on(held: dict, trapped: list[dict]) -> str | None:
    """How spring cuts change a trapped verdict: "passes" lets the thing in, "not_decided"
    turns the failure into a caution, None leaves it. Only for a stiff hold whose cuts are all
    at the corners and all found cut, with no lip left over a corner, whose bend was worked
    out, and only when every part in the way is the part that carries the cuts."""
    bound = held.get("bound") or {}
    if (not held["flexible"] and held["way"] == "spring_cuts"
            and bound.get("kind") == "spring_cuts" and bound.get("at_corners") is True
            and bound.get("uncut_slots") == 0 and bound.get("corner_lip") is False
            and bound.get("carrier") is not None
            and all(entry["part"] == bound["carrier"] for entry in trapped)
            and bound.get("state") in ("passes", "not_decided")):
        return bound["state"]
    return None


def _hold_cautions(pocket: Pocket, held: dict, resolver: FitResolver) -> list[str]:
    """What a trapped stiff hold adds as cautions beside the unchanged trapped problem: why
    its spring cuts did not let the thing in, or, with neither cuts nor a frame, what would."""
    from .materials import snap_strain

    bound = held.get("bound") or {}
    if bound.get("kind") == "spring_cuts":
        return [bound["reason"]] if bound.get("reason") else []
    if held["way"] != "none":
        return []
    if snap_strain({"id": resolver.material_id, "family": resolver.material_family}) is None:
        return [(f"{held['family']} has no spring strain Hotend knows, so its lip cannot "
                 "spring: split the frame (a part named in removable) or print in TPU.")]
    return [(f"A stiff lip that reaches {held['reach_max_mm']:.2f} mm would crack or never go "
             "on; add spring cuts, split the frame, or print in TPU.")]


def _verify_stretch(pocket: Pocket, report: PocketReport, staying: list, frame: Any,
                    reach: float, facts: Any) -> None:
    """The two things a stretch fit adds: it holds the rim, and its lip can be passed."""
    local, data = pocket._frame, report.data
    reference = pocket.reference
    to_model_rotation, to_model_translation = _matrix_of(frame * local.to_reference)

    def to_model(points: np.ndarray) -> np.ndarray:
        return points @ to_model_rotation.T + to_model_translation

    # Holding: material starts within GRIP_PROBE_MM of the drawn wall, around the rim.
    probe = reference._lateral(local, pocket.shape, pocket.offset + GRIP_PROBE_MM, pocket.scale)
    stations = _stations([np.array(p) for p in probe.to_polygons()], GRIP_STATIONS)
    height = (local.z1 - local.z0) * pocket.scale
    held = np.zeros(len(stations), dtype=bool)
    shapes = [shape for _, shape in staying]
    for level in GRIP_LEVELS:
        points = np.column_stack([stations, np.full(len(stations), local.z0 + level * height)])
        held |= _inside_any(to_model(points), shapes)
    coverage = float(held.mean())
    data["grip_coverage"] = coverage
    if coverage < MIN_GRIP_COVERAGE:
        report.problems.append(
            f"it holds only {100 * coverage:.0f} % of the thing's rim (walls where the fit "
            f"put them); under {100 * MIN_GRIP_COVERAGE:.0f} % a shell does not grip. Keep "
            "the walls the pocket cut, or close some openings")

    # Passing the lip: what stands in the thing's way beyond its far end must stretch.
    outline = [np.array(p) for p in local.base.to_polygons()]
    beyond = frame * local.to_reference * _prism(
        [np.array(p) for p in _grown(local.base, -PROOF_TOLERANCE_MM).to_polygons()],
        local.z0 + height + PROOF_TOLERANCE_MM, max(reach, local.z0 + height) + 1.0)
    back_rotation = to_model_rotation.T
    depth, volume = 0.0, 0.0
    for _, shape in staying:
        shared, solids = _shared(shape, beyond)
        if shared <= OVERLAP_TOLERANCE_MM3:
            continue
        volume += shared
        samples = []
        for solid in solids:
            samples += [tuple(v) for v in solid.vertices()]
            samples += [tuple(edge.position_at(u)) for edge in solid.edges()
                        for u in (0.25, 0.5, 0.75)]
        points = (np.array(samples) - to_model_translation) @ back_rotation.T
        depth = max(depth, _depth_inside(points[:, :2], outline))
    x0, y0, x1, y1 = local.bounds
    strain = 2.0 * depth / min(x1 - x0, y1 - y0)
    limit = facts.stretch_strain
    data.update({"lip_depth": depth, "lip_volume": volume, "stretch_strain": strain,
                 "stretch_limit": limit, "path_clear": None})
    if limit is not None and strain <= limit:
        # Edge samples alone can read a sealed lid as a shallow lip. Independently
        # check the whole opening that has to remain at the material limit.
        allowance = limit * min(x1 - x0, y1 - y0) / 2
        obstructions = _release_obstructions(pocket, staying, reach, allowance)
        data["release_obstructions"] = obstructions
        if obstructions:
            data["path_clear"] = False
            report.problems.append(_obstruction_reason(obstructions))
    if depth <= 0.0:
        report.cautions.append(
            f"nothing reaches over the thing's far end, so only friction keeps it from "
            f"sliding out along {_direction_words(pocket.direction)}")
    elif limit is not None and strain > limit:
        report.problems.append(
            f"the lip reaches {depth:.2f} mm over the thing per side, so the rim must "
            f"stretch {100 * strain:.1f} % to let it in; {facts.family} is taken to allow "
            f"{100 * limit:.0f} % (a guess). Make the lip shallower")


#: Set in a test run only: an exception in a pocket's proof is written to stderr. Off in the
#: application, whose worker starts from a cleared environment, so nothing of it can reach a
#: conversation, the window or a stored crash report.
TRACE_VARIABLE = "HOTEND_GEOMETRY_TRACE"
MAX_TRACE_CHARS = 3000


def _trace_exception() -> None:
    """The end of the traceback being handled, to stderr, when the test variable is set.
    Never raises: it must not turn a failed check into something worse."""
    with contextlib.suppress(Exception):
        if os.environ.get(TRACE_VARIABLE) == "1":
            print(traceback.format_exc()[-MAX_TRACE_CHARS:], file=sys.stderr, flush=True)


def verify_pockets(parts: list[tuple[str, Any]], resolver: FitResolver) -> list[PocketReport]:
    """`verify_pocket` for every pocket the build declared on `resolver`."""
    reports = []
    for pocket in resolver.pockets:
        try:
            reports.append(verify_pocket(pocket, parts))
        except Exception as exc:  # noqa: BLE001 - a kernel failure must not read as a pass
            _trace_exception()
            report = PocketReport(pocket)
            report.problems.append(
                f"it could not be examined ({type(exc).__name__}: {str(exc)[:160]})")
            reports.append(report)
    return reports
