"""Exports: STEP (exact), 3MF and STL (meshes), all written inside the job folder.

- `model.step` / `export/model.step`: one STEP assembly whose children carry the part names
  and colours. The header timestamp is fixed, so equal geometry gives equal bytes.
- `export/model.3mf`: one 3MF with one named mesh object per part (lib3mf through build123d's
  Mesher), with the parts' colours: it is for viewing. lib3mf stamps random UUIDs, so its
  bytes differ from run to run.
- `export/<part>.stl`: one binary STL per part, because STL cannot hold several named bodies.
- `plates/<n>/plate.3mf`: the pieces of one plate for the slicer, written by Hotend's own
  minimal writer (`plate3mf`) from the same triangles, without colours or anything else a
  slicer could read a setting from. Equal pieces give equal bytes.
"""

from __future__ import annotations

import copy
import io
import locale
import warnings
from collections.abc import Sequence
from pathlib import Path
from typing import Any

import numpy as np

from . import plate3mf
from .mesh_nodes import has_flat_facets, shared_nodes, weld
from .parts import NamedPart

STEP_TIMESTAMP = "1970-01-01T00:00:00"
EXPORT_DIR = "export"
# Mesh tolerances for printing, finer than the viewer's.
#
# build123d's mesh writers (`Mesher.add_shape`, `export_stl`) take a linear deflection that is
# relative to the size of each edge and an angular deflection in radians; the tighter of the
# two decides. With their defaults (0.001 relative, 0.1 rad) the angle decides for every
# circle: it is cut into about 126 segments whatever its radius, so the facets cut the corner
# by radius / 3200: 0.001 mm on a 3 mm hole, 0.03 mm on a 100 mm one, a visible share of a
# slide clearance. The error must be bounded in millimetres, not in segments, so the relative
# deflection is lowered per part until no edge of it may deviate by more than
# MAX_CHORD_ERROR_MM (OCCT allows an edge at most half the part's largest dimension times
# the relative deflection). Small features of a large part come out finer than they need to
# be; that costs triangles, not accuracy.
MAX_CHORD_ERROR_MM = 0.01
LINEAR_DEFLECTION = 0.001
ANGULAR_DEFLECTION = 0.1
# The kernel repeats a vertex on every face that meets at it. Vertices that agree to this
# many decimals of a millimetre share an index in both kinds of 3MF file.
WELD_DECIMALS = plate3mf.COORDINATE_DECIMALS


def linear_deflection_for(shape) -> float:
    """The relative linear deflection that keeps a part's mesh within MAX_CHORD_ERROR_MM of
    its exact surface, never coarser than build123d's default."""
    return _relative_deflection(max(shape.bounding_box().size))


def _relative_deflection(largest: float) -> float:
    if largest <= 0:
        return LINEAR_DEFLECTION
    return min(LINEAR_DEFLECTION, 2.0 * MAX_CHORD_ERROR_MM / largest)


def _labelled(part: NamedPart):
    from build123d import Color

    shape = copy.copy(part.shape)
    shape.label = part.name
    shape.color = Color(part.color)
    return shape


def write_step(parts: list[NamedPart], path: Path) -> None:
    from build123d import Compound, export_step

    assembly = Compound(label="model", children=[_labelled(part) for part in parts])
    buffer = io.BytesIO()
    export_step(assembly, buffer, timestamp=STEP_TIMESTAMP)
    path.write_bytes(buffer.getvalue())


