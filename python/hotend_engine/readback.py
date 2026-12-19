"""The `readback` op: the STEP and 3MF files of a version, read back and measured.

An export can go wrong without an error: a part left out, a wrong unit, a surface the mesher
could not close. So Hotend writes the two files the way an export does, reads them back with
the readers it uses for files it does not trust (`reference_io`, and the CAD kernel's own
STEP reader), measures what they hold and compares that with the built solids.

What is compared, per part:
- STEP: its name, solid count, box, volume, round holes, B-rep validity, closed edges and
  independent tessellation, then whether either body has material outside the other.
  A through bore must clear its diameter across the part. Interactive readback also
  replays explicit functional interface requirements on the imported assembly.
- 3MF: its name, the box and volume within the mesh tolerance, a closed, consistently oriented
  surface, and the vertices and facets of the design's print mesh. The unit must be mm.

Guarantees: `differences` is empty only when every one of these agrees and nothing is left
over in either file; each difference is one plain sentence. Wall thickness, other fits and clashes
are not measured again here: the checks of the build measure them on the same solids.
"""

from __future__ import annotations

import hashlib
import math
from collections.abc import Callable
from functools import partial
from pathlib import Path
from typing import Any

import numpy as np

from .bores import inward_cylinder
from .checks.base import ERROR, FAIL, PASS, CheckResult
from .export import (
    confirms_closed_surface,
    linear_deflection_for,
    print_mesh,
    write_3mf,
    write_step,
)
from .parts import NamedPart, bbox_json, edge_defects
from .plate3mf import closed_and_oriented
from .reference_io import MeshPart, ReferenceFileError, read_reference_file
from .request import ReadBackInterface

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
#: Allow the CAD kernel to find the bore wall itself at slightly less than its radius.
CLEARANCE_EPS_MM = 1e-6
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


def _clear_bore(shape: Any, wall: dict, low: float, high: float) -> bool:
    """Require the entire bore radius from a continuous axis segment to the nearest material.
    Checking a few points would miss a web or a narrower step anywhere between them."""
    from build123d import Edge
    from OCP.BRepExtrema import BRepExtrema_DistShapeShape

    axis = Edge.make_line(tuple(wall["foot"] + wall["direction"] * low),
                          tuple(wall["foot"] + wall["direction"] * high))
    query = BRepExtrema_DistShapeShape(shape.wrapped, axis.wrapped)
    if not query.IsDone() or not math.isfinite(query.Value()):
        raise ReferenceFileError("could not measure bore clearance")
    return query.Value() + CLEARANCE_EPS_MM >= wall["diameter"] / 2


def _bore_runs(shape: Any, wall: dict, through: bool) -> list[tuple[float, float]]:
    """Coaxial walls separated by a wider cavity still describe a single bore. Split them
    where material intervenes, e.g. two blind pockets drilled from opposite sides."""
    spans = sorted(wall["spans"])
    runs = [spans[0]]
    for low, high in spans[1:]:
        start, end = runs[-1]
        if through or low <= end + CLEARANCE_EPS_MM or _clear_bore(shape, wall, end, low):
            runs[-1] = (start, max(end, high))
        else:
            runs.append((low, high))
    return runs


def holes(shape: Any) -> list[dict]:
    """The round holes of a solid: concave cylinder walls on one axis that go all the way
    round. Report the length of each continuous bore at its nominal diameter."""
    walls: dict[tuple, dict] = {}
    for solid in shape.solids():
        for face in solid.faces():
            pair = inward_cylinder(face)
            if pair is None:
                continue
            surface, cylinder = pair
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
    if not walls:
        return []
    low, high = _box(shape)
    center, reach = (low + high) / 2, float(np.linalg.norm(high - low))
    found = []
    for wall in walls.values():
        walled = _covered(wall["spans"])
        if walled <= 1e-6 or wall["turn"] / walled < FULL_TURN:
            continue
        # Project the box center onto the axis. A diagonal in either direction takes the
        # probe clear of the entire part, including material beyond the ends of this wall.
        mid = float(center @ wall["direction"])
        through = _clear_bore(shape, wall, mid - reach, mid + reach)
        for start, end in _bore_runs(shape, wall, through):
            # The axis foot alone cannot distinguish opposite blind pockets.
            midpoint = wall["foot"] + wall["direction"] * ((start + end) / 2)
            found.append({
                "diameter": round(float(wall["diameter"]), 3),
                "axis": [round(float(c), 4) + 0.0 for c in wall["direction"]],
                "at": [round(float(c), 3) + 0.0 for c in wall["foot"]],
                "center": [round(float(c), 3) + 0.0 for c in midpoint],
                "length": round(float(end - start), 3),
                "through": through,
            })
    found.sort(key=lambda h: (h["diameter"], h["axis"], h["at"], h["center"], h["length"]))
    return found


