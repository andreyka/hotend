"""The `readback` op: the STEP and 3MF files of a version, read back and measured.

An export can go wrong without an error: a part left out, a wrong unit, a surface the mesher
could not close. So Hotend writes the two files the way an export does, reads them back with
the readers it uses for files it does not trust (`reference_io`, and the CAD kernel's own
STEP reader), measures what they hold and compares that with the built solids.

What is compared, per part:
- STEP: its name, the number of solids, the box and the volume (both exact), and its round
  holes: diameter, where the axis lies, how long the wall is, and whether it is open at both
  ends.
- 3MF: its name, the box and the volume within what the mesh tolerance allows, and whether
  the surface is closed. The file's unit must be millimetres.

Guarantees: `differences` is empty only when every one of these agrees and nothing is left
over in either file; each difference is one plain sentence. Wall thickness, fits and clashes
are not measured again here: the checks of the build measure them on the same solids.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np

from .checks.base import ERROR, FAIL, PASS, CheckResult
from .export import linear_deflection_for, print_mesh, write_3mf, write_step
from .parts import NamedPart, bbox_json
from .plate3mf import closed_and_oriented
from .reference_io import ReferenceFileError, read_reference_file

FOLDER = "readback"
#: The id of the one row this op reports.
CHECK_ID = "exported_files"
#: The most triangles read back: far above what the exporter writes for a printable part.
MAX_TRIANGLES = 8_000_000
#: What an exact copy may differ by: the kernel's own tolerances, not a size anybody prints.
EXACT_MM = 0.01
EXACT_VOLUME = 1e-4
#: Added to the mesher's own tolerance for the box of a meshed part.
MESH_SLACK_MM = 0.01
#: A hole is named when its wall goes round at least this share of a full turn.
FULL_TURN = 0.98
MAX_HOLES = 64
MAX_DIFFERENCES = 16


def _mm(value: float) -> str:
    return f"{value:.2f}"


def _box(shape: Any) -> tuple[np.ndarray, np.ndarray]:
    box = bbox_json(shape)
    return np.array(box["min"]), np.array(box["max"])


def _size(box: tuple[np.ndarray, np.ndarray]) -> list[float]:
    return [round(float(v), 3) for v in box[1] - box[0]]


def _covered(spans: list[tuple[float, float]]) -> float:
    """How much of a line the spans cover together."""
    total, reached = 0.0, -math.inf
    for low, high in sorted(spans):
        total += max(0.0, high - max(low, reached))
        reached = max(reached, high)
    return total


def holes(shape: Any) -> list[dict]:
    """The round holes of a solid: concave cylinder walls on one axis that go all the way
    round. Walls on the same axis with the same diameter are one hole, also where a groove, a
    slot or the inside of a box lies between them."""
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.GeomAbs import GeomAbs_Cylinder
    from OCP.gp import gp_Pnt
    from OCP.TopAbs import TopAbs_IN, TopAbs_REVERSED

    walls: dict[tuple, dict] = {}
    for solid in shape.solids():
        for face in solid.faces():
            surface = BRepAdaptor_Surface(face.wrapped)
            if surface.GetType() != GeomAbs_Cylinder:
                continue
            cylinder = surface.Cylinder()
            # A cylinder's own normal points away from its axis; on the wall of a hole the
            # face is turned round. A left-handed axis system turns it once more.
            inward = face.wrapped.Orientation() == TopAbs_REVERSED
            if not cylinder.Position().Direct():
                inward = not inward
            if not inward:
                continue
            direction = np.array([cylinder.Axis().Direction().X(),
                                  cylinder.Axis().Direction().Y(),
                                  cylinder.Axis().Direction().Z()])
            # One axis has two directions; the first part that is not zero is positive.
            lead = next((c for c in direction if abs(c) > 1e-6), 1.0)
            if lead < 0:
                direction = -direction
            place = np.array([cylinder.Axis().Location().X(), cylinder.Axis().Location().Y(),
                              cylinder.Axis().Location().Z()])
            foot = place - direction * float(place @ direction)
            corners = [np.array(tuple(vertex)) @ direction for vertex in face.vertices()]
            if not corners:
                continue
            turn = abs(surface.LastUParameter() - surface.FirstUParameter()) / (2 * math.pi)
            length = max(corners) - min(corners)
            key = (round(2 * cylinder.Radius(), 3), *np.round(direction, 4) + 0.0,
                   *np.round(foot, 2) + 0.0)
            wall = walls.setdefault(key, {"turn": 0.0, "spans": [], "foot": foot,
                                          "direction": direction,
                                          "diameter": 2 * cylinder.Radius()})
            wall["turn"] += turn * length
            wall["spans"].append((min(corners), max(corners)))
    found = []
    for wall in walls.values():
        low, high = min(s[0] for s in wall["spans"]), max(s[1] for s in wall["spans"])
        walled = _covered(wall["spans"])
        if walled <= 1e-6 or wall["turn"] / walled < FULL_TURN:
            continue

        def open_at(along: float, wall: dict = wall) -> bool:
            point = wall["foot"] + wall["direction"] * along
            return not any(
                BRepClass3d_SolidClassifier(
                    solid.wrapped, gp_Pnt(*(float(c) for c in point)), 1e-6
                ).State() == TopAbs_IN
                for solid in shape.solids()
            )

        found.append({
            "diameter": round(float(wall["diameter"]), 3),
            "axis": [round(float(c), 4) + 0.0 for c in wall["direction"]],
            "at": [round(float(c), 3) + 0.0 for c in wall["foot"]],
            "length": round(float(high - low), 3),
            "through": open_at(low - 0.05) and open_at(high + 0.05),
        })
    found.sort(key=lambda h: (h["diameter"], h["axis"], h["at"], h["length"]))
    return found


def _same_hole(a: dict, b: dict) -> bool:
    def numbers(hole: dict) -> list[float]:
        return [hole["diameter"], *hole["axis"], *hole["at"], hole["length"]]

    return a["through"] == b["through"] and all(
        abs(p - q) <= EXACT_MM for p, q in zip(numbers(a), numbers(b), strict=True))


def _compare_holes(design: list[dict], read: list[dict], name: str) -> list[str]:
    left = list(read)
    said = []
    for hole in design:
        match = next((other for other in left if _same_hole(hole, other)), None)
        if match is None:
            said.append(f"STEP: '{name}' has no {_mm(hole['diameter'])} mm hole where the design "
                        "has one")
        else:
            left.remove(match)
    said += [f"STEP: '{name}' has a {_mm(hole['diameter'])} mm hole the design does not have"
             for hole in left]
    return said


def _compare_box(design: tuple, read: tuple, tolerance: float, what: str) -> list[str]:
    off = max(float(np.abs(design[0] - read[0]).max()), float(np.abs(design[1] - read[1]).max()))
    if off <= tolerance:
        return []
    sizes = [" x ".join(_mm(v) for v in box[1] - box[0]) for box in (design, read)]
    if sizes[0] == sizes[1]:
        return [f"{what} lies {_mm(off)} mm away from where the design has it"]
    return [f"{what} measures {sizes[1]} mm, the design {sizes[0]} mm"]


def _compare_volume(part: NamedPart, read: float, allowed: float, meshed: Any,
                    what: str) -> list[str]:
    """`read` against the design's volume. The kernel gives a wrong volume for a few solids
    with many short edges (the `valid_solid` check warns of them), so before two volumes are
    called different the bodies are compared as meshes: `meshed()` is the read one's volume."""
    design = float(part.shape.volume)
    if abs(design - read) <= allowed:
        return []
    body = _mesh_volume(*print_mesh(part.shape))
    if abs(body - meshed()) <= max(0.01, abs(body) * EXACT_VOLUME):
        return []
    return [f"{what} holds {read:.1f} mm3 of material, the design {design:.1f} mm3"]