def _view_coordinates(vertices: np.ndarray, triangles: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """A translated part can lose a small feature in single precision. If needed, store
    coordinates relative to a nearby integer origin and position it with the build item.
    Only shorten coordinates. Never change the triangles to compensate for lost precision.
    """
    def usable(local: np.ndarray) -> bool:
        # lib3mf stores float32 and prints six decimals with a float32 multiplication.
        decimal = np.trunc(local * 1e6).astype(np.float64) / 1e6
        return not (has_flat_facets(local, triangles) or has_flat_facets(decimal, triangles))

    local = vertices.astype(np.float32)
    if usable(local):
        return local, np.zeros(3)
    # For each axis, use the whole millimetre nearest the occupied interval on the
    # origin side. Leave axes spanning zero alone to avoid magnifying rounding errors.
    origin = np.trunc(np.clip(np.zeros(3), vertices.min(axis=0), vertices.max(axis=0)))
    local = (vertices - origin).astype(np.float32)
    if not np.any(origin) or not usable(local):
        raise RuntimeError("3mf mesh has a zero area triangle at file precision")
    return local, origin


def _add_mesh(mesher: Any, part: NamedPart) -> None:
    """Use exactly the plate tessellation, retaining lib3mf's geometry checks and colours."""
    import lib3mf
    from build123d import Color

    vertices, triangles = print_mesh(part.shape)
    vertices, origin = _view_coordinates(vertices, triangles)
    mesh = mesher.model.AddMeshObject()
    mesh.SetGeometry(
        (lib3mf.Position * len(vertices)).from_buffer_copy(vertices),
        (lib3mf.Triangle * len(triangles)).from_buffer_copy(triangles.astype(np.uint32)),
    )
    mesh.SetType(lib3mf.ObjectType.Model)
    mesh.SetName(part.name)
    colour = Color(part.color)
    materials = mesher.model.AddBaseMaterialGroup()
    index = materials.AddMaterial(str(colour), mesher.wrapper.FloatRGBAToColor(*tuple(colour)))
    mesh.SetObjectLevelProperty(materials.GetResourceID(), index)
    if not mesh.IsValid() or not mesh.IsManifoldAndOriented():
        raise RuntimeError(f"3mf mesh of '{part.name}' is invalid")
    mesher.model.AddBuildItem(mesh, mesher.wrapper.GetTranslationTransform(*origin))


def write_3mf(parts: list[NamedPart], path: Path) -> list[str]:
    """Write one 3MF holding every part with its colour, for viewing. Returns the mesher's
    warnings as text. A file for the slicer is written by `write_plate_3mf` instead."""
    from build123d import Mesher

    # lib3mf can leave LC_ALL set to C. The worker may still need to read
    # model code, dimensions and part labels in its original encoding.
    previous = locale.setlocale(locale.LC_ALL)
    try:
        mesher = Mesher()
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            for part in parts:
                _add_mesh(mesher, part)
        mesher.write(path)
    finally:
        if locale.setlocale(locale.LC_ALL) != previous:
            locale.setlocale(locale.LC_ALL, previous)
    return [f"3mf: {w.message}" for w in caught]


def _needs_absolute_mesh(shape: Any, relative: float) -> bool:
    from build123d import GeomType
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.GeomAbs import GeomAbs_CurveType

    ruled = (GeomType.PLANE, GeomType.CYLINDER, GeomType.CONE, GeomType.EXTRUSION)
    for face in shape.faces():
        kind = face.geom_type
        # A swept spline can have many short knot spans even on a small part.
        # OCCT's relative refinement can consume the whole job on one such face.
        if kind == GeomType.EXTRUSION:
            profile = BRepAdaptor_Surface(face.wrapped).BasisCurve().GetType()
            if profile in (GeomAbs_CurveType.GeomAbs_BSplineCurve,
                           GeomAbs_CurveType.GeomAbs_BezierCurve):
                return True
        if relative < LINEAR_DEFLECTION / 10 and kind not in ruled:
            return True
    return False


def print_mesh(shape: Any) -> tuple[np.ndarray, np.ndarray]:
    """The triangles both 3MF writers use, in millimetres, counter-clockwise from outside.

    Relative meshing can miss a face on a solid with very different edge lengths. Give
    OCCT one fresh attempt with a uniform absolute deflection inside the chord budget.
    Never fill a hole or accept a missing face just because the other faces are closed.
    """
    largest = max(shape.bounding_box().size)
    relative = _relative_deflection(largest)
    if _needs_absolute_mesh(shape, relative):
        # Limit over-refinement on short edges while keeping the angular
        # bound and the finer linear budget of miniature parts.
        limit = min(MAX_CHORD_ERROR_MM, largest * relative / 2)
        chord = min(MAX_CHORD_ERROR_MM / 2, limit)
        mesh = _tessellate(shape, chord, relative=False)
        if mesh is None:
            retry = limit if limit > chord else chord / 2
            mesh = _tessellate(shape, retry, relative=False)
    else:
        mesh = _tessellate(shape, relative, relative=True)
        if mesh is None:
            mesh = _tessellate(shape, MAX_CHORD_ERROR_MM / 10, relative=False)
    if mesh is None:
        raise plate3mf.PlateFileError(
            "the mesher could not form a closed surface without missing or flat triangles"
        )
    return mesh


def confirms_closed_surface(shape: Any) -> bool:
    """Independently tessellate a reimported solid, without a printer or a 3MF file.

    OCCT can certify a B-rep but omit faces when a client meshes it. Require a
    complete, consistently oriented surface at one resolution. A tight blend
    can fail at one setting alone, so try a coarser viewer mesh and a finer
    absolute one before giving up. Failure is inconclusive about the exact solid.
    """
    from .reference_io import DEFAULT_MAX_TRIANGLES
    from .tessellate import QUALITIES

    for chord, angle in (*QUALITIES[:2], (MAX_CHORD_ERROR_MM, ANGULAR_DEFLECTION)):
        if _tessellate(shape, chord, relative=False, angle=angle,
                       max_triangles=DEFAULT_MAX_TRIANGLES) is not None:
            return True
    return False


def _tessellate(
    shape: Any, deflection: float, *, relative: bool, angle: float = ANGULAR_DEFLECTION,
    max_triangles: int | None = None,
) -> tuple[np.ndarray, np.ndarray] | None:
    from OCP.BRep import BRep_Tool
    from OCP.BRepMesh import BRepMesh_IncrementalMesh
    from OCP.TopAbs import TopAbs_REVERSED
    from OCP.TopLoc import TopLoc_Location

    # The mesher keeps its triangles on the shape. A deep copy starts without any, so a
    # coarser mesh the viewer left behind is not reused and the caller's shape stays as it was.
    meshed = copy.deepcopy(shape)
    BRepMesh_IncrementalMesh(meshed.wrapped, deflection, relative, angle, True)
    location = TopLoc_Location()
    points: list[tuple[float, float, float]] = []
    corners: list[tuple[int, int, int]] = []
    face_starts: list[int] = []
    surfaces = meshed.faces()
    for face in surfaces:
        triangulation = BRep_Tool.Triangulation_s(face.wrapped, location)
        if triangulation is None or not triangulation.NbTriangles():
            return None
        if max_triangles is not None and len(corners) + triangulation.NbTriangles() > max_triangles:
            return None
        face_starts.append(len(corners))
        placement = location.Transformation()
        offset = len(points) - 1  # the kernel counts nodes from 1
        for index in range(1, triangulation.NbNodes() + 1):
            point = triangulation.Node(index).Transformed(placement)
            points.append((point.X(), point.Y(), point.Z()))
        # A reversed face lists its triangles clockwise seen from outside.
        a, b, c = (1, 3, 2) if face.wrapped.Orientation() == TopAbs_REVERSED else (1, 2, 3)
        for index in range(1, triangulation.NbTriangles() + 1):
            triangle = triangulation.Triangle(index)
            corners.append((triangle.Value(a) + offset, triangle.Value(b) + offset,
                            triangle.Value(c) + offset))
    if not points or not corners:
        return None
    nodes = np.asarray(points, dtype=np.float64)
    faces = np.asarray(corners, dtype=np.int64)
    del points, corners
    mesh = weld(nodes, faces, face_starts, WELD_DECIMALS)
    if mesh is None:
        return None
    # A standalone sheet can still be exported to a plate with its open-surface warning.
    if not plate3mf.closed_and_oriented(mesh[1]) and meshed.solids():
        aligned = shared_nodes(surfaces, nodes)
        if aligned is None:
            return None
        mesh = weld(aligned, faces, face_starts, WELD_DECIMALS)
        if mesh is None or not plate3mf.closed_and_oriented(mesh[1]):
            return None
    return None if has_flat_facets(*mesh) else mesh


def write_plate_3mf(pieces: Sequence[tuple[str, Any]], path: Path) -> list[str]:
    """Write one plate file for the slicer: `pieces` are (name, shape) pairs, the shapes
    standing where they are printed. Returns notes about the meshes as text.

    A plate file takes a name and a shape and nothing else. In particular it takes no
    colour: a slicer may give each colour of a file a filament of its own. Raises
    `plate3mf.PlateFileError`, before anything is written, when a name is not a plain
    piece name or a mesh cannot be written.
    """
    plate3mf.check_names([name for name, _shape in pieces])
    meshes = [plate3mf.Piece(name, *print_mesh(shape)) for name, shape in pieces]
    plate3mf.write_plate(meshes, path)
    return [
        f"3mf: the mesh of '{piece.name}' is not a closed surface; a slicer may fill it "
        "wrongly"
        for piece in meshes if not plate3mf.closed_and_oriented(piece.triangles)
    ]


def write_stl(part: NamedPart, path: Path) -> None:
    from build123d import export_stl

    if not export_stl(copy.copy(part.shape), path, linear_deflection_for(part.shape),
                      ANGULAR_DEFLECTION):
        raise RuntimeError(f"the STL writer failed for part {part.name!r}")


class ViewingMeshError(RuntimeError):
    """A requested viewing file could not be produced from the stored geometry."""


def export_formats(
    parts: list[NamedPart], formats: tuple[str, ...], job_dir: Path
) -> tuple[dict, list[str]]:
    """Write the requested formats under export/. Returns (artifacts, warnings); artifact
    paths are relative to the job folder, with keys `step`, `threemf` and `stl`."""
    out = job_dir / EXPORT_DIR
    out.mkdir(exist_ok=True)
    artifacts: dict = {}
    notes: list[str] = []
    if "step" in formats:
        write_step(parts, out / "model.step")
        artifacts["step"] = f"{EXPORT_DIR}/model.step"
    if "3mf" in formats:
        try:
            notes += write_3mf(parts, out / "model.3mf")
        except Exception as exc:
            raise ViewingMeshError("The viewing 3MF could not be written.") from exc
        artifacts["threemf"] = f"{EXPORT_DIR}/model.3mf"
    if "stl" in formats:
        artifacts["stl"] = {}
        for part in parts:
            write_stl(part, out / f"{part.name}.stl")
            artifacts["stl"][part.name] = f"{EXPORT_DIR}/{part.name}.stl"
    return artifacts, notes
