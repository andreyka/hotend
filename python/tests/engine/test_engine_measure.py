"""The `measure` op's selectors and distances, in process (the op through the worker is in
test_engine_worker_ops.py)."""

from __future__ import annotations

import base64
import json

import numpy as np
import pytest
from build123d import Align, Box, Cone, Cylinder, Pos, Sphere, fillet

from hotend_engine.measure import bore_inventory, run_queries
from hotend_engine.parts import NamedPart
from hotend_engine.tessellate import _transform, mesh_edges, tessellate

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)


def part(shape, name: str = "p") -> NamedPart:
    return NamedPart(name, shape, "#4c78a8")


def mesh_json_edges(shape) -> list[np.ndarray]:
    """The polyline of every edge of mesh.json, in mesh.json's order, in world coordinates."""
    tessellation = tessellate([part(shape)])
    assert tessellation.meshes["p"].edge_map_ok
    node = tessellation.viewer["shapes"]["parts"][0]
    rotation, translation = _transform(node.get("loc"))
    instance = tessellation.viewer["instances"][node["shape"]["ref"]]

    def decode(key: str, dtype: str) -> np.ndarray:
        return np.frombuffer(base64.b64decode(instance[key]["buffer"]), dtype=dtype)

    segments = decode("edges", "<f4").reshape(-1, 2, 3).astype(float) @ rotation.T + translation
    polylines, start = [], 0
    for count in decode("segments_per_edge", "<i4"):
        polylines.append(segments[start:start + count].reshape(-1, 3))
        start += count
    return polylines


def distance(parts: list[NamedPart], a: dict, b: dict) -> dict:
    (answer,) = run_queries(parts, ({"kind": "distance", "a": a, "b": b},))
    return answer


# name -> (shape, edges in mesh.json, edges build123d's shape.edges() lists)
SHAPES = {
    "box": (lambda: Box(10, 10, 10), 12, 12),
    "sphere": (lambda: Sphere(5), 3, 1),
    "cone": (lambda: Cone(5, 0, 8), 3, 2),
    "filleted box": (lambda: fillet(Box(30, 20, 10, align=BOTTOM).edges(), 2), 56, 48),
    "box with ball": (lambda: Box(30, 20, 10, align=BOTTOM) + Pos(0, 0, 10) * Sphere(4), 15, 14),
}