def _names(design: list[str], read: list[str], file: str) -> list[str]:
    said = [f"{file}: the part '{name}' is missing" for name in design if name not in read]
    return said + [f"{file}: a part the design does not have is in the file"
                   for name in read if name not in design]


def read_step(path: Path) -> dict[str, Any]:
    """The parts of a STEP file Hotend wrote, by name. Raises ReferenceFileError."""
    from build123d import import_step

    try:
        assembly = import_step(path)
    except Exception as exc:  # OCCT raises several unrelated types
        raise ReferenceFileError(f"it cannot be read ({str(exc)[:120]})") from exc
    if not assembly.solids():
        raise ReferenceFileError("there is no solid in it")
    children = list(getattr(assembly, "children", ()) or ()) or [assembly]
    parts: dict[str, Any] = {}
    for child in children:
        label = str(getattr(child, "label", "") or "")
        if label in parts:
            raise ReferenceFileError("two parts have the same name")
        parts[label] = child
    return parts


def _chord_depth(shape: Any) -> float:
    """How far, in mm, a facet of a part's exported mesh may lie from its exact surface."""
    low, high = _box(shape)
    return linear_deflection_for(shape) * float((high - low).max())


def _curved_area(shape: Any) -> float:
    from build123d import GeomType

    return sum(float(face.area) for face in shape.faces() if face.geom_type != GeomType.PLANE)


def _mesh_volume(vertices: np.ndarray, triangles: np.ndarray) -> float:
    # From a corner of the box, so that a part far from the origin loses no digits.
    tri = (vertices - vertices.min(axis=0))[triangles]
    return float(np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2])).sum()) / 6.0


