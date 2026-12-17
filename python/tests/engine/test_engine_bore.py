"""A bore must be in the right place and clear along its entire axis."""

from __future__ import annotations

import importlib
import math
import textwrap
from pathlib import Path

import pytest
from build123d import (
    Box,
    Cylinder,
    Plane,
    Pos,
    Rot,
    SlotOverall,
    Solid,
    extrude,
    import_step,
)
from conftest import ASKED_CHECKS, X2D_CONTEXT, build_request, prepare_job, run_all
from landlock_exec import landlock_abi
from pydantic import ValidationError

from hotend_engine import docs
from hotend_engine.checks import CheckEnv
from hotend_engine.checks.contract import contract
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.readback import holes
from hotend_engine.request import CheckOptions, SweepReport
from hotend_fit.contract import parse_contract

TARGET = {"id": "bolt", "kind": "through_bore", "part": "plate", "center": [8, 0, 0],
          "diameter": 4.5, "length": 6, "min_wall": 2, "provenance": "measured"}


def promise(**changes):
    return parse_contract({"name": "Mount", "parts": ["plate"],
                           "requirements": [{**TARGET, **changes}]})


def check(shape, **changes):
    env = CheckEnv([NamedPart("plate", shape, "#4c78a8")], BuildContext(None, None, None),
                   CheckOptions(contract=True), contract=promise(**changes))
    row, = contract(env)
    return row


def plate(x=8, y=0, diameter=4.5):
    return Box(36, 24, 6) - Pos(x, y, 0) * Cylinder(diameter / 2, 8)


@pytest.mark.parametrize("bad", [
    {"diameter": 0}, {"length": -1}, {"length": True}, {"position_tolerance": -1},
    {"center": [0, 0]}, {"center": [0, 0, False]}, {"axis": "X"}, {"axis": "xy"},
    {"position_tolerance": 2.25}, {"tolerance": 4.5}, {"tolerance": -1},
    {"tolerance": "0.1"}, {"min_wall": 0}, {"diameter": float("inf")},
    {"center": [1, float("nan"), 2]}, {"part": "lid"}, {"radius": 1},
])
def test_invalid_bore_specifications(bad):
    with pytest.raises(ValidationError):
        promise(**bad)


@pytest.mark.parametrize("axis", ["x", "y", "z"])
def test_rotated_and_translated_bores(axis):
    direction = tuple(float(i == axis) for i in "xyz")
    center = [9, 2, -30]
    start = tuple(v - 10 * d for v, d in zip(center, direction, strict=True))
    body = Pos(*center) * Box(16, 16, 16)
    hole = Solid.make_cylinder(2.25, 20, Plane(start, z_dir=direction))
    row = check(body - hole, center=center, axis=axis, length=16)
    assert row.status == "pass", row.message
    assert row.part == "plate" and row.data["axis"] == axis
    assert row.data["measured_center"] == center and row.data["measured_diameter"] == 4.5
    assert row.data["offset_mm"] == 0 and row.data["diameter_error_mm"] == 0
    assert row.data["wall_complete"] and row.data["through"]
    wrong = check(body - hole, center=center, axis="x" if axis == "z" else "z")
    assert wrong.status == "fail" and wrong.data["met"] is False


def test_shift_of_the_same_hole_cannot_pass_on_envelope_or_volume():
    expected, shifted = plate(), plate(7.5, .8)
    assert expected.volume == pytest.approx(shifted.volume)
    assert tuple(expected.bounding_box().size) == pytest.approx(tuple(shifted.bounding_box().size))
    row = check(shifted)
    assert row.status == "fail" and row.data["met"] is False
    assert row.data["offset_mm"] == pytest.approx(.9434)
    assert row.data["center"] == [8, 0, 0] and row.data["measured_center"] == [7.5, .8, 0]
    assert "X +0.5, Y -0.8" in row.message
    assert check(plate(8.006, .008)).status == "pass"
    assert check(plate(8.008, .008)).status == "fail"  # tolerance applies to radial error


