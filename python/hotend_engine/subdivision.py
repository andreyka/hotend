"""A bounded, exact subdivision of one starting solid for a separate print project.

Only parallel, equally spaced cuts along one model axis. Each slab must be
one closed piece with a single planar interface to its neighbour. A shared
face establishes contact, never the strength or feasibility of a joint.
"""

from __future__ import annotations

import math
from itertools import pairwise

from build123d import Compound, GeomType, Plane, Solid
from OCP.BRepAlgoAPI import BRepAlgoAPI_Splitter
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace
from OCP.collections import List_TopoDS_Shape

from . import prepare
from .checks.base import PASS, CheckEnv
from .checks.intersect import boolean_solids
from .checks.preservation import TOLERANCE_MM3, compare_parts
from .context import BuildContext
from .parts import NamedPart, edge_defects
from .request import CheckOptions, Limits
from .tessellate import tessellate

MAX_PIECES = 8


class _Rejected(ValueError):
    """An unsuitable candidate. Another axis or count may still work."""


def _fits(ctx: BuildContext, parts: list[NamedPart], room: tuple[float, ...],
          legacy: bool) -> bool:
    # The same resting faces, material, rotation, exact turned bounds and bed-plane
    # search as ordinary preparation. Frozen v1 copies keep their original cuts.
    env = CheckEnv(parts, ctx, CheckOptions(orientation="prepared"),
                   tessellate(parts, Limits().max_triangles), allow_diagonal=not legacy)
    for part in parts:
        size = env.prepared_size(part)
        if legacy:
            if not prepare.spare_fits(prepare.reach_spare(size, room)[0]):
                return False
            continue
        moved, mesh, _ = env.prepared(part)
        if prepare.bed_turn(size, room, moved.shape,
                            mesh.vertices if mesh is not None else None) is None:
            return False
    return True


def _cut(source: Solid, axis: int, bounds: list[float]) -> list[Solid]:
    # One non-destructive OCCT operation makes the two sides of each seam
    # refer to the same topological face. Do not mesh, offset or rescale it.
    bodies, planes = List_TopoDS_Shape(), List_TopoDS_Shape()
    bodies.Append(source.wrapped)
    normal = tuple(int(i == axis) for i in range(3))
    for coordinate in bounds[1:-1]:
        plane = Plane(origin=tuple(coordinate * c for c in normal), z_dir=normal)
        planes.Append(BRepBuilderAPI_MakeFace(plane.wrapped).Face())
    splitter = BRepAlgoAPI_Splitter()
    splitter.SetNonDestructive(True)
    splitter.SetArguments(bodies)
    splitter.SetTools(planes)
    splitter.Build()
    if not splitter.IsDone() or splitter.Shape().IsNull():
        raise _Rejected("the solid could not be divided")
    pieces = Compound.cast(splitter.Shape()).solids()
    if len(pieces) != len(bounds) - 1:
        raise _Rejected("a cut leaves a disconnected or empty piece")
    return sorted(pieces, key=lambda p: tuple(p.bounding_box().min)[axis])


