"""Assembled-pose checks run independently of the model process and the printer."""

import math

import pytest
from build123d import Box, Cylinder, Plane, Pos, Rot
from conftest import build_request, prepare_job, run_worker
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_assembly


def check(pin, bush, *, spacer=None, **targets):
    parts = [NamedPart("pin", pin, "#4488ff"), NamedPart("bush", bush, "#aabbcc")]
    if spacer is not None:
        parts.append(NamedPart("spacer", spacer, "#dddddd"))
    assembly = parse_assembly({"pin": {"mate": "bush.rim", **targets}})
    options = CheckOptions(only=["fit_pairs"])
    row, = run_checks(CheckEnv(parts, BuildContext(None, None, None), options, assembly=assembly))
    return row


def socket():
    return Cylinder(5, 10) - Cylinder(3.25, 12)


def test_oblique_reversed_and_partly_inserted():
    frame = Plane(origin=(4, 7, 8), x_dir=(1, -1, 0), z_dir=(1, 1, 1)).location
    pin = frame * Pos(0, 0, 3) * Rot(180, 0, 0) * Cylinder(3, 8)
    row = check(pin, frame * socket(), pin_at=[4, 7, 8], min_engagement_mm=6, gap_mm=0.25)
    assert row.status == "pass", row.message
    assert row.data["engagement_mm"] == pytest.approx(6)
    assert row.data["radial_gap_mm"] == pytest.approx(0.25)
    assert row.data["gap_mm"] == pytest.approx(0.25)


@pytest.mark.parametrize("where,reason", [
    (Pos(0.08, 0, 0), "pin axis misses"),
    (Pos(0, 0, 3), "only 6 mm"),
    (Rot(2, 0, 0), "axes differ"),
    (Pos(0, 0, 7), "no complete pin"),
])
def test_no_collision_does_not_imply_a_good_mate(where, reason):
    pin = where * Cylinder(3, 8)
    assert pin.distance_to(socket()) > 0
    row = check(pin, socket(), pin_at=[0, 0, 0], min_engagement_mm=8)
    assert row.status == "fail" and reason in row.message


def test_two_axes_in_tolerance_at_the_point_must_also_match_each_other():
    row = check(Pos(-0.008, 0, 0) * Cylinder(3, 8), Pos(0.008, 0, 0) * socket(),
                pin_at=[0, 0, 0])
    assert row.status == "fail" and row.data["axis_offset_mm"] == pytest.approx(0.016)


def test_slot_and_oversized_pin():
    split = socket() - Pos(4, 0, 0) * Box(6, 1, 12)
    row = check(Cylinder(3, 8), split, pin_at=[0, 0, 0])
    assert row.status == "fail" and "no complete bore" in row.message
    row = check(Cylinder(3.5, 8), socket(), pin_at=[0, 0, 0])
    assert row.status == "fail" and row.data["radial_gap_mm"] < 0


def test_label_alone_imposes_nothing_and_explicit_gap_is_separate_from_alignment():
    a, b = Box(4, 8, 10), Pos(0, 0, 11) * Box(4, 8, 10)
    assert check(a, b, note="floating").status == "skipped"
    assert check(a, b, gap_mm=1.01).status == "pass"
    assert check(a, b, gap_mm=0.98).status == "fail"
    assert check(a, b, gap_mm=1.01, pin_at=[0, 0, 5]).status == "fail"


def test_unavailable_measurement_is_not_contact(monkeypatch):
    a, b = Box(4, 8, 10), Pos(0, 0, 10) * Box(4, 8, 10)
    monkeypatch.setattr(a, "distance_to", lambda *_: math.nan)
    row = check(a, b, gap_mm=0)
    assert row.status == "fail" and row.data["could_not_run"]


@pytest.mark.parametrize("fields", [
    {"pin_at": [0, 0]}, {"gap_mm": True}, {"gap_mm": -1}, {"min_engagement_mm": 5},
    {"gap_mm": 1, "tolerance_mm": math.inf}, {"tolerance_mm": 0.1}, {"seat_at": [0, 0, 2]},
])
def test_no_implicit_or_unsound_targets(fields):
    with pytest.raises(ValidationError):
        parse_assembly({"pin": {"mate": "bush", **fields}})


def test_worker_detects_an_unseated_part_without_a_collision(tmp_path):
    job = prepare_job(tmp_path / "unseated", build_request())
    (job / "model.py").write_text("""
from build123d import Box, Pos
PARAMS = {}
ASSEMBLY = {"lid": {"mate": "base.top", "gap_mm": 0}}
def build(p, ctx):
    return {"base": Box(20, 20, 10), "lid": Pos(0, 0, 9) * Box(20, 20, 4)}
""")
    built = run_worker(job)
    assert built.result["status"] == "check_error", built.result.get("error")
    row, = [r for r in built.result["checks"] if r["data"].get("kind") == "assembly"]
    assert row["status"] == "fail" and row["data"]["gap_mm"] == pytest.approx(2)


def test_specific_seat_rejects_the_wrong_contact_and_openings():
    base = Box(18, 12, 4) - Cylinder(2, 8)
    lid = Pos(0, 0, 3) * Box(12, 12, 2)
    assert check(lid, base, gap_mm=0, seat_at=[3, 0, 2]).status == "pass"
    assert check(lid, base, gap_mm=0, seat_at=[0, 0, 2]).status == "fail"
    moved = Pos(-5, 0, 0) * lid
    assert check(moved, base, gap_mm=0).status == "pass"
    assert check(moved, base, gap_mm=0, seat_at=[3, 0, 2]).status == "fail"