@pytest.mark.parametrize("diameter, expected", [
    (4.48, "fail"), (4.49, "pass"), (4.51, "pass"), (4.5102, "fail"), (6, "fail"),
])
def test_diameter_is_independent_of_position_tolerance(diameter, expected):
    row = check(plate(diameter=diameter), position_tolerance=.5)
    assert row.status == expected, row.message
    assert row.data["diameter_error_mm"] == pytest.approx(diameter - 4.5)
    if expected == "fail":
        assert str(diameter) in row.message and "4.5 mm" in row.message


def test_unrelated_flutes_and_recesses_do_not_supply_a_bore_correction():
    block = Box(36, 24, 8)
    fluted = block - Pos(9, 12, 0) * Cylinder(1, 10)
    recess = block - Pos(7, 0, 3.5) * Cylinder(2.25, 1.5)
    for solid in (fluted, recess):
        row = check(solid, length=4)
        assert row.status == "fail" and row.data["met"] is False
        assert "no matching straight cylindrical wall" in row.message
        assert "measured_center" not in row.data and "offset_mm" not in row.data

    # A distant but real shifted hole must not be hidden by a nearer,
    # off-axis pilot hole of another diameter.
    row = check(plate(2) - Pos(9, 0, 0) * Cylinder(.5, 10))
    assert row.status == "fail" and row.data["offset_mm"] == pytest.approx(6)
    assert row.data["measured_center"] == [2, 0, 0]


def test_a_blind_hole_and_a_hidden_web_block_the_full_path():
    blind = Box(36, 24, 6) - Pos(8, 0, 1.1) * Cylinder(2.25, 6)
    bridge = plate() + Pos(8, 0, 2.73) * Box(7, .4, .02)
    for part in (blind, bridge):
        row = check(part, length=2)
        assert row.status == "fail" and row.data["through"] is False, row.message
        assert "blocked" in row.message and "obstruction_bounds" in row.data


def test_counterbore_must_be_outside_the_required_straight_run():
    stepped = plate() - Pos(8, 0, 3) * Cylinder(4, 4)
    assert check(stepped, center=[8, 0, -1], length=4).status == "pass"
    full = check(stepped)
    assert full.status == "fail" and full.data["wall_complete"] is False
    assert check(stepped, center=[8, 0, 2], length=2, diameter=8).status == "fail"


def test_a_punch_requires_real_surrounding_material():
    ring = plate() - Pos(11, 0, .43) * Box(3, .01, .06)
    slot = Box(36, 24, 6) - Pos(4, 0, -5) * extrude(SlotOverall(12.5, 4.5), amount=10)
    for shape in (slot, ring):
        row = check(shape)
        assert row.status == "fail" and row.data["met"] is False, row.message
        assert row.data["through"] and not row.data["wall_complete"]
        assert "missing_wall_bounds" in row.data and "material" in row.message
    assert check(plate(14), center=[14, 0, 0]).status == "fail"
    assert check(plate(14), center=[14, 0, 0], min_wall=1.75).status == "pass"


def test_an_exterior_pin_empty_space_or_skewed_wall_is_not_a_through_bore():
    pin = Pos(8, 0, 0) * Cylinder(2.25, 6)
    skew = Box(36, 24, 6) - Pos(8, 0, 0) * Rot(0, 1, 0) * Cylinder(2.25, 8)
    for shape in (pin, Box(36, 24, 6), Box(36, 24, 6) - Pos(8, 0, 0) * Box(8, 8, 8), skew):
        row = check(shape)
        assert row.status == "fail" and row.data["met"] is False
    assert check(plate(), center=[8, 0, 11]).status == "fail"


def test_target_hash_covers_the_location_and_tolerance_but_not_observation():
    nominal = check(plate())
    assert nominal.data["target_sha256"] == check(plate(8.05)).data["target_sha256"]
    for new in ({"center": [8.005, 0, 0]}, {"tolerance": 2}, {"position_tolerance": 1},
                {"min_wall": 1}, {"axis": "x"}, {"length": 3}):
        assert check(plate(), **new).data["target_sha256"] != nominal.data["target_sha256"]
    guess = check(plate(), provenance="guessed")
    assert guess.status == "warn" and "through hole" in guess.data["question"]["text"]