def _same_hole(a: dict, b: dict) -> bool:
    def numbers(hole: dict) -> list[float]:
        return [hole["diameter"], *hole["axis"], *hole["at"], *hole["center"], hole["length"]]

    return a["through"] == b["through"] and all(
        abs(p - q) <= EXACT_MM for p, q in zip(numbers(a), numbers(b), strict=True))


def _hole_description(hole: dict) -> str:
    center = ", ".join(_mm(c) for c in hole["center"])
    kind = "through hole" if hole["through"] else f"bore {_mm(hole['length'])} mm deep"
    return f"{_mm(hole['diameter'])} mm {kind} centered at ({center}) mm"


def _compare_holes(design: list[dict], read: list[dict], name: str) -> list[str]:
    left = list(read)
    said = []
    for hole in design:
        match = next((other for other in left if _same_hole(hole, other)), None)
        if match is None:
            said.append(f"STEP: '{name}' is missing a {_hole_description(hole)}")
        else:
            left.remove(match)
    said += [f"STEP: '{name}' has an unexpected {_hole_description(hole)}" for hole in left]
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


def _has_extra_material(body: Any, other: Any) -> bool:
    """Check for material in either solid outside the other, even a shifted slot that
    preserves the box, volume and holes. Both exact cuts use the same intersections,
    which can be expensive to find on coincident curved faces."""
    from OCP.BOPAlgo import BOPAlgo_BOP, BOPAlgo_CUT, BOPAlgo_CUT21, BOPAlgo_PaveFiller
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.TopAbs import TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer

    intersections = BOPAlgo_PaveFiller()
    intersections.SetNonDestructive(True)
    intersections.AddArgument(body.wrapped)
    intersections.AddArgument(other.wrapped)
    intersections.Perform()
    if intersections.HasErrors():
        raise ReferenceFileError("could not intersect solids")

    # CUT subtracts the tool from the argument, CUT21 the argument from the tool.
    for operation in (BOPAlgo_CUT, BOPAlgo_CUT21):
        cut = BOPAlgo_BOP()
        cut.AddArgument(body.wrapped)
        cut.AddTool(other.wrapped)
        cut.SetOperation(operation)
        cut.SetToFillHistory(False)
        cut.PerformWithFiller(intersections)
        if cut.HasErrors():
            raise ReferenceFileError("could not subtract solids")
        # OCCT can report success but return a broken shell when it cannot
        # orient coincident faces. That leaves the comparison unverified.
        remainder = cut.Shape()
        if remainder.IsNull() or not BRepCheck_Analyzer(remainder).IsValid():
            raise ReferenceFileError("subtracting solids produced an invalid result")
        if TopExp_Explorer(remainder, TopAbs_SOLID).More():
            return True
    return False


