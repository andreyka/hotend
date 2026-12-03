"""Region test pieces: a small region of a part, printed alone before the whole part, to try
an opening whose numbers rest on a guess (docs/PROTOCOL.md section 4.1, `TEST_PIECES`).

A script declares the regions as a literal (`hotend_fit.contract.parse_test_pieces`). After
the build and its checks, the worker cuts each piece here from the solids it has rebuilt
itself; no script code runs.

**The region.** A `box` is taken as declared, in the part's model frame. For `around`
(`<component>.<feature>`) it is the bounding box of the feature's
opening, with its clear zone, in the component's frame where its pocket is placed, grown by
the `margin` across the feature's face and running along the face's normal through the
whole part. The opening's own outline grown by the margin is therefore inside the region by
construction.

**The piece** is the part inside the region. It is offered only when it passes three checks;
a piece that fails one is kept out of the files and carries the reason, and the build gets a
`test_piece` row of severity `warning`, a note. A test piece never holds the model back: a
region `around` a device the build did not use, a feature the device does not have or a
feature the build did not use is such a piece too, with that reason.

- One solid: the region cuts the part into exactly one piece.
- It stands flat: first the way the whole part prints (its `PRINT` up, else the orientation
  print preparation chooses for it), so that the opening prints the same way as in the full
  print; accepted when at least `MIN_STAND_AREA_MM2` lies flat on the bed and its height is
  at most `TIP_FREE_RATIO` times the square root of that area (prepare.py's tipping rule).
  Otherwise the best orientation for the piece alone, under the same rule, and the piece
  says it is printed another way up than the full part.
- The opening is whole, with room round it: through the region's thinnest side (`box`) or
  along the face's normal (`around`) the part is cut at the depth where the piece has the
  most material (the wall's middle). Every hole of that section of the whole part that
  reaches into the region must lie inside the region shrunk by the margin less
  `EDGE_SLACK_MM`; a hole that reaches the region's edge means the region cuts through an
  opening.

The pieces that pass are written as `test_pieces.brep` and `test_pieces.json`, in the form
of `model.brep` and `model.parts.json`; a piece is named `<part>_<region>` and its print
notes carry the orientation it was judged in, so print preparation lays it out that way.
"""

from __future__ import annotations

import math
import sys
import traceback
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

BREP_NAME = "test_pieces.brep"
INDEX_NAME = "test_pieces.json"
CHECK_ID = "test_piece"
# A hole may come this much closer to the region's edge than the margin (design choice: a
# rounded corner or a clearance should not turn a region that was drawn with the margin
# into a refusal).
EDGE_SLACK_MM = 0.5
# Depths at which the piece is cut to find the wall's middle.
SECTION_SAMPLES = 15
# A depth counts as the wall when its section has at least this share of the largest one.
WALL_SHARE = 0.9


@dataclass
class TestPiece:
    """One declared region and what became of it."""

    __test__ = False  # not a pytest class

    name: str
    part: str
    label: str
    tests: list[str]
    shape: Any = None
    volume: float = 0.0
    contact_mm2: float = 0.0
    up: tuple[float, float, float] | None = None
    same_orientation: bool = False
    reason: str = ""
    color: str = "#888888"
    region: dict = field(default_factory=dict)

    @property
    def piece(self) -> str:
        return f"{self.part}_{self.name}"

    @property
    def ok(self) -> bool:
        return self.shape is not None and not self.reason

    def to_json(self) -> dict:
        return {
            "name": self.name, "piece": self.piece, "label": self.label, "part": self.part,
            "tests": list(self.tests), "volume": round(self.volume, 6),
            "contact_mm2": round(self.contact_mm2, 6),
            "same_orientation": self.same_orientation,
            "up": None if self.up is None else [round(float(v), 6) for v in self.up],
            "ok": self.ok, "reason": self.reason,
        }

    def note(self) -> dict:
        """The `test_piece` check row of a piece that is not offered."""
        said = self.label or self.name
        return {
            "id": CHECK_ID, "status": "warn", "severity": "warning",
            "message": f"The test piece '{said}' of '{self.part}' is not offered: {self.reason}.",
            "part": self.part,
            "data": {"piece": self.name, "reason": self.reason},
        }


class Refused(Exception):
    """A piece that is not offered, with the reason a person reads."""


def _tests_of(declared: Any) -> list[str]:
    """The names a piece tries: as declared, else the question of the feature it is around
    (one id), else none."""
    from .model import piece_question_id

    if declared.tests is not None:
        return list(declared.tests)
    return [piece_question_id(declared.around)] if declared.around else []


