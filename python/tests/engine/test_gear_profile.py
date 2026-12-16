"""Inspect the real gear section, independent of declarations and part labels."""

import json
import math

import pytest
from bd_warehouse.gear import SpurGear
from build123d import (
    Axis,
    Box,
    Compound,
    Cylinder,
    Polygon,
    Pos,
    export_brep,
    extrude,
    import_brep,
)

from hotend_engine.checks.gear_profile import gear_profile, section_bore

CENTER = (0, 0, 3)
Z = (0, 0, 1)


@pytest.fixture(scope="module")
def gear():
    return SpurGear(1, 16, 20, 6, align=None) - Pos(*CENTER) * Cylinder(2, 8)


def profile(teeth, *, shift=0, amplitude=0.8, phase=0.0):
    """A simplified rack-like flank allows a bad pitch without deleting a tooth."""
    points = []
    for i in range(teeth):
        center = i + phase + (shift if i == 2 else 0)
        for offset, side in [(-0.35, -1), (-0.17, 1), (0.17, 1), (0.35, -1)]:
            angle = math.tau * (center + offset) / teeth
            r = teeth / 2 + side * amplitude
            points.append((r * math.cos(angle), r * math.sin(angle)))
    return extrude(Polygon(*points, align=None), amount=6)


@pytest.mark.parametrize("teeth", [4, 7, 53, 160])
def test_count_on_a_complete_turn_including_wraparound(teeth):
    result = gear_profile(profile(teeth, phase=0.09), CENTER, Z, teeth, 1)
    assert result["ok"] and result["teeth"] == teeth, result
    assert result["samples"] == teeth * 12
    assert result["pitch_radius_mm"] == teeth / 2


def test_arbitrary_shaft_in_world_frame_after_brep_roundtrip(gear, tmp_path):
    origin = (60, -15, 12)
    direction = (1, -1, math.sqrt(6))
    placed = (gear.translate((0, 0, -3)).rotate(Axis.Z, 7.5).rotate(Axis.X, 30)
              .rotate(Axis.Z, 45).translate(origin))
    path = tmp_path / "pinion.brep"
    export_brep(placed, path)
    shape = import_brep(path)
    for d in (direction, tuple(-x for x in direction)):
        result = gear_profile(shape, origin, d, 16, 1, spur_face=True)
        assert result["spur_face"]["interval_mm"] == pytest.approx([-3, 3])
        assert result["ok"] and result["teeth"] == 16, result
        assert 0.4 <= result["tooth_fraction"] <= 0.6
        assert json.loads(json.dumps(result, allow_nan=False)) == result
        assert section_bore(shape, origin, d, 8) == pytest.approx({"diameter_mm": 4, "offset_mm": 0})


def test_spur_face_stops_at_filled_gaps_and_ignores_extended_hub():
    # Tooth material alone extends into the flange. The gap samples stop
    # at its inner face, and the smaller hub never reaches pitch radius.
    wheel = profile(15) + Pos(0, 0, 7) * Cylinder(9, 2) + Pos(0, 0, -2) * Cylinder(4, 4)
    result = gear_profile(wheel, (0, 0, 1), (0, 0, -3), 15, 1, spur_face=True)
    assert result["ok"]
    assert result["spur_face"]["interval_mm"] == pytest.approx([-5, 1])
    assert result["spur_face"]["tooth_gap_pairs"] == 8


def test_spur_face_stops_at_first_break_in_tooth_material():
    wheel = profile(7) - Pos(0, 0, 4) * (Cylinder(5, 1) - Cylinder(2, 2))
    result = gear_profile(wheel, CENTER, Z, 7, 1, spur_face=True)
    assert result["ok"]
    assert result["spur_face"]["interval_mm"] == pytest.approx([-3, 0.5])
    assert result["spur_face"]["tooth_gap_pairs"] == 7


def test_ambiguous_axial_edge_does_not_invalidate_the_pitch_section(gear):
    # A counterbore terminating exactly at pitch radius puts the axial
    # samples on a boundary. Its edge is below the working plane.
    wheel = gear - Pos(0, 0, 1) * Cylinder(8, 3)
    result = gear_profile(wheel, CENTER, Z, 16, 1, spur_face=True)
    assert result["ok"] and result["spur_face"] is None


def test_eccentric_bore_does_not_change_the_outer_pitch_profile():
    wheel = profile(16) - Pos(0.3, -0.4, 3) * Cylinder(2, 8)
    assert gear_profile(wheel, CENTER, Z, 16, 1)["ok"]
    assert section_bore(wheel, CENTER, Z, 8) == pytest.approx({"diameter_mm": 4, "offset_mm": 0.5})