def check_step(parts: list[NamedPart], path: Path) -> dict:
    """The STEP file against the design: what it holds and how it differs."""
    try:
        read = read_step(path)
    except ReferenceFileError as exc:
        return {"parts": [], "differences": [f"STEP: {exc}"]}
    said = _names([part.name for part in parts], list(read), "STEP")
    rows = []
    for part in parts:
        shape = read.get(part.name)
        if shape is None:
            continue
        what = f"STEP: '{part.name}'"
        box, volume = _box(shape), float(shape.volume)
        mine, theirs = holes(part.shape), holes(shape)
        solids = len(shape.solids())
        rows.append({"name": part.name, "solids": solids, "size": _size(box),
                     "volume": round(volume, 3), "holes": theirs[:MAX_HOLES],
                     "more_holes": max(0, len(theirs) - MAX_HOLES)})
        if solids != len(part.solids):
            said.append(f"{what} holds {solids} solids, the design {len(part.solids)}")
        said += _compare_box(_box(part.shape), box, EXACT_MM, what)
        said += _compare_volume(
            part, volume, max(0.01, volume * EXACT_VOLUME),
            lambda shape=shape: _mesh_volume(*print_mesh(shape)), what)
        said += _compare_holes(mine, theirs, part.name)
    return {"parts": rows, "differences": said}


def check_3mf(parts: list[NamedPart], path: Path) -> dict:
    """The 3MF file against the design: what it holds and how it differs."""
    try:
        read = read_reference_file(path, "3mf", max_triangles=MAX_TRIANGLES)
    except ReferenceFileError as exc:
        return {"parts": [], "differences": [f"3MF: {exc}"]}
    said = []
    if read.unit != "millimeter":
        said.append(f"3MF: the file is in the unit {read.unit}, not in millimetres")
    said += _names([part.name for part in parts], [item.name for item in read.objects], "3MF")
    by_name = {item.name: item for item in read.objects}
    rows = []
    for part in parts:
        item = by_name.get(part.name)
        meshes = item.geometry() if item is not None else []
        if not meshes:
            continue
        what = f"3MF: '{part.name}'"
        box = item.bbox()
        volume = sum(_mesh_volume(mesh.vertices, mesh.triangles) for mesh in meshes)
        # The reader leaves out triangles of zero area; without them the edges no longer pair
        # up, so closedness is then not judged.
        closed = all(closed_and_oriented(mesh.triangles) for mesh in meshes)
        if not closed and any("zero area" in note for note in read.notes):
            closed = None
        rows.append({"name": part.name, "size": _size(box), "volume": round(volume, 3),
                     "triangles": int(sum(len(mesh.triangles) for mesh in meshes)),
                     "closed": closed})
        if closed is False:
            said.append(f"{what} is not a closed surface")
        # A flat facet stays within the mesher's tolerance of the curved face it stands for,
        # and a flat face is met exactly, so the two bodies differ by at most that depth over
        # the curved faces.
        depth = _chord_depth(part.shape)
        said += _compare_box(_box(part.shape), box, depth + MESH_SLACK_MM, what)
        said += _compare_volume(part, volume, depth * _curved_area(part.shape) + 0.01,
                                lambda volume=volume: volume, what)
    return {"parts": rows, "differences": said}


def _sentence(parts: list[NamedPart], said: list[str]) -> str:
    if not said:
        what = "the part" if len(parts) == 1 else f"all {len(parts)} parts"
        return (f"The STEP and 3MF files were read back and match the design: {what}, sizes, "
                "volume and holes.")
    more = f" ({len(said) - 1} more)" if len(said) > 1 else ""
    return f"The exported files do not match the design. {said[0]}{more}."


def read_back(parts: list[NamedPart], job_dir: Path) -> CheckResult:
    """Write both files, read them back and compare them with `parts`: one row."""
    folder = job_dir / FOLDER
    folder.mkdir(exist_ok=True)
    step, mesh = folder / "model.step", folder / "model.3mf"
    write_step(parts, step)
    write_3mf(parts, mesh)
    return judge(parts, step, mesh)


def judge(parts: list[NamedPart], step: Path, mesh: Path) -> CheckResult:
    """The row for a STEP and a 3MF file that claim to hold `parts`."""
    files = {"step": check_step(parts, step), "threemf": check_3mf(parts, mesh)}
    said = [line for file in files.values() for line in file["differences"]]
    return CheckResult(CHECK_ID, FAIL if said else PASS, ERROR, _sentence(parts, said), None, {
        "step": files["step"]["parts"],
        "threemf": files["threemf"]["parts"],
        "differences": said[:MAX_DIFFERENCES],
        "more_differences": max(0, len(said) - MAX_DIFFERENCES),
    })
