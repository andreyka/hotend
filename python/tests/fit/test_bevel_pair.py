"""Exercise assembled geometry, including contacts missed by a clearance-only test."""

import math

import pytest
from build123d import Axis, Vector

from hotend_engine.checks.intersect import boolean_solids
from hotend_fit.recipes.bevel_pair import bevel_pair


def overlap(a, b):
    return math.fsum(s.volume for s in boolean_solids(a, b, common=True))


@pytest.mark.parametrize(("first", "second", "driver", "driven", "teeth"), [
    ("+y", "-z", (0, 1, 0), (0, 0, -1), (13, 17)),
    ("-x", "+y", (-1, 0, 0), (0, 1, 0), (18, 14)),
])
def test_mesh_over_one_pitch(first, second, driver, driven, teeth):
    # Exercise both a reducer and an overdrive on other axes and away from the origin.
    apex = Vector(4.5, 13, -8)
    m, bore, face = 1.75, 4.5, 0.27
    a, b = bevel_pair(tuple(apex), first, second, teeth, m, bore,
                      face_fraction=face, backlash=0.23)
    n1, n2 = teeth
    for wheel, axle, other, toward in [(a, driver, n2, driven), (b, driven, n1, driver)]:
        assert wheel.is_valid and len(wheel.solids()) == 1
        reach = other * m / 2
        depths = [(v.center() - apex).dot(Vector(axle)) for v in wheel.vertices()]
        assert min(depths) == pytest.approx((1 - face) * reach)
        assert max(depths) == pytest.approx(reach)
        # A centered bore with material on both sides at the front and rear.
        for fraction in (0.05, 0.95):
            center = apex + Vector(axle) * (reach * (1 - face * fraction))
            for sign in (-1, 1):
                radial = Vector(toward) * sign
                assert not wheel.is_inside(center + radial * (bore / 2 - 0.01))
                assert wheel.is_inside(center + radial * (bore / 2 + 0.01))

    drive_axis, follower_axis = Axis(apex, driver), Axis(apex, driven)
    for step in range(5):
        # Both rotation axes point out from the common apex.
        angle = 360 * step / 5
        moved = a.rotate(drive_axis, angle / n1)
        follow = b.rotate(follower_axis, -angle / n2)
        assert overlap(moved, follow) < 1e-6
        if step == 1:
            # Reject both widely separated wheels and a mistaken sign convention.
            assert overlap(moved, b) > 0.1
            assert overlap(moved, b.rotate(follower_axis, angle / n2)) > 0.1


def test_declared_backlash_is_total_gap_at_outer_pitch_circles():
    m, gap = 2.25, 0.31
    a, b = bevel_pair((0, 0, 0), "+z", "+x", (14, 18), m, 5.0, backlash=gap)

    def width(gear, radius, reach, axial, radial):
        # Nearest flanks straddle one tooth on a and the facing gap on b.
        angles = []
        for vertex in gear.vertices():
            p = vertex.center()
            if math.isclose(p.dot(axial), reach) and math.isclose(p.dot(radial) ** 2 + p.Y**2,
                                                                 radius**2):
                angles.append(abs(math.atan2(p.Y, p.dot(radial))))
        return min(angles) * 2 * radius

    z, x = Vector(0, 0, 1), Vector(1, 0, 0)
    tooth = width(a, 7 * m, 9 * m, z, x)
    space = width(b, 9 * m, 7 * m, x, z)
    assert space - tooth == pytest.approx(gap, abs=1e-6)


@pytest.mark.parametrize(("changes", "message"), [
    ({"driven_axis": "-z"}, "perpendicular"),
    ({"teeth": (14.5, 19)}, "integer"),
    ({"teeth": (12, 26)}, "ratios"),
    ({"teeth": (200, 220)}, "integer"),
    ({"module": 0}, "module"),
    ({"backlash": 1.0}, "backlash"),
    ({"face_fraction": 0.5}, "face fraction"),
    ({"bore": 18}, "root"),
])
def test_reject_bad_pairs_before_export(changes, message):
    options = {"apex": (0, 0, 0), "driver_axis": "+z", "driven_axis": "+y",
               "teeth": (13, 19), "module": 1.8, "bore": 5}
    with pytest.raises(ValueError, match=message):
        bevel_pair(**(options | changes))