def test_named_target_cannot_borrow_another_parts_hole():
    env = CheckEnv([NamedPart("other", plate(), "#4c78a8"),
                    NamedPart("plate", plate(12), "#4c78a8")], BuildContext(None, None, None),
                   CheckOptions(contract=True), contract=promise())
    row, = contract(env)
    assert row.status == "fail" and row.data["measured_center"] == [12, 0, 0]


def test_incomplete_boolean_never_counts_as_pass(monkeypatch):
    def broken(*args, **kwargs):
        raise RuntimeError("failed cut")

    monkeypatch.setattr(importlib.import_module("hotend_engine.checks.contract"),
                        "_pocket_solids", broken)
    result = check(plate())
    assert result.status == "fail" and result.data["met"] is None


def test_docs_model_worker_step_and_parameter_sweep(tmp_path):
    hit, = docs.search(docs.build_index()[0], "through_bore", 1)
    assert hit["name"] == "hotend_fit.contract.ThroughBore" and "[...]" not in hit["doc"]
    source = textwrap.dedent(hit["doc"].split("\n\n", 1)[1])
    jobs = {}
    for name, req in (
        ("nominal", build_request(checks={**ASKED_CHECKS, "require_use": True})),
        ("sweep", {"protocol": 0, "op": "sweep", "context": X2D_CONTEXT,
                   "settings": [{"x": 8.0}, {"x": 10.0}]}),
    ):
        folder = prepare_job(tmp_path / name, req)
        (folder / "model.py").write_text(source)
        jobs[name] = (folder, landlock_abi() > 0)
    outputs = run_all(jobs)
    built = outputs["nominal"]
    assert built.result["status"] == "ok", built.result.get("error")
    row = built.check("contract", "plate")
    assert row["status"] == "pass"
    bolt, = built.result["use_brief"]["characteristics"]
    assert bolt["by"] == "contract:bolt" and bolt["state"] == "checked"
    step_hole, = holes(import_step(built.dir / "model.step"))
    assert step_hole["diameter"] == row["data"]["measured_diameter"]
    assert step_hole["center"] == row["data"]["measured_center"]
    sweep = outputs["sweep"].result
    assert sweep["status"] == "ok", sweep.get("error")
    base, shifted = SweepReport.model_validate(sweep["sweep"]).samples
    assert base.status == "ok" and shifted.status == "check_error"
    assert base.geometry_sha256 != shifted.geometry_sha256


# Use the dimensional specifications directly, without looking at the program
# that made the part or its STEP reference. In all four cases the changed
# pattern preserves volume, number of holes and outside dimensions.
@pytest.mark.parametrize("name,nominal,edited,diameter,length,coordinates,moved", [
    ("plate_100x60x12_slot_8_hole", 20, 17, 6, 12,
     lambda d: [(x, y) for x in (-40, -d, d, 40) for y in (-20, 20)], 4),
    ("step_block_60_40_30_4_hole", 15, 16, 6, 20,
     lambda d: [(x, y) for x in (-d, d) for y in (-10, 10)], 4),
    ("flange_40_24_h20_bolt4", 15, 16, 5, 8,
     lambda d: [(-d, 0), (d, 0), (0, -d), (0, d)], 4),
    ("ring_50_30_h12_6_bolt4_pcd40", 20, 19, 4, 12,
     lambda d: [(d * math.cos(i * math.pi / 3), d * math.sin(i * math.pi / 3))
                for i in range(6)], 6),
])
def test_independent_dimensions_detect_each_moved_bore(
        name, nominal, edited, diameter, length, coordinates, moved):
    root = Path(__file__).resolve().parents[3] / "benchmarks" / "geometry" / "cad-trial"
    old = import_step(root / "candidates" / f"{name}.step")
    new = import_step(root / "edits" / f"{name}.step")

    def inspect(body, parameter):
        requirements = [
            {**TARGET, "id": f"bolt_{i}", "center": [x, y, length / 2],
             "diameter": diameter, "length": length, "min_wall": .4}
            for i, (x, y) in enumerate(coordinates(parameter))
        ]
        targets = parse_contract({"name": name, "parts": ["plate"], "requirements": requirements})
        env = CheckEnv([NamedPart("plate", body, "#4c78a8")], BuildContext(None, None, None),
                       CheckOptions(contract=True), contract=targets)
        results = contract(env)
        assert len(results) == len(requirements)
        return results

    for match in (inspect(old, nominal), inspect(new, edited)):
        assert all(row.status == "pass" for row in match), match
    mismatch = inspect(new, nominal)
    shifted = [row for row in mismatch if row.status != "pass"]
    assert len(shifted) == moved
    assert all(row.status == "fail" and row.data["offset_mm"] == abs(edited - nominal)
               for row in shifted)