def _box(low: np.ndarray, high: np.ndarray) -> Any:
    from build123d import Box, Pos

    size = high - low
    return Pos(*((low + high) / 2)) * Box(*size)


def _region(declared: Any, part: Any, ctx: Any) -> tuple[Any, np.ndarray, np.ndarray, int]:
    """(placement of the region's frame in the model, low and high corner in that frame,
    the axis the opening runs along)."""
    from build123d import Location

    from .context import MissingFit

    if declared.box is not None:
        center = np.array(declared.box.center, dtype=float)
        size = np.array(declared.box.size, dtype=float)
        return Location(), center - size / 2, center + size / 2, int(np.argmin(size))
    from hotend_fit.components import FACES

    component_id, feature_id = declared.around.split(".", 1)
    if isinstance(ctx.fit, MissingFit) or component_id not in ctx.fit.components:
        raise Refused(f"the build did not use the device '{component_id}'")
    component = ctx.fit.components[component_id]
    if feature_id not in component.features:
        raise Refused(f"the device '{component_id}' has no feature '{feature_id}'")
    if feature_id not in component.used_features:
        raise Refused(f"the build did not use the feature '{feature_id}' of '{component_id}'; "
                      f"take it with ctx.component('{component_id}').feature('{feature_id}') "
                      "and cut its opening")
    feature = component.features[feature_id]
    placed = [pocket for pocket in ctx.fit.pockets
              if pocket.reference is component.reference and pocket.at is not None]
    if not placed:
        raise Refused(f"the {component.said_name} is not placed with a pocket, so the region "
                      f"round its {feature.said_label} has no place")
    at = placed[0].at
    kept = len(component.clearances)
    try:
        opening = feature.opening(ctx, "loose")
    finally:
        del component.clearances[kept:]  # the region took no clearance of the build's own
    bound = opening.bounding_box()
    low, high = np.array(tuple(bound.min), dtype=float), np.array(tuple(bound.max), dtype=float)
    axis = FACES[feature.face][0]
    across = [index for index in range(3) if index != axis]
    low[across] -= declared.margin
    high[across] += declared.margin
    local = at.inverse() * part.shape
    box = local.bounding_box()
    low[axis] = tuple(box.min)[axis] - 1.0
    high[axis] = tuple(box.max)[axis] + 1.0
    return at, low, high, axis


def _plane(axis: int, depth: float) -> Any:
    from build123d import Plane

    origin = [0.0, 0.0, 0.0]
    origin[axis] = depth
    normal = [0.0, 0.0, 0.0]
    normal[axis] = 1.0
    return Plane(origin=tuple(origin), z_dir=tuple(normal))


def _section_faces(shape: Any, axis: int, depth: float) -> list:
    cut = shape.intersect(_plane(axis, depth))
    return [face for item in (cut or []) for face in item.faces()]