def test_local_gap_can_differ_from_the_nearest_distance():
    plate = Box(20, 20, 2) + Pos(6, 0, 1) * Box(4, 4, 0.4)
    lid = Pos(0, 0, 2.2) * Box(20, 20, 2)
    assert check(lid, plate, gap_mm=0.2).status == "fail"
    row = check(lid, plate, gap_mm=0.2, seat_at=[0, 0, 1])
    assert row.status == "pass" and row.data["gap_mm"] == pytest.approx(0.2)
    original = row.to_json()["data"]["target_sha256"]
    changed = check(lid, plate, gap_mm=0.20001, seat_at=[0, 0, 1])
    assert changed.to_json()["data"]["target_sha256"] != original


def test_seat_measures_along_the_base_normal_in_world_coordinates():
    frame = Plane(origin=(5, 6, 7), x_dir=(0, 0, 1), z_dir=(3, -4, 0)).location
    base = frame * Pos(0, 0, -2) * Box(20, 20, 4)
    lid = frame * Pos(0, 0, 1.5) * Box(16, 16, 2)
    tilted = frame * Pos(0, 0, 0.5) * Rot(0, 1, 0) * Pos(0, 0, 1) * Box(16, 16, 2)
    assert check(lid, base, gap_mm=0.5, seat_at=[5, 6, 7]).status == "pass"
    assert check(tilted, base, gap_mm=0.5, seat_at=[5, 6, 7]).status == "fail"


@pytest.mark.parametrize("obstruction", ["pin", "bush"])
def test_seat_cannot_look_past_an_intervening_flange(obstruction):
    base = Pos(0, 0, -0.5) * Box(8, 8, 1)
    lid = Pos(0, 0, 4.5) * Box(8, 8, 1)
    flange = Pos(0, 0, 1.5) * Box(8, 8, 1)
    if obstruction == "pin":
        lid += Pos(3.5, 0, 3) * Box(1, 8, 3) + flange
    else:
        base += Pos(3.5, 0, 0.5) * Box(1, 8, 2) + flange
    assert len(base.solids()) == len(lid.solids()) == 1
    assert base.is_valid and lid.is_valid
    row = check(lid, base, gap_mm=4, seat_at=[0, 0, 0])
    assert row.status == "fail" and row.data["blocking_part"] == obstruction
    if obstruction == "pin":
        assert check(lid, base, gap_mm=1, seat_at=[0, 0, 0]).status == "pass"


def test_oblique_seat_checks_only_the_open_segment_to_the_measured_face():
    frame = Plane(origin=(4, 7, 8), x_dir=(1, -1, 0), z_dir=(1, 1, 1)).location
    base = frame * Pos(0, 0, -1) * Box(8, 8, 2)
    lid = frame * Pos(0, 0, 5) * Box(8, 8, 2)
    # The measured gap is within tolerance, but extends past the target.
    targets = {"gap_mm": 3.991, "seat_at": [4, 7, 8], "tolerance_mm": 0.01}
    shim = frame * Pos(0, 0, 3.997) * Box(1, 1, 0.001)
    row = check(lid, base, spacer=shim, **targets)
    assert row.status == "fail" and row.data["blocking_part"] == "spacer"
    # No interior crossing when a spacer spans the entire gap.
    full = frame * Pos(0, 0, 2) * Box(2, 2, 4)
    row = check(lid, base, spacer=full, **targets)
    assert row.status == "fail" and row.data["blocking_part"] == "spacer"
    ring = frame * Pos(0, 0, 2) * (Cylinder(2, 4) - Cylinder(1, 5))
    row = check(lid, base, spacer=ring, **targets)
    assert row.status == "pass" and row.data["gap_mm"] == pytest.approx(4)
    assert check(lid, base, gap_mm=4, seat_at=[4, 7, 8], tolerance_mm=1e-8).status == "pass"
    contact = frame * Pos(0, 0, 1) * Box(8, 8, 2)
    assert check(contact, base, gap_mm=0, seat_at=[4, 7, 8], tolerance_mm=1e-8).status == "pass"


@pytest.mark.parametrize("method, result", [
    ("IsDone", False), ("NbPnt", 0), ("WParameter", math.nan),
])
def test_incomplete_seat_intersection_cannot_prove_clearance(monkeypatch, method, result):
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector

    base = Pos(0, 0, -1) * Box(8, 8, 2)
    lid = Pos(0, 0, 5) * Box(8, 8, 2)
    monkeypatch.setattr(IntCurvesFace_ShapeIntersector, method, lambda *_: result)
    row = check(lid, base, gap_mm=4, seat_at=[0, 0, 0])
    assert row.status == "fail" and row.data["could_not_run"]


def test_strict_seat_tolerance_does_not_hide_a_thin_spacer():
    gap = 8e-7
    base = Pos(0, 0, -1) * Box(8, 8, 2)
    lid = Pos(0, 0, 1 + gap) * Box(8, 8, 2)
    spacer = Pos(0, 0, gap / 2) * Box(1, 1, gap)
    targets = {"seat_at": [0, 0, 0], "tolerance_mm": 1e-8}
    assert check(lid, base, gap_mm=gap, **targets).status == "pass"
    assert check(lid, base, gap_mm=0, **targets).status == "fail"
    row = check(lid, base, gap_mm=gap, spacer=spacer, **targets)
    assert row.status == "fail" and row.data["blocking_part"] == "spacer"