def assembly_bore(plate_shape, *others, **changes):
    parts = [NamedPart(name, shape, "#4c78a8") for name, shape in
             zip(["plate", "rotor", "spacer"], [plate_shape, *others])]
    env = CheckEnv(parts, BuildContext(None, None, None), CheckOptions(contract=True),
                   contract=promise(**changes))
    row, = contract(env)
    assert row.status == "pass", row.message
    return row.data


@pytest.mark.parametrize("axis", ["x", "y", "z"])
def test_clearance_witness_uses_actual_bore_axis_and_outer_journal(axis):
    direction = tuple(-float(i == axis) for i in "xyz")
    center = [9, 2, -30]
    start = tuple(v - 10 * d for v, d in zip(center, direction, strict=True))
    base = Plane(start, z_dir=direction)
    body = Pos(*center) * Box(16, 16, 16) - Solid.make_cylinder(2.25, 20, base)
    shaft = Solid.make_cylinder(1.9, 20, base)
    nominal = center.copy()
    nominal["yzx".index(axis)] += .02
    row = assembly_bore(body, shaft, axis=axis, center=nominal, length=16, position_tolerance=.05)
    assert row["mating_shaft"] == {"part": "rotor", "diameter": 3.8}


def test_clearance_witness_does_not_credit_partial_offset_or_ambiguous_surfaces():
    pin = Cylinder(1.5, 10)
    for shapes in [
        [Cylinder(1.5, 5.9)], [Pos(.05, 0, 0) * pin], [Rot(0, 2, 0) * pin],
        [pin - Pos(2, 0, 0) * Box(2, 4, 12)], [pin - Rot(90, 0, 0) * Cylinder(.35, 6)],
        [pin, Cylinder(2, 8) - Cylinder(1.6, 10)],
        [pin, Cylinder(2, 3) - Cylinder(1.6, 10)],
        [Box(9, 9, 9) - Cylinder(1.5, 11)], [Cylinder(2.3, 9)],
    ]:
        row = assembly_bore(plate(), *(Pos(8, 0, 0) * shape for shape in shapes))
        assert "mating_shaft" not in row


def test_full_radial_wall_check_rejects_an_internal_lip_and_taper():
    from build123d import Cone

    pin = Cylinder(1.9, 10)
    shell = Cylinder(7, 6)
    sleeve = shell - Cylinder(2.25, 8)
    revised = shell - Cylinder(2.6, 8)
    for part, diameter in [(sleeve, 4.5), (revised, 5.2)]:
        data = assembly_bore(part, pin, center=[0, 0, 0], diameter=diameter,
                             min_wall=7 - diameter / 2)
        assert data["through"] and data["wall_complete"]
        assert data["mating_shaft"] == {"part": "rotor", "diameter": 3.8}

    # A narrow internal retaining lip can still clear the shaft while
    # obstructing the intended radial gap. An end taper loses stock.
    lip = revised + Pos(0, 0, -1.8) * (Cylinder(3, .15) - Cylinder(2.1, .3))
    tapered = revised - Pos(0, 0, 2.5) * Cone(2.6, 3.2, 1)
    for part, key in [(lip, "through"), (tapered, "wall_complete")]:
        row = check(part, center=[0, 0, 0], diameter=5.2, min_wall=4.4)
        assert row.status == "fail" and row.data[key] is False, row.message
        assert "mating_shaft" not in row.data