def test_partial_or_missing_bores_do_not_supply_round_shaft_measurements():
    wheel = profile(16)
    hole = Pos(*CENTER) * Cylinder(2, 8)
    d_socket = hole - Pos(2.5, 0, 3) * Box(2, 6, 10)
    slot = hole + Pos(1, 0, 3) * Box(4, 1, 8)
    for body in (wheel, wheel - d_socket, wheel - slot, wheel - Pos(4, 0, 0) * hole):
        assert section_bore(body, CENTER, Z, 8) is None


def test_module_and_horizontal_shaft():
    gear = SpurGear(1.5, 17, 20, 6, align=None).rotate(Axis.Y, 90)
    result = gear_profile(gear, (3, 0, 0), (5, 0, 0), 17, 1.5)
    assert result["ok"] and result["pitch_radius_mm"] == 12.75, result


@pytest.mark.parametrize("radius", [7, 8, 9])
def test_plain_disk_including_one_tangent_to_pitch_has_no_teeth(radius):
    result = gear_profile(Cylinder(radius, 6), (0, 0, 0), Z, 16, 1)
    assert not result["ok"] and result["teeth"] == 0, result


def test_ring_of_holes_is_not_an_exposed_tooth_profile():
    disk = Cylinder(8, 6)
    for i in range(12):
        angle = math.tau * i / 12
        disk -= Pos(6 * math.cos(angle), 6 * math.sin(angle), 0) * Cylinder(0.7, 8)
    result = gear_profile(disk, (0, 0, 0), Z, 12, 1)
    assert not result["ok"] and "outer rim" in result["reason"]


def test_same_pitch_diameter_with_wrong_count(gear):
    result = gear_profile(gear, CENTER, Z, 20, 0.8)
    assert not result["ok"] and result["teeth"] == 16, result


def test_missing_tooth(gear):
    broken = gear - Pos(8.5, 0, 3) * Box(3, 2.6, 8)
    result = gear_profile(broken, CENTER, Z, 16, 1)
    assert not result["ok"] and result["teeth"] == 15, result


def test_nonuniform_spacing_and_barely_rippled_rim():
    for wheel in (profile(16, shift=0.2), profile(16, amplitude=0.12)):
        result = gear_profile(wheel, CENTER, Z, 16, 1)
        assert not result["ok"] and result["teeth"] == 16, result


@pytest.mark.parametrize(("center", "axis"), [
    ((0.12, 0, 3), Z), ((0, -0.75, 3), Z), ((0, 0, 8), Z), ((0, 0, 0), Z),
    (CENTER, (1, 0, 0)), (CENTER, (1, 1, 1)),
])
def test_wrong_center_axis_or_working_plane(gear, center, axis):
    result = gear_profile(gear, center, axis, 16, 1)
    assert not result["ok"] and result["reason"], result


@pytest.mark.parametrize(("center", "axis", "teeth", "module"), [
    (CENTER, (0, 0, 0), 16, 1), ((math.inf, 0, 0), Z, 16, 1),
    (CENTER, (0, math.nan, 0), 16, 1), (CENTER, Z, 3, 1), (CENTER, Z, 161, 1),
    (CENTER, Z, 16, math.nan), (CENTER, Z, 16, 0), (CENTER, Z, 16, math.inf),
])
def test_invalid_inputs_never_claim_a_count(gear, center, axis, teeth, module):
    result = gear_profile(gear, center, axis, teeth, module)
    assert result["ok"] is False and result["teeth"] is None and result["reason"]
    json.dumps(result, allow_nan=False)


def test_incomplete_geometry_never_passes(gear):
    for body in (None, Compound(children=[gear, Pos(25, 0) * Cylinder(1, 1)])):
        result = gear_profile(body, CENTER, Z, 16, 1)
        assert not result["ok"] and result["teeth"] is None and result["reason"]


@pytest.mark.parametrize("limit", ["_MAX_FACES", "_MAX_HITS"])
def test_budget_exhaustion_never_claims_a_partial_profile(monkeypatch, gear, limit):
    monkeypatch.setattr(f"hotend_engine.checks.gear_profile.{limit}", 1)
    result = gear_profile(gear, CENTER, Z, 16, 1)
    assert not result["ok"] and result["teeth"] is None and result["reason"]
