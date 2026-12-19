"""Finite shaft gauges in world coordinates, independent of the model script."""

import json
import math

import pytest
from build123d import Box, Cylinder, Plane, Pos
from conftest import prepare_job, run_worker

from hotend_engine.measure import run_queries
from hotend_engine.parts import NamedPart, save_parts


def part(name, shape):
    return NamedPart(name, shape, "#aaaaaa")


def query(**opts):
    return {"kind": "shaft_clearance", "start": [0, 0, -6], "end": [0, 0, 6],
            "diameter_mm": 4, **opts}


def test_shaft_clips_unrelated_part_despite_clear_axis_and_correct_bores(tmp_path):
    boss = Cylinder(5, 2) - Cylinder(2.3, 4)
    parts = [part("left", Pos(Z=-4) * boss), part("right", Pos(Z=4) * boss),
             part("fin", Pos(2.4, 0, 1) * Box(1, 1, 0.05))]
    line = {"kind": "segment", "start": [0, 0, -6], "end": [0, 0, 6], "expect": "void"}
    job = prepare_job(tmp_path / "job", {
        "op": "measure", "protocol": 0, "queries": [
            line, query(), query(part="left", radial_gap_mm=0.25),
            query(diameter_mm=3.6, radial_gap_mm=0.15),
            query(diameter_mm=3.6, radial_gap_mm=0.05),
        ],
    })
    save_parts(parts, job)
    built = run_worker(job)
    assert built.returncode == 0, built.stderr
    air, blocked, bore, tight, clear = built.result["results"]
    assert air["matches"] is True
    assert blocked["status"] == "blocked" and blocked["checked_parts"] == 3
    hit, = blocked["hits"]
    assert hit["part"] == "fin" and hit["overlap_mm3"] > 0
    assert [hit["first_mm"], hit["last_mm"]] == pytest.approx([6.975, 7.025])
    assert bore["status"] == "clear" and bore["checked_parts"] == 1
    assert tight["status"] == "tight" and tight["hits"][0]["part"] == "fin"
    assert clear["status"] == "clear" and not clear["hits"]


def test_flat_ends_boundary_contact_and_buried_cylinder():
    parts = [part("sleeve", Cylinder(7, 6) - Cylinder(2, 8)),
             part("stop", Pos(Z=7) * Box(5, 5, 2))]
    just, tight, buried = run_queries(parts, (query(), query(radial_gap_mm=0.1),
        query(start=[0, 0, 6.2], end=[0, 0, 7.8])))
    assert just["status"] == "clear"
    assert tight["status"] == "tight" and len(tight["hits"]) == 1
    assert tight["hits"][0]["part"] == "sleeve"
    assert buried["status"] == "blocked"
    assert buried["hits"][0]["overlap_mm3"] == pytest.approx(math.pi * 4 * 1.6)


def test_arbitrary_world_axis_and_reversed_distances():
    frame = Plane(origin=(5, 2, -1), z_dir=(3, 4, 0))
    shape = frame.location * (Pos(Z=2) * Box(5, 5, 1))
    a, b = (5, 2, -1), (11, 10, -1)
    forward, reverse = run_queries([part("web", shape)],
                                   (query(start=a, end=b), query(start=b, end=a)))
    assert forward["length_mm"] == 10
    for sample, expected in [(forward, 1.5), (reverse, 7.5)]:
        hit, = sample["hits"]
        assert hit["first_mm"] == pytest.approx(expected)
        assert hit["last_mm"] == pytest.approx(expected + 1)
        assert hit["overlap_mm3"] == pytest.approx(math.pi * 4)


def test_unresolved_geometry_never_looks_clear(monkeypatch):
    from hotend_engine import shaft

    def fail(*args, **kwargs):
        raise RuntimeError("incomplete solid boolean")

    monkeypatch.setattr(shaft, "boolean_solids", fail)
    parts = [part("block", Box(10, 10, 10))]
    bad = [query(start=[0, 0, -6], end=[0, 0, -6]), query(diameter_mm=0),
           query(radial_gap_mm=-0.1), query(diameter_mm=True), query(start=[0, math.nan, 0]),
           query(end=(1, 2, 1e10)), query(diameter_mm=math.inf), query(allowance=2),
           query(part=None), query(part="missing"), query()]
    *errors, good = run_queries(parts, (*bad, {"kind": "bbox"}))
    assert all(not e["ok"] and "status" not in e for e in errors)
    assert "incomplete" in errors[-1]["error"] and good["ok"]


def test_long_assembly_bounds_output_even_when_last_part_blocks():
    sleeve = Cylinder(3, 0.3) - Cylinder(2.1, 1)
    parts = [part(f"body_{i}", Pos(Z=i-5) * sleeve) for i in range(10)]
    parts.append(part("stop", Pos(Z=5) * Cylinder(3, 0.3)))
    row, = run_queries(parts, (query(radial_gap_mm=0.2),))
    assert row["status"] == "blocked" and row["hits"][0]["part"] == "stop"
    assert row["more_hits"] == 7 and len(json.dumps(row)) < 1500


def test_inferred_envelope_uses_smaller_bore_and_preserves_the_motion_budget():
    from types import SimpleNamespace

    from hotend_engine.checks.mechanism import findings
    from hotend_engine.shaft import shared_space

    shapes = {"a": Pos(Z=-4) * (Cylinder(6, 2) - Cylinder(2, 4)),
              "b": Pos(Z=4) * (Cylinder(8, 2) - Cylinder(3, 4)),
              "bracket": Pos(2, 0, 0) * Box(1, 4, 1)}
    link = {"kind": "shaft", "parts": ["a", "b"],
            "engagement": {"status": "separated", "axial_gap_mm": 6},
            "section_bores": {"a": {"diameter_mm": 4, "offset_mm": 0},
                              "b": {"diameter_mm": 6, "offset_mm": 0}}}
    joints = {n: SimpleNamespace(origin=(0, 0, z)) for n, z in (("a", -4), ("b", 4))}
    budget = {"pairs": 26, "turns": {"pairs": 24}}
    shared_space(link, joints, shapes, budget)
    assert "shaft_space" not in link and budget["pairs"] == 26
    budget["pairs"] = 27
    shared_space(link, joints, shapes, budget)
    assert budget["pairs"] == 24
    gauge = link["shaft_space"]
    assert gauge["status"] == "blocked" and gauge["diameter_mm"] == 4
    hit, = gauge["hits"]
    assert hit["part"] == "bracket"
    assert "bracket occupies" in findings({"links": [link]})
