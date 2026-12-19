"""Line occupancy on built solids in world coordinates."""

import json
import math

import pytest
from build123d import Box, Compound, Cylinder, Pos, Sphere
from conftest import prepare_job, run_worker

from hotend_engine.measure import run_queries
from hotend_engine.parts import NamedPart, save_parts


def part(shape, name="body"):
    return NamedPart(name, shape, "#4c78a8")


def query(start=(-10, 0, 0), end=(10, 0, 0), **kwargs):
    return {"kind": "segment", "start": start, "end": end, **kwargs}


def spans(row):
    assert row["ok"], row
    assert len(json.dumps(row)) < 1500
    return [(s["start_mm"], s["end_mm"], s["parts"]) for s in row["intervals"]]


def test_real_assembly_wall_thickness_bore_and_insert(tmp_path):
    # The X probe crosses the cylinder seams. A shaft in the bore must not
    # hide the bore when asking specifically about the sleeve.
    sleeve = Cylinder(5, 12) - Cylinder(3, 16)
    parts = [part(sleeve, "sleeve"), part(Cylinder(2.7, 14), "pin")]
    axial = query([0, 0, -8], [0, 0, 8], expect="void")
    job_dir = prepare_job(tmp_path / "measure", {
        "op": "measure", "protocol": 0, "queries": [query(), axial, axial | {"part": "sleeve"}],
    })
    save_parts(parts, job_dir)
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    cross, assembled, bore = job.result["results"]
    assert spans(cross) == [
        (0, 5, []), (5, 7, ["sleeve"]), (7, 7.3, []), (7.3, 12.7, ["pin"]),
        (12.7, 13, []), (13, 15, ["sleeve"]), (15, 20, []),
    ]
    assert cross["length_mm"] == 20 and "matches" not in cross
    assert cross["material_mm"] == 9.4 and cross["void_mm"] == 10.6
    assert spans(assembled) == [(0, 1, []), (1, 15, ["pin"]), (15, 16, [])]
    assert assembled["matches"] is False
    assert spans(bore) == [(0, 16, [])] and bore["matches"] is True


def test_interior_is_not_inferred_from_endpoints_or_scheduled_samples():
    # A 20 micron web across an otherwise open channel, away from its midpoint.
    web = Pos(2.127, 0, 0) * Box(0.02, 5, 5)
    body = Box(40, 10, 10) - Box(42, 4, 4) + web
    (row,) = run_queries([part(body)], (query(expect="void"),))
    assert spans(row) == [(0, 12.117, []), (12.117, 12.137, ["body"]), (12.137, 20, [])]
    assert row["matches"] is False and row["material_mm"] == 0.02
    cavity = Box(30, 20, 20) - Pos(-4, 0, 0) * Sphere(1)
    (row,) = run_queries([part(cavity)], (query(expect="material"),))
    assert spans(row) == [(0, 5, ["body"]), (5, 7, []), (7, 20, ["body"])]
    assert row["matches"] is False and row["void_mm"] == 2


def test_clipped_oblique_reverse_and_fully_buried():
    parts = [part(Pos(20, -8, 4) * Box(6, 12, 10))]
    a, b = (20, -8, 4), (26, 0, 4)
    row, reverse, inside = run_queries(parts, (
        query(a, b), query(b, a), query(a, (21, -7, 5), expect="material"),
    ))
    assert spans(row) == [(0, 5, ["body"]), (5, 10, [])]
    assert spans(reverse) == [(0, 5, []), (5, 10, ["body"])]
    assert spans(inside) == [(0, round(math.sqrt(3), 6), ["body"])]
    assert inside["expect"] == "material" and inside["matches"] is True


def test_overlaps_count_once_and_disconnected_solids_keep_their_part_name():
    split = Compound([Pos(-4, 0, 0) * Box(4, 4, 4), Pos(4, 0, 0) * Box(4, 4, 4)])
    parts = [part(split), part(Box(6, 4, 4), "link")]
    row, joined = run_queries(parts, (query(), query((-5, 0, 0), (5, 0, 0), expect="material")))
    assert spans(row) == [
        (0, 4, []), (4, 7, ["body"]), (7, 8, ["body", "link"]), (8, 12, ["link"]),
        (12, 13, ["body", "link"]), (13, 16, ["body"]), (16, 20, []),
    ]
    assert row["material_mm"] == 12 and row["void_mm"] == 8
    assert joined["matches"] is True


def test_stack_contact_is_visible_but_does_not_prove_continuous_material():
    parts = [part(Pos(i, 0, 0) * Box(4, 4, 4), name) for i, name in [(-2, "a"), (2, "b")]]
    stack, touching = run_queries(parts, (query(), query((-1, 0, 0), (1, 0, 0), expect="material")))
    assert spans(stack) == [(0, 6, []), (6, 10, ["a"]), (10, 14, ["b"]), (14, 20, [])]
    assert not touching["ok"] and "boundary" in touching["error"]


