"""Independent examples for turned stock in world coordinates."""

import json

import pytest
from build123d import Box, Cylinder, Pos, Rot, export_step, import_step

from hotend_engine.checks.turned import inspect_turned


def _collar():
    return Cylinder(13, 11) - Cylinder(4.3, 20)


@pytest.mark.parametrize(("axis", "orientation"), [
    ("z", (0, 0, 0)), ("x", (0, 90, 0)), ("y", (-90, 0, 0)),
])
@pytest.mark.parametrize("reverse", [True, False])
def test_coaxial_journal_measures_both_directions_in_the_world_frame(axis, orientation, reverse):
    center = [-27, 12, 15]
    place = Pos(*center) * Rot(*orientation)
    pin = place * Pos(0, 0, -1.5) * Cylinder(4, 19)
    socket = place * _collar()
    r = inspect_turned(socket, pin, axis) if reverse else inspect_turned(pin, socket, axis)
    assert r["pin"] == ("fixed" if reverse else "moving")
    assert r["socket"] != r["pin"]
    assert r["axis"] == axis and r["center"] == pytest.approx(center)
    assert r["kind"] == "through" and r["socket_stock"] == "cylinder"
    assert r["heads"] == [None, None] and r["seat_depth_mm"] is None
    assert r["shaft_diameter_mm"] == pytest.approx(8)
    assert r["bore_diameter_mm"] == pytest.approx(8.6)
    assert r["socket_diameter_mm"] == pytest.approx(26)
    assert r["radial_gap_mm"] == pytest.approx(0.3)
    assert r["engagement_mm"] == pytest.approx(11)
    t = center["xyz".index(axis)]
    assert r["shaft_span_mm"] == pytest.approx([t - 11, t + 8])
    assert r["bore_span_mm"] == pytest.approx([t - 5.5, t + 5.5])
    assert r["projection_mm"] == pytest.approx([5.5, 2.5])
    json.dumps(r, allow_nan=False)


@pytest.mark.parametrize("second", [False, True])
def test_integral_shoulders_retain_their_direction_on_step_import(tmp_path, second):
    shaft = Pos(0, 0, 0.5) * Cylinder(4, 14)
    pin = shaft + Pos(0, 0, -8) * Cylinder(6, 3)
    if second:
        pin += Pos(0, 0, 8.5) * Cylinder(7.5, 2)
    place = Pos(3, 7, -12) * Rot(0, 90, 0)
    pin, hub = place * pin, place * _collar()
    for name, part in [("plunger", pin), ("bearing", hub)]:
        export_step(part, tmp_path / f"{name}.step")
    for p, b in ((pin, hub), (import_step(tmp_path / "plunger.step"),
                              import_step(tmp_path / "bearing.step"))):
        r = inspect_turned(p, b, "x")
        assert r["projection_mm"] == pytest.approx([1, 2])
        assert r["shaft_span_mm"] == pytest.approx([-3.5, 10.5])
        assert r["pin_span_mm"] == pytest.approx([-6.5, 12.5 if second else 10.5])
        low, high = r["heads"]
        assert low == pytest.approx({"diameter_mm": 12, "thickness_mm": 3,
                                     "shoulder_overlap_mm": 1.7, "play_mm": 1})
        if second:
            assert high == pytest.approx({"diameter_mm": 15, "thickness_mm": 2,
                                          "shoulder_overlap_mm": 3.2, "play_mm": 2})
        else:
            assert high is None


def test_too_small_flange_is_not_a_stop_even_when_both_parts_are_valid():
    screw = Cylinder(4, 18) + Pos(0, 0, 10) * Cylinder(4.2, 2)
    r = inspect_turned(screw, _collar(), "z")
    assert r["heads"][1]["shoulder_overlap_mm"] == pytest.approx(-0.1)
    assert r["heads"][1]["play_mm"] is None


@pytest.mark.parametrize("stock", ["box", "cylinder"])
@pytest.mark.parametrize("direction", [1, -1])
def test_pocket_floor_and_flush_are_distinct_on_both_sides_of_a_part(stock, direction, tmp_path):
    housing = Box(50, 30, 16) if stock == "box" else Cylinder(22, 16)
    socket = housing - Pos(0, 0, direction * 8) * Cylinder(6.45, 10)
    # A five mm deep pocket with a 4 mm insert held 0.3 mm clear of the floor.
    insert = Pos(0, 0, direction * 5.3) * Cylinder(6, 4)
    place = Pos(2, 13, 1) * Rot(-90, 0, 0)
    socket, insert = place * socket, place * insert
    export_step(socket, tmp_path / "recess.step")
    r = inspect_turned(insert, import_step(tmp_path / "recess.step"), "y")
    assert r["kind"] == "blind" and r["opening_sign"] == direction
    assert r["socket_stock"] == stock
    assert r["socket_size_mm"] == pytest.approx([50, 16, 30] if stock == "box" else [44, 16, 44])
    assert r["floor_mm"] == pytest.approx(11)
    assert r["seat_depth_mm"] == pytest.approx(5)
    assert r["seat_gap_mm"] == pytest.approx(0.3)
    assert r["flush_mm"] == pytest.approx(-0.7)
    assert r["engagement_mm"] == pytest.approx(4)


def test_signed_misses_and_partial_engagement_are_not_coerced_to_pass():
    pin = Pos(0, 0, 6) * Cylinder(4.5, 5)
    r = inspect_turned(pin, _collar(), "z")
    assert r["radial_gap_mm"] == pytest.approx(-0.2)
    assert r["engagement_mm"] == pytest.approx(2)
    assert r["projection_mm"] == pytest.approx([-9, 3])
    pin = Cylinder(4, 10) + Pos(0, 0, 6) * Cylinder(7, 2)
    r = inspect_turned(pin, _collar(), "z")
    assert r["heads"][1]["play_mm"] == pytest.approx(-0.5)


def test_no_shared_journal_or_ambiguous_material_abstains():
    pin, socket = Cylinder(4, 18), _collar()
    for a in (
        Pos(0.1, 0, 0) * pin,
        Pos(0, 0, 14.5) * pin,  # touches the end without axial engagement
        Pos(0, 0, 20) * pin,
        Rot(0, 3, 0) * pin,
        pin - Cylinder(0.7, 30),
        pin - Pos(4, 0, 0) * Box(1, 10, 24),
        pin + Pos(0, 0, 9.5) * Cylinder(2, 1) + Pos(0, 0, 10.5) * Cylinder(1, 1),
    ):
        assert inspect_turned(a, socket, "z") is None
    for part in (
        socket - Rot(0, 90, 0) * Cylinder(0.25, 50),
        socket - Pos(9, 0, 0) * Box(1, 1, 1),  # hidden void
        socket - Pos(0, 0, 5.5) * Cylinder(6, 4),  # counterbore
        socket + Pos(4.3, 0, 0) * Box(0.6, 1, 1),
        Cylinder(13, 11) - Cylinder(4.3, 9),
        Box(15, 22, 18) - Pos(1, 0, 0) * Cylinder(5, 22),
        pin,
    ):
        assert inspect_turned(pin, part, "z") is None
    assert inspect_turned(pin, socket, "x") is None
    assert inspect_turned(pin, socket, "") is None