def _verify(source: NamedPart, pieces: list[Solid], axis: int, bounds: list[float],
            diameter: float) -> None:
    for piece, (low, high) in zip(pieces, pairwise(bounds), strict=True):
        if (not piece.is_valid or edge_defects(piece) != (0, 0)
                or not math.isfinite(piece.volume) or piece.volume < diameter**3):
            raise _Rejected("a piece is invalid, open or too small")
        box = piece.bounding_box()
        if (abs(tuple(box.min)[axis] - low) > prepare.REACH_TOLERANCE_MM
                or abs(tuple(box.max)[axis] - high) > prepare.REACH_TOLERANCE_MM):
            raise _Rejected("a piece does not span its intended slab")

    # The disjoint slab bounds above exclude non-neighbours. At each seam
    # require exactly one common flat face, and no shared solid volume.
    for left, right in pairwise(pieces):
        shared = set(left.faces()).intersection(right.faces())
        if len(shared) != 1:
            raise _Rejected("the cut needs a single continuous mating face")
        seam, = shared
        area = seam.area
        perimeter = math.fsum(w.length for w in seam.wires())
        # A geometric screen for slivers. The width estimate 2A/P approaches
        # the short side of a long rectangle and includes the rims of holes.
        if (seam.geom_type != GeomType.PLANE or not math.isfinite(area)
                or not math.isfinite(perimeter) or perimeter <= 0
                or area < (2 * diameter)**2 or 2 * area < diameter * perimeter):
            raise _Rejected("a cut leaves too little contact for this nozzle")
        if boolean_solids(left, right, common=True):
            raise _Rejected("adjacent pieces overlap")

    # Volume alone cannot distinguish a missing feature from added material.
    joined = pieces[0].fuse(*pieces[1:])
    volume = math.fsum(p.volume for p in pieces)
    if not isinstance(joined, Solid) or abs(volume - source.shape.volume) > TOLERANCE_MM3:
        raise _Rejected("the pieces do not reassemble into one solid of the original volume")
    result, = compare_parts({source.name: source}, [NamedPart(source.name, joined, source.color)])
    if result.status != PASS:
        raise _Rejected("reassembly could not be verified against the original STEP")


def split_for_print(ctx: BuildContext, *, legacy: bool = False) -> dict[str, Solid]:
    shape = ctx.source_step()
    if len(shape.solids()) != 1 or not isinstance(shape, Solid):
        raise ValueError("Planar subdivision requires exactly one closed STEP solid.")
    nozzle = ctx.printer.main_nozzle if ctx.printer else None
    if not nozzle or not nozzle.reach:
        raise ValueError("Planar subdivision needs a printer with a known main nozzle reach.")
    room = prepare.reach_room(nozzle.reach.size, prepare.DEFAULT_MARGIN_MM)
    if min(room) <= 0 or not all(math.isfinite(v) for v in (*room, nozzle.diameter)):
        raise ValueError("No usable printer reach remains inside the plate margins.")
    source = NamedPart("source", shape, "#888888")
    if _fits(ctx, [source], room, legacy):
        raise ValueError("The original solid already fits the printer without a cut.")

    box = shape.bounding_box()
    size = tuple(box.size)
    reason = "the pieces would still exceed the printer reach"
    rejections = []
    for count in range(2, MAX_PIECES + 1):
        for axis in sorted(range(3), key=lambda a: -size[a]):
            width = size[axis] / count
            # Each piece must span the slab. An axis-aligned size test would
            # reject a valid diagonal. Only a span longer than the space diagonal
            # is impossible independent of the other dimensions and resting face.
            if width < 2 * nozzle.diameter or width > math.hypot(*room) + prepare.REACH_TOLERANCE_MM:
                continue
            if legacy:
                slab = list(size)
                slab[axis] = width
                if any(a > b + prepare.REACH_TOLERANCE_MM
                       for a, b in zip(sorted(slab), sorted(room), strict=True)):
                    continue
            bounds = [tuple(box.min)[axis] + i * width for i in range(count + 1)]
            try:
                pieces = _cut(shape, axis, bounds)
                _verify(source, pieces, axis, bounds, nozzle.diameter)
                parts = [NamedPart(f"piece_{i:02}", p, source.color)
                         for i, p in enumerate(pieces, 1)]
                if _fits(ctx, parts, room, legacy):
                    return {p.name: p.shape for p in parts}
                reason = "no prepared orientation fits all the pieces"
            except _Rejected as exc:
                if str(exc) not in rejections:
                    rejections.append(str(exc))
            except Exception as exc:  # OCCT boolean and meshing failures do not establish a cut.
                raise ValueError("Hotend could not verify the planar subdivision.") from exc
    details = ", ".join(rejections) if rejections else reason
    raise ValueError(f"No verified single-axis split into 2 to {MAX_PIECES} pieces: {details}.")