@pytest.mark.parametrize(("shape", "start", "end"), [
    (Sphere(5), (-8, 5, 0), (8, 5, 0)),      # tangent
    (Box(10, 10, 10), (-2, 5, 0), (3, 5, 0)),  # along a face, no isolated crossings
    (Box(10, 10, 10), (-8, 5, 0), (9, 5, 0)),  # along part of a face
    (Box(10, 10, 10), (-5, 0, 0), (2, 0, 0)),  # start on surface
    (Box(10, 10, 10), (8, 0, 0), (5, 0, 0)),   # end on surface
    (Box(10, 10, 10), (-9, -9, 0), (9, 9, 0)),  # coincident edge crossings
    (Box(8e-7, 10, 10), (-3, 0, 0), (4, 0, 0)),  # sub-resolution wall
])
def test_ambiguous_segments_never_certify_material_or_void(shape, start, end):
    rows = run_queries([part(shape)], tuple(query(start, end, expect=e) for e in ("material", "void")))
    assert all(not row["ok"] and "matches" not in row for row in rows)


def test_no_rounded_away_assembly_gap():
    parts = [part(Pos(i, 0, 0) * Box(4, 4, 4), name) for i, name in [(-2, "a"), (2.0000003, "b")]]
    (row,) = run_queries(parts, (query((-1, 0, 0), (1, 0, 0), expect="material"),))
    assert not row["ok"] and "resolve" in row["error"]


def test_invalid_and_oversized_queries_do_not_affect_neighbours():
    model = [part(Pos(i, 0, 0) * Box(0.5, 2, 2), f"p{i}") for i in range(16)]
    malformed = [
        {"kind": "segment"}, query(start=(1, 2)), query(start="xyz"),
        query(end=(1, True, 0)), query(end=(math.nan, 0, 0)), query(end=(math.inf, 0, 0)),
        query(start=(0, 0, 0), end=(0, 0, 0)), query(start=(10**100, 1, 1)),
        query(expect="empty"), query(expect=None), query(part="missing"), query(part=None),
        query(except_part="p2"), query(end=(17, 0, 0)),  # a result too large for the gateway
    ]
    *errors, small = run_queries(model, (*malformed, query(part="p2")))
    assert all(not row["ok"] and "matches" not in row for row in errors)
    assert "too complex" in errors[-1]["error"]
    assert spans(small) == [(0, 11.75, []), (11.75, 12.25, ["p2"]), (12.25, 20, [])]


@pytest.mark.parametrize(("method", "result"), [
    ("IsDone", False), ("WParameter", math.nan), ("NbPnt", 0), ("NbPnt", 9999),
])
def test_incomplete_kernel_results_cannot_clear_a_path(monkeypatch, method, result):
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector

    parts = [part(Pos(2, 0, 0) * Box(1, 1, 1))]
    monkeypatch.setattr(IntCurvesFace_ShapeIntersector, method, lambda *_: result)
    row, other = run_queries(parts, (query(expect="void"), {"kind": "volume"}))
    assert not row["ok"] and "matches" not in row
    assert other["ok"] and other["volume"] == 1


def test_unavailable_shell_distance_does_not_confirm_clearance(monkeypatch):
    from OCP.BRepExtrema import BRepExtrema_DistShapeShape

    monkeypatch.setattr(BRepExtrema_DistShapeShape, "IsDone", lambda *_: False)
    parts = [part(Cylinder(4, 10) - Cylinder(2, 14))]
    (row,) = run_queries(parts, (query((0, 0, -8), (0, 0, 8), expect="void"),))
    assert not row["ok"] and "matches" not in row


def test_inconsistent_crossing_cannot_override_actual_solid(monkeypatch):
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.IntCurveSurface import IntCurveSurface_In

    monkeypatch.setattr(IntCurvesFace_ShapeIntersector, "Transition", lambda *_: IntCurveSurface_In)
    (row,) = run_queries([part(Box(6, 6, 6))], (query(expect="void"),))
    assert not row["ok"] and "inconsistent" in row["error"]


def test_complexity_budget_applies_to_the_selection(monkeypatch):
    from hotend_engine import segment

    monkeypatch.setattr(segment, "_MAX_FACES", 8)
    parts = [part(Box(2, 2, 2)), part(Pos(5, 0, 0) * Box(2, 2, 2), "other")]
    whole, one = run_queries(parts, (query(), query(part="other")))
    assert not whole["ok"] and "too complex" in whole["error"]
    assert spans(one) == [(0, 14, []), (14, 16, ["other"]), (16, 20, [])]
