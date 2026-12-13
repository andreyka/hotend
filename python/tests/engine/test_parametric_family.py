"""End-to-end CAD regression. Measure STEP geometry independently of the worker's
checks, including an error that preserves outside dimensions, volume and bores."""

from __future__ import annotations

import math

import pytest
from build123d import Axis, GeomType, import_step
from conftest import ASKED_CHECKS, X2D_CONTEXT, build_request, prepare_job, run_all

from hotend_engine.parts import load_parts
from hotend_engine.readback import check_step
from hotend_engine.request import SweepReport

MODEL = '''from build123d import *

PARAMS = {
    "length": {"default": 84, "min": 76, "max": 104, "provenance": "style"},
    "corner": {"default": 5, "min": 3, "max": 8, "provenance": "style"},
    "bore": {"default": 24, "min": 20, "max": 30, "provenance": "style"},
    "floor": {"default": 4, "min": 3, "max": 5, "provenance": "measured"},
    "key_x": {"default": 18, "min": 8, "max": 22, "provenance": "measured"},
}
CONTRACT = {"name": "Keyed dock", "parts": ["dock"], "requirements": [
    {"id": "seat", "kind": "cylinder_min", "part": "dock", "provenance": "measured",
     "center": [-16, 0, 4], "diameter": 20, "depth": 6, "params": ["floor", "bore"]},
    {"id": "key", "kind": "keepout_box", "part": "dock", "provenance": "measured",
     "center": [18, -21, 8.5], "size": [10, 12, 5], "params": ["key_x"]}]}
USE = {"kind": "other", "purpose": "locates a keyed puck", "characteristics": [
    {"id": "room", "what": "The puck sits flat", "feature": "round seat",
     "proof": {"requirement": "seat"}},
    {"id": "aligned", "what": "The key clears the edge", "feature": "front notch",
     "proof": {"requirement": "key"}}]}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    dock = Box(p.length, 48, 10, align=up)
    dock = fillet(dock.edges().filter_by(Axis.Z), p.corner)
    dock -= Pos(-16, 0, p.floor) * Cylinder(p.bore / 2, 11, align=up)
    dock -= Pos(p.key_x, -21, 6) * Box(10, 12, 5, align=up)
    return {"dock": dock}
'''

SIZES = {"compact": (76, 3, 20), "nominal": (84, 5, 24), "long": (104, 8, 28.5)}


@pytest.fixture(scope="module")
def family(tmp_path_factory):
    root = tmp_path_factory.mktemp("keyed_docks")
    jobs = {}

    def add(name, request, source=MODEL):
        job = prepare_job(root / name, request)
        (job / "model.py").write_text(source, encoding="utf-8")
        jobs[name] = (job, False)

    checks = {**ASKED_CHECKS, "require_use": True}
    for name, (length, corner, bore) in SIZES.items():
        params = {"length": length, "corner": corner, "bore": bore}
        add(name, build_request(params=params, checks=checks))
    add("shifted", build_request(params={"key_x": 10}, checks=checks))
    sweep = {"protocol": 0, "op": "sweep", "context": X2D_CONTEXT,
             "settings": [{"floor": 4}, {"floor": 3}, {"key_x": 10}]}
    add("live", sweep)
    # An edit accidentally replaced a size with today's literal value.
    add("frozen", sweep, MODEL.replace("p.floor", "4"))
    return run_all(jobs)


def read_solid(job):
    solid, = import_step(job.dir / "model.step").solids()
    assert solid.is_valid
    return solid


def notch(solid):
    floor, = (f for f in solid.faces().filter_by(Axis.Z) if abs(f.center().Z - 6) < 1e-6)
    return floor.bounding_box()


@pytest.mark.parametrize("name", SIZES)
def test_step_matches_analytic_dimensions_and_volume(family, name):
    job = family[name]
    assert job.result["status"] == "ok", job.result.get("error")
    assert {r["data"]["requirement"]: r["status"] for r in job.checks("contract")} == {
        "seat": "pass", "key": "pass"}
    part = read_solid(job)
    length, corner, bore = SIZES[name]
    assert tuple(part.bounding_box().size) == pytest.approx((length, 48, 10), abs=1e-5)
    # Four quarter-round corners, a blind bore, and 9 mm of the notch inside the stock.
    area = length * 48 - (4 - math.pi) * corner**2
    expected = area * 10 - math.pi * (bore / 2)**2 * 6 - 10 * 9 * 4
    assert part.volume == pytest.approx(expected, abs=1e-5)
    walls = sorted(part.faces().filter_by(GeomType.CYLINDER), key=lambda f: f.radius)
    assert [f.radius for f in walls] == pytest.approx([corner] * 4 + [bore / 2])
    seat = walls[-1].bounding_box()
    assert tuple(seat.center()) == pytest.approx((-16, 0, 7), abs=1e-5)
    assert tuple(seat.size) == pytest.approx((bore, bore, 6), abs=1e-5)
    key = notch(part)
    assert tuple(key.min) == pytest.approx((13, -24, 6), abs=1e-5)
    assert tuple(key.max) == pytest.approx((23, -15, 6), abs=1e-5)


def test_a_shifted_key_is_caught_on_build_and_again_on_export(family):
    nominal, shifted = family["nominal"], family["shifted"]
    original, changed = read_solid(nominal), read_solid(shifted)
    assert tuple(changed.bounding_box().size) == pytest.approx(tuple(original.bounding_box().size))
    assert changed.volume == pytest.approx(original.volume, abs=1e-5)
    assert notch(changed).center().X == pytest.approx(10)
    assert shifted.result["status"] == "check_error"
    rows = {c["data"]["requirement"]: c for c in shifted.checks("contract")}
    assert rows["seat"]["status"] == "pass" and rows["key"]["status"] == "fail"
    assert rows["key"]["data"]["intrusion_mm3"] > 0

    design = load_parts(nominal.dir)
    assert check_step(design, nominal.dir / "model.step")["differences"] == []
    assert check_step(design, shifted.dir / "model.step")["differences"] == [
        "STEP: 'dock' has material in different places than the design"]


@pytest.mark.parametrize("name", ["live", "frozen"])
def test_sweep_exposes_a_disconnected_floor_parameter(family, name):
    result = family[name].result
    assert result["status"] == "ok", result.get("error")
    base, lower, moved = SweepReport.model_validate(result["sweep"]).samples
    assert base.parts == lower.parts == moved.parts
    assert all(s.geometry_sha256 for s in (base, lower, moved))
    assert base.geometry_sha256 != moved.geometry_sha256
    assert base.status == "ok" and moved.status == "check_error"
    assert (base.geometry_sha256 == lower.geometry_sha256) == (name == "frozen")
    assert lower.status == ("ok" if name == "frozen" else "check_error")
