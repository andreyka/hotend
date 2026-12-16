"""Functional drive and screw checks measured on solids after a CAD round trip."""

from __future__ import annotations

import math
from dataclasses import replace

import pytest
from build123d import Box, Cylinder, Plane, Pos, Rot, Solid, export_brep, import_brep
from pydantic import ValidationError

from hotend_engine import docs
from hotend_engine.checks import CheckEnv
from hotend_engine.checks.contract import contract
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_contract
from hotend_fit.threads import ThreadSpec, threaded_rod

DRIVE = {"id": "drive", "kind": "d_shaft", "part": "hub", "center": [0, 0, 0],
         "length": 8, "diameter": 4, "flat": 1.5, "min_gap": 0.05, "max_gap": 0.15,
         "max_play_deg": 7, "provenance": "measured"}
SCREW = {"id": "screw", "kind": "thread_pair", "between": ["stud", "sleeve"],
         "centers": [[0, 0, 4], [24, 0, 4]], "length": 7, "pitch": 3, "starts": 2,
         "min_gap": 0.1, "max_gap": 0.2, "provenance": "measured"}


def check(target, **shapes):
    promise = parse_contract({"name": "Drive", "parts": list(shapes), "requirements": [target]})
    parts = [NamedPart(name, shape, "#4c78a8") for name, shape in shapes.items()]
    env = CheckEnv(parts, BuildContext(None, None, None), CheckOptions(contract=True), contract=promise)
    row, = contract(env)
    return row


@pytest.mark.parametrize(("target", "bad"), [
    (DRIVE, {"flat": 2}), (DRIVE, {"flat": False}), (DRIVE, {"diameter": -1}),
    (DRIVE, {"max_play_deg": 180}), (DRIVE, {"axis": "xy"}), (DRIVE, {"center": [0, 0]}),
    (SCREW, {"starts": True}), (SCREW, {"starts": 0}), (SCREW, {"hand": "either"}),
    (SCREW, {"between": ["stud", "stud"]}), (SCREW, {"length": 2}),
    (SCREW, {"min_gap": 0.3}), (SCREW, {"centers": [[0, 0, 4]]}),
    (SCREW, {"phase_deg": float("inf")}), (SCREW, {"pitch": "3"}),
])
def test_invalid_specification(target, bad):
    with pytest.raises(ValidationError):
        check({**target, **bad}, hub=None, stud=None, sleeve=None)


def saved(shape, path):
    export_brep(shape, path)
    return import_brep(path)


def hub(gap=0.12):
    hole = Cylinder(2 + gap, 10) & Pos(1.5 + gap - 5, 0, 0) * Box(10, 10, 10)
    return Cylinder(5, 8) - hole


@pytest.mark.parametrize(("axis", "rotation"), [
    ("x", Rot(0, 0, 90) * Rot(90, 0, 0)), ("y", Rot(-90, 0, 0)), ("z", Rot(0, 0, 0)),
])
def test_real_socket_with_rotated_flat_and_offset_center(tmp_path, axis, rotation):
    shape = Pos(2, 3, 5) * rotation * Rot(0, 0, 37) * hub()
    target = {**DRIVE, "center": [2, 3, 5], "axis": axis, "flat_angle_deg": 37}
    row = check(target, hub=saved(shape, tmp_path / "socket.brep"))
    assert row.status == "pass", row.message
    expected = math.degrees(math.acos(1.5 / 2) - math.acos(1.62 / 2))
    assert row.data["play_positive_deg"] == pytest.approx(expected, abs=0.003)
    assert row.data["play_negative_deg"] == pytest.approx(expected, abs=0.003)
    assert row.data["min_gap_mm"] == row.data["max_gap_mm"] == 0.12
    assert row.data["plug_overlap_mm3"] == 0
    assert row.data["entry_positive_clear"] is True
    assert row.data["entry_negative_clear"] is True
    assert row.data["flat"] == 1.5 and row.data["flat_angle_deg"] == 37


@pytest.mark.parametrize(("positive", "negative", "evidence"), [
    (True, False, "only from the +Y side"),
    (False, True, "only from the -Y side"),
    (False, False, "blocks straight D-shaft entry from both ends"),
])
def test_entry_into_rotated_socket_is_separate_from_seated_fit(tmp_path, positive, negative, evidence):
    shape = hub()
    if not positive:
        shape += Pos(0, 0, 4.5) * Cylinder(5, 1)
    if not negative:
        shape += Pos(0, 0, -4.5) * Cylinder(5, 1)
    shape = Pos(2, 3, 5) * Rot(-90, 0, 0) * Rot(0, 0, 37) * shape
    target = {**DRIVE, "center": [2, 3, 5], "axis": "y", "flat_angle_deg": 37}
    row = check(target, hub=saved(shape, tmp_path / "capped.brep"))
    assert row.status == "pass" and row.data["plug_overlap_mm3"] == 0, row.message
    assert row.data["entry_positive_clear"] is positive
    assert row.data["entry_negative_clear"] is negative
    assert evidence in row.message


