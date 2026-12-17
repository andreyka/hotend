"""Independent measurements from installed solids without a declared joint."""

import numpy as np
import pytest
from build123d import Box, Cylinder, Plane, Pos, Rot
from conftest import build_request, prepare_job, run_worker

from hotend_engine import interfaces
from hotend_engine.parts import NamedPart, summarize


def observed(*shapes):
    parts = [NamedPart("part" + str(i), shape, "#224488") for i, shape in enumerate(shapes)]
    return interfaces.cylindrical_interfaces(parts, [summarize(p) for p in parts])


def socket():
    return Box(18, 18, 5) - Cylinder(4, 7)


def test_offsets_and_overlap_in_an_oblique_reversed_joint():
    plane = Plane(origin=(6, 3, -2), x_dir=(1, -1, 0), z_dir=(1, 1, 1))
    pin = plane.location * Pos(.25, 0, 1.5) * Rot(180, 0, 0) * Cylinder(3.5, 4)
    row, = observed(pin, plane.location * socket())
    assert row["parts"] == ["part0", "part1"]
    assert row["axis_offset_mm"] == pytest.approx(.25)
    assert row["outer_mm"] == pytest.approx(7)
    assert row["bore_mm"] == pytest.approx(8)
    assert row["overlap_mm"] == pytest.approx(3)
    assert np.abs(row["axis"]) == pytest.approx(np.ones(3) / np.sqrt(3))
    assert row["center"] == pytest.approx(np.array([6, 3, -2]) + np.ones(3) / np.sqrt(3))


@pytest.mark.parametrize("pin", [
    Pos(0, 0, 4.5) * Cylinder(3, 4),
    Pos(1.01, 0, 0) * Cylinder(3, 4),
    Rot(0, 1, 0) * Cylinder(3, 4),
    Cylinder(3, 4) - Pos(3, 0, 0) * Box(2, 9, 8),
    Cylinder(4.01, 4),
])
def test_no_match_for_separated_tilted_or_incomplete_surfaces(pin):
    assert observed(pin, socket()) == []


def test_broken_wall_and_same_part_are_not_paired():
    assert observed(Cylinder(2, 6), socket() - Pos(6, 0, 0) * Box(8, 2, 10)) == []
    assert observed(Cylinder(6, 5) - Cylinder(4, 10)) == []


def test_inventory_work_and_result_are_bounded(monkeypatch):
    stub = Cylinder(3, 4)
    host = socket()
    monkeypatch.setattr(interfaces, "_MAX_WALLS", 1)
    assert observed(stub, host) == []
    monkeypatch.setattr(interfaces, "_MAX_WALLS", 96)
    monkeypatch.setattr(interfaces, "_MAX_ROWS", 1)
    assert len(observed(stub, host, Pos(0, 0, -1.6) * Cylinder(2, 1))) == 1
    monkeypatch.setattr(interfaces, "_MAX_FACES", 2)
    assert observed(stub, host) == []


def test_worker_measures_without_a_declared_pair_and_does_not_award_a_fit(tmp_path):
    spec = build_request()
    spec["checks"]["undeclared_joints"] = True
    job = prepare_job(tmp_path / "model", spec)
    (job / "model.py").write_text("""
from build123d import Box, Cylinder, Pos
PARAMS = {}
def build(p, ctx):
    return {"dowel": Pos(0.15, 0, 1) * Cylinder(2, 4),
            "guide": Box(20, 20, 8) - Cylinder(2.5, 12)}
""")
    build = run_worker(job)
    row, = build.result["cylindrical_interfaces"]
    assert row["parts"] == ["dowel", "guide"]
    assert row["axis_offset_mm"] == pytest.approx(.15)
    assert row["overlap_mm"] == pytest.approx(4)
    assert not any(c["status"] == "pass" and c["id"] == "fit_pairs"
                   for c in build.result["checks"])

    spec["checks"]["only"] = ["valid_solid"]
    limited = prepare_job(tmp_path / "solid_only", spec)
    (limited / "model.py").write_text((job / "model.py").read_text())
    filtered = run_worker(limited).result
    assert len(filtered["parts"]) == 2
    assert "cylindrical_interfaces" not in filtered