def _wall_depth(piece: Any, axis: int, low: float, high: float) -> float:
    """The depth along `axis` where the piece has the most material: the middle of the
    depths whose section has at least WALL_SHARE of the largest."""
    box = piece.bounding_box()
    start = max(low, tuple(box.min)[axis])
    end = min(high, tuple(box.max)[axis])
    step = (end - start) / (SECTION_SAMPLES + 1)
    depths = [start + step * (index + 1) for index in range(SECTION_SAMPLES)]
    areas = [sum(float(face.area) for face in _section_faces(piece, axis, depth))
             for depth in depths]
    best = max(areas)
    if best <= 0:
        return (start + end) / 2
    wall = [depth for depth, area in zip(depths, areas, strict=True) if area >= WALL_SHARE * best]
    return wall[len(wall) // 2]


def _check_openings(local: Any, piece: Any, axis: int, low: np.ndarray, high: np.ndarray,
                    margin: float, part_name: str) -> None:
    """Refuse a region that cuts through an opening of the part (module doc)."""
    depth = _wall_depth(piece, axis, low[axis], high[axis])
    across = [index for index in range(3) if index != axis]
    room = max(0.0, margin - EDGE_SLACK_MM)
    for face in _section_faces(local, axis, depth):
        for wire in face.inner_wires():
            bound = wire.bounding_box()
            hole_low = np.array(tuple(bound.min))[across]
            hole_high = np.array(tuple(bound.max))[across]
            if np.any(hole_high <= low[across]) or np.any(hole_low >= high[across]):
                continue  # a hole of the part outside the region
            if np.any(hole_low < low[across] + room - 1e-6) or np.any(
                    hole_high > high[across] - room + 1e-6):
                raise Refused(
                    f"the region cuts through an opening of '{part_name}' or leaves less "
                    f"than {margin:g} mm round it; grow the region or move it")


def _flat(measures: dict) -> bool:
    from .prepare import MIN_STAND_AREA_MM2, TIP_FREE_RATIO

    contact = measures["contact"]
    return (contact >= MIN_STAND_AREA_MM2
            and measures["height"] / math.sqrt(contact) <= TIP_FREE_RATIO + 1e-9)


def _full_up(part: Any, model: Any, tessellation: Any) -> np.ndarray:
    """The way the whole part prints: its PRINT up, else the orientation print preparation
    chooses for it."""
    from .prepare import DEFAULT_MAX_OVERHANG_DEG, PartGeometry, choose_orientation

    hints = model.print_hints.parts if model.print_hints else {}
    if part.name in hints:
        up = np.array(hints[part.name].vector, dtype=float)
        return up / np.linalg.norm(up)
    mesh = tessellation.meshes.get(part.name) if tessellation is not None else None
    return choose_orientation(PartGeometry(part, mesh), DEFAULT_MAX_OVERHANG_DEG).up


def _stand(piece: TestPiece, part: Any, model: Any, tessellation: Any) -> None:
    from .parts import NamedPart
    from .prepare import (
        DEFAULT_MAX_OVERHANG_DEG,
        PartGeometry,
        choose_orientation,
        overhang_threshold,
    )

    geometry = PartGeometry(NamedPart(piece.piece, piece.shape, piece.color), None)
    up = _full_up(part, model, tessellation)
    measures = geometry.measure(up, overhang_threshold(DEFAULT_MAX_OVERHANG_DEG))
    if _flat(measures):
        piece.up, piece.same_orientation = tuple(float(v) for v in up), True
        piece.contact_mm2 = measures["contact"]
        return
    choice = choose_orientation(geometry, DEFAULT_MAX_OVERHANG_DEG)
    if not _flat(choice.measures):
        raise Refused(f"the piece of '{part.name}' has no flat face that it stands on steadily "
                      "in any orientation; grow the region")
    piece.up, piece.same_orientation = tuple(float(v) for v in choice.up), False
    piece.contact_mm2 = choice.measures["contact"]


def _cut(piece: TestPiece, declared: Any, part: Any, model: Any, ctx: Any,
         tessellation: Any) -> None:
    at, low, high, axis = _region(declared, part, ctx)
    local = at.inverse() * part.shape
    inside = local & _box(low, high)
    solids = list(inside.solids()) if inside is not None else []
    solids = [solid for solid in solids if float(solid.volume) > 1e-6]
    piece.region = {"low": [float(v) for v in low], "high": [float(v) for v in high],
                    "axis": axis}
    if not solids:
        raise Refused(f"the region does not reach '{part.name}'")
    if len(solids) > 1:
        raise Refused(f"the region cuts '{part.name}' into {len(solids)} pieces; move or grow it")
    _check_openings(local, solids[0], axis, low, high, declared.margin, part.name)
    piece.shape = at * solids[0]
    piece.volume = float(piece.shape.volume)
    _stand(piece, part, model, tessellation)


def cut_pieces(model: Any, parts: list, ctx: Any, tessellation: Any = None) -> list[TestPiece]:
    """Every TEST_PIECES region of `model` cut from `parts` and checked (module doc)."""
    if model.test_pieces is None:
        return []
    by_name = {part.name: part for part in parts}
    pieces = []
    for name, declared in model.test_pieces.pieces.items():
        part = by_name[declared.part]
        piece = TestPiece(name, declared.part, declared.label, _tests_of(declared),
                          color=part.color)
        try:
            _cut(piece, declared, part, model, ctx, tessellation)
        except Refused as refusal:
            piece.reason, piece.shape = str(refusal), None
        except Exception as exc:  # noqa: BLE001 - a test piece never holds the model back
            traceback.print_exc(file=sys.stderr)
            piece.shape = None
            piece.reason = f"Hotend could not cut it ({type(exc).__name__}: {str(exc)[:200]})"
        pieces.append(piece)
    return pieces


def save_pieces(pieces: list[TestPiece], job_dir: Path) -> bool:
    """Write the pieces that are offered as test_pieces.brep and test_pieces.json; False
    when there is none."""
    from .parts import NamedPart, save_parts

    offered = [piece for piece in pieces if piece.ok]
    if not offered:
        return False
    notes = {"orientations": {piece.piece: list(piece.up) for piece in offered}, "fits": []}
    save_parts([NamedPart(piece.piece, piece.shape, piece.color) for piece in offered],
               job_dir, notes, brep_name=BREP_NAME, index_name=INDEX_NAME)
    return True
