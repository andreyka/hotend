"""Synthetic positive and adversarial controls. No provider, slicer or printer."""

import json
import math
from pathlib import Path

import pytest
from build123d import (
    Axis,
    Box,
    Compound,
    Cylinder,
    Plane,
    Polygon,
    Pos,
    RegularPolygon,
    export_step,
    extrude,
)

from benchmarks.workflows.score import score

CASES = {case["id"]: case for case in json.loads(Path(__file__).with_name("cases.json").read_text())}


def save(root, number, *parts, width=None, estimate=None):
    path = root / str(number)
    path.mkdir()
    # Reverse order across turns, and translate all placements off the origin.
    arranged = parts[::-1] if number % 2 else parts
    child = [p.translate((17, 8, 10)) for p in arranged]
    export_step(Compound(children=child), path / "model.step")
    specs = {}
    if width:
        specs["my_width"] = {"default": 90, "min": 60, "max": 140}
    if estimate:
        specs["lamp"] = {"default": estimate, "provenance": "guessed"}
    result = {"status": "ok", "param_specs": specs,
              "params": {"my_width": width} if width else {}}
    (path / "result.json").write_text(json.dumps(result))
    return path


def box(width, label=False):
    body = Box(width, 50, 25) - Pos(0, 0, 2) * Box(width - 4, 46, 25)
    lid = Pos(0, 0, 14) * Box(width, 50, 3)
    if label:
        lid -= Pos(0, 0, 15.5) * Box(30, 12, 1)
    return body.translate((0, 0, 12.5)), lid.translate((0, 0, 12.5))


def tea(diameter):
    return Cylinder(25, 12) - Pos(0, 0, 3) * Cylinder(diameter / 2, 8)


def cable(right=10, left=10):
    wall = Box(90, 45, 28) - Pos(0, 0, 2) * Box(86, 41, 28)
    return wall - Pos(44, 0, 9) * Box(6, right, 14) - Pos(-44, 0, 9) * Box(6, left, 14)


def charm(n=6):
    flower = Cylinder(14, 4)
    for i in range(n):
        a = i * math.tau / n
        flower += Pos(15 * math.cos(a), 15 * math.sin(a), 0) * Cylinder(10, 4)
    return flower


def pair(small=False, large=False):
    discs = []
    for x, r, pocket in ((-50, 40, small), (50, 47.5, large)):
        body = Cylinder(r, 5)
        if pocket:
            body -= Pos(0, 0, 2.5) * Cylinder(27.5, 2)
        discs.append(body.translate((x, 0, 0)))
    return discs


def ring(radial):
    stand = Cylinder(25, 5) + Pos(0, 0, 17.5) * Cylinder(6, 30)
    washer = Pos(0, 0, 6.5) * (Cylinder(14, 8) - Cylinder(6 + radial, 10))
    return stand, washer


def wedge(tall):
    profile = Plane.XZ * Polygon((0, 0), (80, 0), (80, tall), (0, 2), align=None)
    return extrude(profile, amount=32).rotate(Axis.Z, 90)


def spacer():
    block = Box(100, 40, 8)
    for x in (-40, 40):
        block -= Pos(x, 0, 0) * Cylinder(2.5, 12)
    return block


def positive(name, root):
    def turn(number, *bodies, **kwargs):
        return save(root, number, *bodies, **kwargs)

    match name:
        case "lid_recess":
            return [turn(1, *box(90), width=90), turn(2, *box(100), width=100),
                    turn(3, *box(100, True), width=100)]
        case "tea_light":
            return [turn(1, tea(37), estimate=36.2), turn(2, tea(39))]
        case "cable_exit":
            return [turn(1, cable()), turn(2, cable(14))]
        case "flower_charm":
            return [turn(1, charm()), turn(2, charm() - Cylinder(3, 6))]
        case "coaster_restore":
            return [turn(1, *pair()), turn(2, *pair(True, True)), turn(3, *pair(False, True))]
        case "ring_stand":
            return [turn(1, *ring(0.3)), turn(2, *ring(0.6))]
        case "desk_wedge":
            return [turn(1, wedge(10)), turn(2, wedge(14))]
        case "shelf_spacer":
            return [turn(1, spacer()), turn(2, spacer() - Box(60, 24, 12))]
    raise ValueError(name)


@pytest.mark.parametrize("name", CASES)
def test_positive_and_missing_final_turn(tmp_path, name):
    case = CASES[name]
    versions = positive(name, tmp_path)
    report = score(case, versions)
    assert json.loads(json.dumps(report, allow_nan=False)) == report
    assert report["passed"] and report["score"] == 1, report
    assert not score(case, versions[:-1] + [None])["passed"]