def check_step(parts: list[NamedPart], path: Path, *,
               interfaces: tuple[ReadBackInterface, ...] = ()) -> dict:
    """The STEP file against the design: what it holds and how it differs."""
    try:
        read = read_step(path)
    except ReferenceFileError as exc:
        return {"parts": [], "differences": [f"STEP: {exc}"]}
    said = _names([part.name for part in parts], list(read), "STEP")
    names_match = not said
    incomplete = []
    rows = []
    for part in parts:
        shape = read.get(part.name)
        if shape is None:
            continue
        what = f"STEP: '{part.name}'"
        before = len(said)
        box, volume = _box(shape), float(shape.volume)
        mine, theirs = holes(part.shape), holes(shape)
        solids = len(shape.solids())
        rows.append({"name": part.name, "solids": solids, "size": _size(box),
                     "min": box[0].round(3).tolist(), "max": box[1].round(3).tolist(),
                     "volume": round(volume, 3), "holes": theirs[:MAX_HOLES],
                     "more_holes": max(0, len(theirs) - MAX_HOLES)})
        if solids != len(part.solids):
            said.append(f"{what} holds {solids} solids, the design {len(part.solids)}")
        said += _compare_box(_box(part.shape), box, EXACT_MM, what)
        said += _compare_volume(
            part, volume, max(0.01, volume * EXACT_VOLUME),
            lambda shape=shape: _mesh_volume(*print_mesh(shape)), what)
        said += _compare_holes(mine, theirs, part.name)
        if len(said) != before:
            continue
        if not shape.is_valid:
            said.append(f"{what} is not a valid solid model")
            continue
        opened, shared = edge_defects(shape)
        if opened or shared:
            said.append(f"{what} has {opened} open and {shared} non-manifold edges")
            continue
        # Test the STEP itself. The viewing file is generated separately from
        # the original design, so even a perfect 3MF cannot establish this.
        if not confirms_closed_surface(shape):
            incomplete.append(f"{what} could not be tessellated into a closed surface")
            continue
        rows[-1]["closed"] = True
        if _has_extra_material(part.shape, shape):
            said.append(f"{what} has material in different places than the design")
    report = {"parts": rows}
    if interfaces and names_match:
        from .step_interfaces import compare_interfaces

        imported = [NamedPart(p.name, read[p.name], p.color) for p in parts]
        report["interfaces"] = compare_interfaces(imported, interfaces)
        for item in report["interfaces"]:
            label = f"STEP: interface '{item['requirement']}'"
            if item["comparison"] == "changed":
                said.append(f"{label} changed from the build. {item['message']}")
            elif item["comparison"] == "unverified":
                incomplete.append(f"{label} could not be verified. {item['message']}")
    # A definite mismatch in another part still fails the file.
    if incomplete and not said:
        report["exception"] = incomplete[0]
    report["differences"] = said + incomplete
    return report


def _same_mesh(shape: Any, mesh: MeshPart) -> bool:
    """Hotend writes one indexed mesh per part. Check it against an independent tessellation
    at the print settings. lib3mf stores single-precision coordinates, rounded again in XML.
    A translated hole can preserve topology, so compare vertex positions as well as indices."""
    vertices, triangles = print_mesh(shape)
    if vertices.shape != mesh.vertices.shape or not np.array_equal(triangles, mesh.triangles):
        return False
    tolerance = np.minimum(EXACT_MM, 2e-6 + np.abs(vertices) * np.finfo(np.float32).eps)
    return bool(np.all(np.abs(vertices - mesh.vertices) <= tolerance))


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
    if len(by_name) != len(read.objects):
        said.append("3MF: two parts have the same name")
    # The reader discards flat facets. Even if the remainder is closed, this export lost data.
    if any("zero area" in note for note in read.notes):
        said.append("3MF: the file contains triangles of zero area")
    rows = []
    for part in parts:
        item = by_name.get(part.name)
        if item is None:
            continue
        what = f"3MF: '{part.name}'"
        meshes = item.geometry()
        box = item.bbox()
        if len(meshes) != 1 or len(item.parts) != 1 or box is None:
            said.append(f"{what} does not hold exactly one mesh")
            continue
        before = len(said)
        mesh = meshes[0]
        volume = _mesh_volume(mesh.vertices, mesh.triangles)
        closed = closed_and_oriented(mesh.triangles)
        rows.append({"name": part.name, "size": _size(box), "volume": round(volume, 3),
                     "triangles": len(mesh.triangles),
                     "closed": closed})
        if not closed:
            said.append(f"{what} is not a closed surface")
        # A flat facet stays within the mesher's tolerance of the curved face it stands for,
        # and a flat face is met exactly, so the two bodies differ by at most that depth over
        # the curved faces.
        depth = _chord_depth(part.shape)
        said += _compare_box(_box(part.shape), box, depth + MESH_SLACK_MM, what)
        said += _compare_volume(part, volume, depth * _curved_area(part.shape) + 0.01,
                                lambda volume=volume: volume, what)
        if len(said) == before and not _same_mesh(part.shape, mesh):
            said.append(f"{what} differs from the design's print mesh")
    return {"parts": rows, "differences": said}


def _checked_file(check: Callable, kind: str, parts: list[NamedPart], path: Path,
                  writer: Callable | None = None) -> dict:
    """A writer or kernel failure leaves this file unverified. Still check the other file."""
    try:
        if writer is not None:
            writer(parts, path)
        return check(parts, path)
    except Exception as exc:  # noqa: BLE001 - OCCT failures have no common exception type
        return {"parts": [], "differences": [f"{kind}: geometry could not be checked"],
                "exception": f"{kind}: {type(exc).__name__}: {str(exc)[:200]}"}


