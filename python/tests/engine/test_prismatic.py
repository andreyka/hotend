"""Independent solid and exported-geometry exercises for the prismatic inspector."""

import json
import math

import pytest
from build123d import Box, Cylinder, Pos, Rot, chamfer, export_step, import_step

from hotend_engine.checks import prismatic
from hotend_engine.checks.prismatic import inspect_prismatic


@pytest.mark.parametrize("axis", "xyz")
def test_rectangular_channel_measures_each_side_in_world_frame(axis):
    i = "xyz".index(axis)
    u, v = (n for n in range(3) if n != i)

    def vec(length, width, height):
        values = [0., 0., 0.]
        values[i], values[u], values[v] = length, width, height
        return values

    mount = Pos(42, -91, -11)
    origin = Pos(*vec(0, -2, 1))
    guide = Box(*vec(40, 13, 16)) - origin * Box(*vec(46, 7, 8))
    bar = Pos(*vec(6, -1.9, 1.25)) * Box(*vec(15, 6, 6))
    result = inspect_prismatic(mount * bar, mount * guide, axis)
    assert result["stock"] == "box" and result["closed"]
    assert result["fixed_center"] == pytest.approx([42, -91, -11])
    assert result["opening_size"] == pytest.approx(vec(40, 7, 8))
    assert result["moving_size"] == pytest.approx(vec(15, 6, 6))
    assert result["gaps_mm"] == pytest.approx({
        "-" + "xyz"[u]: 0.6, "+" + "xyz"[u]: 0.4,
        "-" + "xyz"[v]: 1.25, "+" + "xyz"[v]: 0.75,
    })
    assert result["margins_mm"] == pytest.approx({"-" + axis: 18.5, "+" + axis: 6.5})
    assert result["engagement_mm"] == pytest.approx(15)
    assert result["play_deg"] is None  # the shaft is off center
    json.dumps(result, allow_nan=False)


@pytest.mark.parametrize("sign", [-1, 1])
def test_open_guide_does_not_invent_a_lid_or_call_floor_contact_a_tight_side(sign):
    rail = Box(20, 60, 12) - Pos(0, 0, 6 * sign) * Box(9, 70, 10)
    runner = Pos(0, 0, 5 * sign) * Box(8, 18, 8)
    result = inspect_prismatic(runner, rail, "y")
    open_side, floor = ("+z", "-z") if sign == 1 else ("-z", "+z")
    assert not result["closed"] and result["open_side"] == open_side
    assert result["gaps_mm"][open_side] is None
    assert result["gaps_mm"][floor] == pytest.approx(0)
    assert result["gaps_mm"]["-x"] == pytest.approx(0.5)
    assert result["play_deg"] is None
    above = Pos(0, 0, sign * 7) * runner
    assert inspect_prismatic(above, rail, "y") is None


@pytest.mark.parametrize(("axis", "rotation"),
                         [("x", (0, 90, 0)), ("y", (-90, 0, 0)), ("z", (0, 0, 0))])
def test_drive_after_step_reimport_has_full_engagement_and_angular_stop(tmp_path, axis, rotation):
    mount = Pos(-14, 13, 77) * Rot(*rotation)
    key = mount * Box(9, 9, 29)
    socket = mount * (Cylinder(17, 11) - Box(9.4, 9.4, 14))

    def readback(name, shape):
        path = tmp_path / f"{name}.step"
        assert export_step(shape, path)
        return import_step(path)

    result = inspect_prismatic(readback("key", key), readback("socket", socket), axis)
    assert result["stock"] == "cylinder" and result["closed"]
    assert result["engagement_mm"] == pytest.approx(11)
    assert sorted(result["fixed_size"]) == pytest.approx([11, 34, 34])
    assert list(result["gaps_mm"].values()) == pytest.approx([0.2] * 4)
    assert list(result["margins_mm"].values()) == pytest.approx([-9, -9])
    theta = math.radians(result["play_deg"])
    assert 0 < theta < math.pi / 4
    assert 9 * (math.cos(theta) + math.sin(theta)) == pytest.approx(9.4)


def test_line_to_line_square_drive_has_zero_play():
    hub = Cylinder(80, 16) - Box(70, 70, 20)
    fit = inspect_prismatic(Box(70, 70, 24), hub, "z")
    assert 0 <= fit["play_deg"] < 1e-8


def test_no_inferred_drive_at_corner_tangency_without_engagement_or_during_interference():
    shaft = Box(7, 7, 8)
    bore = 7 * math.sqrt(2)
    loose = Cylinder(14, 11) - Box(bore, bore, 15)
    assert inspect_prismatic(shaft, loose, "z")["play_deg"] is None
    socket = Cylinder(14, 11) - Box(7.4, 7.4, 15)
    out = inspect_prismatic(Pos(0, 0, 13) * shaft, socket, "z")
    assert out["engagement_mm"] == 0 and out["play_deg"] is None
    clash = inspect_prismatic(Pos(0.5, 0, 0) * shaft, socket, "z")
    assert clash["gaps_mm"]["+x"] == pytest.approx(-0.3)
    assert clash["play_deg"] is None


def test_nonuniform_paths_and_modified_profiles_are_inconclusive():
    stock = Box(24, 51, 14)
    tunnel = Box(6, 58, 5)
    rail = stock - tunnel
    runner = Box(5.6, 12, 4.6)
    stop = Pos(0, 17, 2.5) * Box(1, 0.03, 1)
    extra = Pos(9, 0, 0) * Cylinder(1.5, 20)
    for guide in (rail + stop, rail - extra, stock - Pos(0, 10, 0) * tunnel,
                  stock - Rot(0, 1, 0) * tunnel, stock, rail - Pos(0, 0, 4) * Box(3, 70, 8)):
        assert inspect_prismatic(runner, guide, "y") is None
    for candidate in (runner - Box(1, 3, 8), chamfer(runner.edges(), length=0.3),
                      Rot(0, 2, 0) * runner):
        assert inspect_prismatic(candidate, rail, "y") is None
    assert inspect_prismatic(runner, rail, "x") is None
    assert inspect_prismatic(runner, rail, "xy") is None


def test_missing_boolean_is_inconclusive(monkeypatch):
    def failed(*args, **kwargs):
        raise RuntimeError("kernel rejected the comparison")

    monkeypatch.setattr(prismatic, "boolean_solids", failed)
    assert inspect_prismatic(Box(3, 3, 3), Box(8, 8, 8) - Box(4, 4, 10), "z") is None