@pytest.mark.parametrize(("name", "bad", "gate"), [
    ("lid_recess", lambda: (box(100, True)[0].translate((0.2, 0, 0)), box(100, True)[1]),
     "unchanged_box"),
    ("tea_light", lambda: (tea(38.6),), "measured_clearance_and_floor"),
    ("cable_exit", lambda: (cable(10, 14),), "widen_positive_exit_only"),
    ("flower_charm", lambda: (charm() - Pos(1, 0, 0) * Cylinder(3, 6),), "center_bore_only"),
    ("coaster_restore", pair, "large_retained"),
    ("ring_stand", lambda: ring(0.3), "new_clearance"),
    ("desk_wedge", lambda: (Box(80, 32, 14),), "revised_ramp"),
    ("shelf_spacer", lambda: (spacer() - Box(72, 24, 12),), "rim_and_mounts"),
    ("shelf_spacer", lambda: (spacer() - Pos(0, 0, 2) * Box(60, 30, 8),), "lighter_through_cut"),
])
def test_rejects_partial_or_misdirected_changes(tmp_path, name, bad, gate):
    versions = positive(name, tmp_path)
    versions[-1] = save(tmp_path, 4, *bad())
    report = score(CASES[name], versions)
    assert not report["errors"] and not report["passed"] and not report["checks"][gate], report


@pytest.mark.parametrize("shape", [lambda: charm(5), lambda: extrude(RegularPolygon(25, 6), amount=4)])
def test_six_lobes_are_required(tmp_path, shape):
    report = score(CASES["flower_charm"], [save(tmp_path, 1, shape()), None])
    assert "six_rounded_lobes" not in report["errors"]
    assert not report["checks"]["six_rounded_lobes"]


def test_empty_unreadable_or_replayed_is_incomplete(tmp_path):
    case = CASES["tea_light"]
    assert score(case, [])["score"] == 0
    a, b = positive("tea_light", tmp_path)
    assert score(case, [a, a])["errors"] == {"turn_2": "no_new_version"}
    (b / "result.json").write_text("[]")
    assert "turn_2" in score(case, [a, b])["errors"]
    assert "turn_1" in score(case, [b, a])["errors"]


def test_relocated_recess_with_correct_volume_is_rejected(tmp_path):
    versions = positive("lid_recess", tmp_path)
    body, plain = box(100)
    moved = plain - Pos(0, 4, 28) * Box(30, 12, 1)
    versions[-1] = save(tmp_path, 4, body, moved, width=100)
    report = score(CASES["lid_recess"], versions)
    assert report["evidence"]["label_only"]["removed_mm3"] == 180
    assert report["checks"]["unchanged_box"] and not report["checks"]["label_only"]


def test_slider_evidence_requires_a_usable_range(tmp_path):
    versions = positive("lid_recess", tmp_path)
    path = versions[0] / "result.json"
    raw = json.loads(path.read_text())
    del raw["param_specs"]["my_width"]["min"]
    path.write_text(json.dumps(raw))
    report = score(CASES["lid_recess"], versions)
    assert not report["checks"]["width_control_retained"] and not report["errors"]


def test_adjustable_tea_light_needs_estimated_provenance(tmp_path):
    versions = positive("tea_light", tmp_path)
    path = versions[0] / "result.json"
    raw = json.loads(path.read_text())
    raw["param_specs"]["lamp"]["provenance"] = "measured"
    path.write_text(json.dumps(raw))
    report = score(CASES["tea_light"], versions)
    assert report["checks"]["usable_estimated_pocket"]
    assert not report["checks"]["estimated_control"]


def test_tea_light_thin_hidden_floor_is_rejected(tmp_path):
    initial = save(tmp_path, 1, tea(37), estimate=36.2)
    thin = tea(39) - Pos(11, 0, -4.5) * Cylinder(3, 5)
    final = save(tmp_path, 2, thin)
    report = score(CASES["tea_light"], [initial, final])
    assert report["evidence"]["measured_clearance_and_floor"]["missing_floor_mm3"] > 0
    assert not report["checks"]["measured_clearance_and_floor"]


def test_stand_can_be_recentered_with_its_ring(tmp_path):
    original = save(tmp_path, 1, *ring(0.3))
    shifted = save(tmp_path, 2, *(s.translate((2, 3, 0)) for s in ring(0.6)))
    assert score(CASES["ring_stand"], [original, shifted])["passed"]


def test_interference_invalidates_the_assembly(tmp_path):
    stand, washer = ring(0.3)
    faulty = save(tmp_path, 1, stand, washer.translate((1, 0, 0)))
    report = score(CASES["ring_stand"], [faulty, None])
    assert "turn_1" in report["errors"]
    assert report["score"] == 0