def _sentence(parts: list[NamedPart], said: list[str], incomplete: bool) -> str:
    if not said:
        what = "the part" if len(parts) == 1 else f"all {len(parts)} parts"
        return (f"The STEP and 3MF files were read back and match the design: {what}, sizes, "
                "volume and holes.")
    more = f" ({len(said) - 1} more)" if len(said) > 1 else ""
    if incomplete:
        return f"Hotend could not finish checking the exported files. {said[0]}{more}."
    return f"The exported files do not match the design. {said[0]}{more}."


def read_back(parts: list[NamedPart], job_dir: Path,
              interfaces: tuple[ReadBackInterface, ...] = ()) -> CheckResult:
    """For a split copy check the actual staged STEP. Always check the fresh 3MF."""
    folder = job_dir / FOLDER
    folder.mkdir(exist_ok=True)
    staged = job_dir / "staged.step"
    saved = staged.is_file()
    step = staged if saved else folder / "model.step"
    check = partial(check_step, interfaces=interfaces) if interfaces else check_step
    files = {"step": _checked_file(check, "STEP", parts, step, None if saved else write_step),
             "threemf": _checked_file(check_3mf, "3MF", parts, folder / "model.3mf", write_3mf)}
    row = _summary(parts, files)
    if reports := files["step"].get("interfaces"):
        row.data["step_interfaces"] = reports
        if row.data["formats"]["step"] == PASS:
            row.message += f" STEP interface results matched the build ({len(reports)} checked)."
            if unmet := sum(r["met"] is False for r in reports):
                row.message += f" The build and STEP both missed {unmet} of those targets."
    if saved and row.status == PASS:
        with step.open("rb") as stream:
            row.data["staged_step_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
    return row


def check_export(parts: list[NamedPart], folder: Path, artifacts: dict) -> CheckResult | None:
    """Read the actual requested files before handoff, including part-only exports.

    A previous full-version readback concerns different bytes. Bind this check to
    the files the core copies, without claiming to have checked STL geometry.
    """
    digests: dict[str, str] = {}
    for key, kind, check in (("step", "STEP", check_step), ("threemf", "3MF", check_3mf)):
        if key not in artifacts:
            continue
        path = folder / artifacts[key]
        report = _checked_file(check, kind, parts, path)
        if report["differences"] or len(report["parts"]) != len(parts):
            reason = (report["differences"] or [f"{kind}: not all parts were checked"])[0]
            return CheckResult(CHECK_ID, FAIL, ERROR, f"Export stopped. {reason}.", None,
                               {"differences": [reason], "could_not_run": "exception" in report})
        with path.open("rb") as stream:
            digests[key] = hashlib.file_digest(stream, "sha256").hexdigest()
    if not digests:
        return None
    return CheckResult(CHECK_ID, PASS, ERROR, "The requested CAD files match the selected parts.",
                       None, {"sha256": digests, "differences": []})


def judge(parts: list[NamedPart], step: Path, mesh: Path) -> CheckResult:
    """The row for a STEP and a 3MF file that claim to hold `parts`."""
    files = {"step": _checked_file(check_step, "STEP", parts, step),
             "threemf": _checked_file(check_3mf, "3MF", parts, mesh)}
    return _summary(parts, files)


def _summary(parts: list[NamedPart], files: dict[str, dict]) -> CheckResult:
    said = [line for file in files.values() for line in file["differences"]]
    errors = [file["exception"] for file in files.values() if "exception" in file]
    data = {
        "formats": {key: "unverified" if "exception" in report else
                    FAIL if report["differences"] else PASS for key, report in files.items()},
        "step": files["step"]["parts"],
        "threemf": files["threemf"]["parts"],
        "differences": said[:MAX_DIFFERENCES],
        "more_differences": max(0, len(said) - MAX_DIFFERENCES),
    }
    if errors:
        data.update(could_not_run=True, exception="\n".join(errors))
    message = _sentence(parts, said, bool(errors))
    if said:
        for key, label in (("step", "STEP"), ("threemf", "3MF")):
            if data["formats"][key] == PASS:
                message += f" The {label} matches the design."
    return CheckResult(CHECK_ID, FAIL if said else PASS, ERROR, message, None, data)