@pytest.mark.parametrize("name", SHAPES)
def test_an_edge_index_selects_the_edge_mesh_json_shows_under_that_index(name):
    """mesh.json numbers the degenerate edges build123d's `shape.edges()` drops (sphere
    poles, cone tips, the corner patches of a filleted box). An index picked in the viewer
    must measure that very edge, whatever comes before it in the list."""
    make, in_mesh, in_build123d = SHAPES[name]
    shape = make()
    polylines = mesh_json_edges(shape)
    assert len(polylines) == len(mesh_edges(shape)) == in_mesh
    assert len(shape.edges()) == in_build123d
    degenerate = 0
    for index, polyline in enumerate(polylines):
        middle = [float(c) for c in polyline[len(polyline) // 2]]
        answer = distance([part(shape)], {"part": "p", "edge": index}, {"point": middle})
        if answer["ok"]:
            # a point of mesh.json's edge i lies on the edge that index i selects
            assert answer["distance"] == pytest.approx(0.0, abs=1e-3), (index, answer)
        else:
            assert "degenerate edge" in answer["error"], answer
            degenerate += 1
    # every index of mesh.json is answered: none is refused as out of range
    assert degenerate == in_mesh - in_build123d
    beyond = distance([part(shape)], {"part": "p", "edge": in_mesh}, {"point": [0, 0, 0]})
    assert not beyond["ok"] and f"0 to {in_mesh - 1}" in beyond["error"]


def test_a_part_buried_in_another_part_is_not_reported_as_apart():
    block, core = part(Box(30, 30, 30), "block"), part(Box(5, 5, 5), "core")
    answer = distance([block, core], {"part": "block"}, {"part": "core"})
    # The boundaries are 12.5 mm apart; the parts occupy the same space.
    assert answer["ok"] and answer["distance"] == 0.0 and answer["inside"] is True
    assert answer["overlap_volume"] == pytest.approx(125.0)
    swapped = distance([block, core], {"part": "core"}, {"part": "block"})
    assert swapped["distance"] == 0.0 and swapped["overlap_volume"] == pytest.approx(125.0)
    # Partly overlapping parts: the boundaries cross (distance 0 anyway), the overlap is given.
    shifted = part(Pos(14, 0, 0) * Box(5, 5, 5), "core")
    crossing = distance([block, shifted], {"part": "block"}, {"part": "core"})
    assert crossing["distance"] == 0.0 and crossing["overlap_volume"] == pytest.approx(3.5 * 25)


def test_a_point_face_or_edge_inside_a_parts_material_is_at_distance_zero():
    block, core = part(Box(30, 30, 30), "block"), part(Box(5, 5, 5), "core")
    inside = distance([block], {"part": "block"}, {"point": [0, 0, 5]})
    assert inside["ok"] and inside["distance"] == 0.0 and inside["inside"] is True
    assert distance([block], {"point": [0, 0, 5]}, {"part": "block"})["inside"] is True
    face = distance([block, core], {"part": "block"}, {"part": "core", "face": 0})
    assert face["distance"] == 0.0 and face["inside"] is True
    edge = distance([block, core], {"part": "core", "edge": 0}, {"part": "block"})
    assert edge["distance"] == 0.0 and edge["inside"] is True


def test_distances_outside_the_material_are_unchanged():
    block = part(Box(30, 30, 30), "block")
    far = part(Pos(40, 0, 0) * Box(10, 10, 10), "far")
    apart = distance([block, far], {"part": "block"}, {"part": "far"})
    assert apart["distance"] == pytest.approx(20.0) and apart["inside"] is False
    assert "overlap_volume" not in apart
    above = distance([block], {"part": "block"}, {"point": [0, 0, 40]})
    assert above["distance"] == pytest.approx(25.0) and above["inside"] is False
    on_surface = distance([block], {"part": "block"}, {"point": [0, 0, 15]})
    assert on_surface["distance"] == pytest.approx(0.0, abs=1e-9)
    assert on_surface["inside"] is False
    # Touching parts share no volume: contact, not overlap.
    resting = part(Pos(0, 0, 20) * Box(10, 10, 10), "far")
    touching = distance([block, resting], {"part": "block"}, {"part": "far"})
    assert touching["distance"] == pytest.approx(0.0, abs=1e-9) and touching["inside"] is False
    # Between a face and a point nothing is classified: the kernel's distance stands.
    to_face = distance([block], {"part": "block", "face": 0}, {"point": [0, 0, 0]})
    assert to_face["distance"] == pytest.approx(15.0) and "inside" not in to_face
    two_points = distance([block], {"point": [0, 0, 0]}, {"point": [3, 4, 0]})
    assert two_points["distance"] == pytest.approx(5.0) and "inside" not in two_points


@pytest.mark.parametrize(("plane", "index"), [("XY", 2), ("XZ", 1), ("YZ", 0)])
@pytest.mark.parametrize("offset", [-7, 7])
def test_section_offsets_are_world_coordinates(plane, index, offset):
    center = [0, 0, 0]
    center[index] = offset
    block = part(Pos(*center) * Box(4, 4, 4))
    query = {"kind": "section", "plane": plane, "offset": offset}
    cut, missed = run_queries([block], (query, {**query, "offset": -offset}))
    assert cut["ok"] and cut["area"] == pytest.approx(16)
    assert cut["parts"][0]["bbox"]["min"][index] == pytest.approx(offset)
    assert missed["ok"] and missed["area"] == 0


def test_holes_are_measured_in_one_part_even_when_assembled():
    plate = Box(40, 20, 10) - Pos(9, 3, 0) * Cylinder(2, 12)
    plate -= Pos(-9, 3, 5) * Cylinder(3, 8)
    pin = Pos(9, 3, 0) * Cylinder(1.9, 12)
    query = {"kind": "holes"}
    missing, measured, solid = run_queries(
        [part(plate, "plate"), part(pin, "pin")],
        (query, {**query, "part": "plate"}, {**query, "part": "pin"}),
    )
    assert not missing["ok"] and "part" in missing["error"]
    assert measured["ok"] and measured["part"] == "plate"
    assert measured["holes"] == [
        {"center": [9, 3, 0], "axis": [0, 0, 1], "diameter": 4, "length": 10, "through": True},
        {"center": [-9, 3, 3], "axis": [0, 0, 1], "diameter": 6, "length": 4, "through": False},
    ]
    assert solid["ok"] and solid["holes"] == []


def test_initial_inventory_bounds_work_and_omits_failed_scans(monkeypatch):
    from hotend_engine import readback

    plate = Box(20, 20, 4) - Pos(5, -2, 0) * Cylinder(2, 6)
    parts = [part(plate, str(i)) for i in range(12)]
    summaries = [{"name": p.name, "faces": 7, "solids": 1} for p in parts]
    summaries[0]["faces"] = 801
    summaries[1]["solids"] = 2
    original = readback.holes
    calls = []

    def scan(shape):
        calls.append(shape)
        if len(calls) == 1:
            raise RuntimeError("inconclusive")
        return original(shape)

    monkeypatch.setattr(readback, "holes", scan)
    result = bore_inventory(parts, summaries)
    assert len(calls) == 8
    assert [r["name"] for r in result] == [str(i) for i in range(3, 10)]
    assert result[0]["holes"][0]["center"] == [5, -2, 0]
    assert result[0]["more_holes"] == 0
    summaries[2]["faces"] = 799
    result = bore_inventory(parts, summaries)
    assert [r["name"] for r in result] == ["2"]


def test_hole_pages_are_bounded_and_share_a_scan_only_within_one_request(monkeypatch):
    from hotend_engine import readback

    original = readback.holes
    scans = []

    def scan(shape):
        scans.append(shape)
        return original(shape)

    monkeypatch.setattr(readback, "holes", scan)
    shape = Box(40, 10, 6)
    for x in range(-15, 16, 5):
        shape -= Pos(x, 0, 0) * Cylinder(1, 10)
    query = {"kind": "holes"}
    start, end = run_queries([part(shape)], (query, {**query, "start": 6}))
    assert start["ok"] and len(json.dumps(start)) < 1500
    assert start["more_holes"] == 1 and start["next_start"] == 6
    assert end["ok"] and end["more_holes"] == 0 and end["next_start"] is None
    assert [h["center"][0] for h in start["holes"] + end["holes"]] == list(range(-15, 16, 5))
    assert len(scans) == 1
    (empty,) = run_queries([part(Box(5, 5, 5))], (query,))
    assert len(scans) == 2 and empty["holes"] == []


@pytest.mark.parametrize("start", [-1, 1.2, True, "0"])
def test_bad_hole_start_does_not_break_other_queries(start):
    bad, good = run_queries([part(Box(1, 2, 3))], (
        {"kind": "holes", "start": start}, {"kind": "bbox"},
    ))
    assert not bad["ok"] and "start" in bad["error"]
    assert good["ok"] and good["size"] == [1, 2, 3]