def test_unresolved_entry_does_not_change_seated_fit(monkeypatch):
    from hotend_engine.checks import mechanical_fit

    overlap = mechanical_fit._plug_overlap

    def unresolved(shape, req, angle, extension=0.0):
        if extension < 0:
            raise RuntimeError("incomplete solid boolean")
        return overlap(shape, req, angle, extension)

    monkeypatch.setattr(mechanical_fit, "_plug_overlap", unresolved)
    row = check(DRIVE, hub=hub())
    assert row.status == "pass", row.message
    assert "entry_positive_clear" not in row.data and "entry_negative_clear" not in row.data
    assert "entry" not in row.message


def test_drives_need_positive_clearance_and_a_stop_in_both_directions():
    circle = Cylinder(5, 8) - Cylinder(2.12, 10)
    for shape in [circle, hub(-0.05), hub(0.2), Rot(0, 0, 30) * hub()]:
        row = check(DRIVE, hub=shape)
        assert row.data["met"] is False, row.message
    row = check({**DRIVE, "max_play_deg": 5}, hub=hub())
    assert row.status == "fail" and row.data["play_positive_deg"] > 5
    guessed = check({**DRIVE, "provenance": "guessed"}, hub=hub())
    assert guessed.status == "warn" and guessed.data["met"] is True


def test_full_plug_catches_obstruction_between_sampled_sections():
    row = check(DRIVE, hub=hub() + Pos(0, 0, 1) * Cylinder(3, 0.1))
    assert row.status == "fail" and row.data["plug_overlap_mm3"] > 1


@pytest.fixture(scope="module")
def pair(tmp_path_factory):
    path = tmp_path_factory.mktemp("pair")
    spec = ThreadSpec(major=12, pitch=3, length=8, depth=0.75, crest=0.6, starts=2)
    stud = threaded_rod(spec)
    tool = threaded_rod(replace(spec, major=12.3))
    sleeve = Pos(24, 0, 0) * Solid.make_cylinder(9, 8).cut(tool)
    return {"stud": saved(stud, path / "stud.brep"), "sleeve": saved(sleeve, path / "sleeve.brep")}


def test_spaced_parts_have_clearance_on_helical_path(pair):
    row = check(SCREW, **pair)
    assert row.status == "pass", row.message
    assert row.data["pitch"] == 3 and row.data["centers"] == SCREW["centers"]
    assert row.data["lead_mm"] == row.data["travel_mm"] == 6
    assert row.data["rotation_deg"] == 360 and row.data["poses"] == 17
    assert row.data["min_gap_mm"] == pytest.approx(0.15, abs=0.001)
    assert row.data["max_pose_min_gap_mm"] == pytest.approx(0.15, abs=0.001)
    assert row.data["min_engagement_mm"] == pytest.approx(0.6, abs=0.001)


@pytest.mark.parametrize("bad", [
    {"hand": "left"}, {"starts": 1}, {"pitch": 3.5}, {"phase_deg": 90},
    {"min_gap": 0.17}, {"min_gap": 0, "max_gap": 0.13},
])
def test_wrong_helix_or_clearance_cannot_pass(pair, bad):
    row = check({**SCREW, **bad}, **pair)
    assert row.status == "fail" and row.data["met"] is False, row.message


def test_smooth_oversize_sleeve_cannot_pass_even_if_gap_is_allowed(pair):
    sleeve = Pos(24, 0, 4) * (Cylinder(9, 8) - Cylinder(6.15, 10))
    row = check(SCREW, stud=pair["stud"], sleeve=sleeve)
    assert row.data["met"] is False and "thread depth" in row.message


def test_left_hand_and_initial_assembly_phase(pair):
    stud = Rot(0, 0, -24) * pair["stud"].mirror(Plane.XZ)
    sleeve = pair["sleeve"].mirror(Plane.XZ)
    row = check({**SCREW, "hand": "left", "phase_deg": 24}, stud=stud, sleeve=sleeve)
    assert row.status == "pass", row.message
    assert row.data["rotation_deg"] == -360 and row.data["travel_mm"] == 6


def test_contract_docs_include_the_complete_worked_examples():
    index = docs.build_index()[0]
    for query, name in [("d_shaft", "DShaft"), ("thread_pair contract", "ThreadPair")]:
        hit, = docs.search(index, query, 1)
        assert hit["name"] == f"hotend_fit.contract.{name}"
        assert "provenance" in hit["doc"] and "[...]" not in hit["doc"]
