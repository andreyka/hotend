"""Independent bevel checks on straight, tapered and incomplete tooth faces."""

import json
import math

import pytest
from bd_warehouse.gear import SpurGear
from build123d import Axis, Vector

from hotend_engine.checks.gear_profile import bevel_taper
from hotend_fit.recipes.bevel_pair import bevel_pair


@pytest.fixture(scope="module")
def gears():
    return bevel_pair((3, -7, 1), "-z", "+x", (14, 19), 2, 4.5, backlash=0.25)


@pytest.mark.parametrize(("index", "teeth", "other", "axis"), [
    (0, 14, 19, (0, 0, -1)), (1, 19, 14, (1, 0, 0)),
])
def test_taper_on_both_members_in_oblique_frame(gears, index, teeth, other, axis):
    module = 2 * (1 - 0.28 / 2)
    center = Vector(3, -7, 1) + Vector(axis) * (module * other / 2)
    body = gears[index].rotate(Axis.Y, 37)
    origin = center.rotate(Axis.Y, 37)
    outward = Vector(axis).rotate(Axis.Y, 37) * 2
    result = bevel_taper(body, origin, outward, teeth, other, module)
    assert result["ok"] and result["measured"], result
    assert result["expected_slope"] == pytest.approx(teeth / other)
    assert result["section_spacing_mm"] == pytest.approx(0.2 * module)
    assert result["slope_ratio"] == pytest.approx(1.0, abs=0.12)
    assert result["inner_mean_radius_mm"] < result["outer_mean_radius_mm"]
    assert json.loads(json.dumps(result, allow_nan=False)) == result


def test_flat_teeth_report_zero_slope():
    gear = SpurGear(1.5, 16, 20, 2, align=None)
    result = bevel_taper(gear, (0, 0, 1), (0, 0, 1), 16, 14, 1.5)
    assert result["measured"] and not result["ok"]
    assert abs(result["observed_slope"]) < 1e-6
    assert "No appreciable taper" in result["reason"]


def test_reverse_mount_and_wrong_cone(gears):
    origin = (3, -7, 1 - 19 * 0.86)
    reverse = bevel_taper(gears[0], origin, (0, 0, 1), 14, 19, 1.72)
    assert reverse["measured"] and not reverse["ok"]
    assert reverse["observed_slope"] < 0 and "Reversed" in reverse["reason"]
    wrong = bevel_taper(gears[0], origin, (0, 0, -1), 14, 45, 1.72)
    assert wrong["measured"] and not wrong["ok"]
    assert "mate tooth count" in wrong["reason"]


@pytest.mark.parametrize("width", [0.2, 0.3])
def test_probe_outside_or_on_face_cannot_establish_taper(width):
    gear = SpurGear(1.5, 16, 20, width, align=None)
    result = bevel_taper(gear, (0, 0, width / 2), (0, 0, 1), 16, 14, 1.5)
    assert not result["ok"] and not result["measured"], result
    assert "Could not measure taper" in result["reason"]


@pytest.mark.parametrize(("axis", "other", "module"), [
    ((0, 0, 0), 19, 2), ((0, 0, 1), 19, math.inf), ((0, 0, 1), 0, 2),
])
def test_bad_probe_input_cannot_establish_taper(gears, axis, other, module):
    result = bevel_taper(gears[0], (0, 0, 0), axis, 14, other, module)
    assert not result["ok"] and not result["measured"]
    json.dumps(result, allow_nan=False)
