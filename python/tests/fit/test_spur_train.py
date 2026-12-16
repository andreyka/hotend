"""Exercise the spur recipe on layouts other than its example."""

import math
from types import SimpleNamespace

import pytest

from hotend_engine.checks.motion import check_motion
from hotend_fit.contract import parse_motion
from hotend_fit.recipes.spur_train import train


def test_offset_idler_with_odd_counts_meshes_at_both_contact_angles():
    # 30 and 38 mm spacing. The second mesh does not lie on the first axis.
    centers = [(7, -3), (25, 21), (25, 59)]
    teeth = [13, 17, 21]
    parts = train(centers, teeth, 5, 8, 0.13, 0.24, 2.5)
    assert list(parts) == ["driver", "idler", "driven"]
    joints = {}
    for (name, solid), (x, y) in zip(parts.items(), centers, strict=True):
        # Tooth clocking must leave every shaft flat pointing toward +X.
        assert not solid.is_inside((x + 2.60, y, 2.5))
        assert solid.is_inside((x + 2.66, y, 2.5))
        assert not solid.is_inside((x - 4.10, y, 2.5))
        assert solid.is_inside((x - 4.16, y, 2.5))
        joints[name] = {"kind": "revolute", "origin": [x, y, 2.5], "axis": [0, 0, 1]}
    joints["driver"]["travel"] = 360 / teeth[0]
    links = [
        {"kind": "spur", "driver": "driver", "follower": "idler",
         "teeth": [13, 17], "module_mm": 2},
        {"kind": "spur", "driver": "idler", "follower": "driven",
         "teeth": [17, 21], "module_mm": 2},
    ]
    path = {"id": "turn", "steps": 6, "mechanism": {"joints": joints, "links": links}}
    env = SimpleNamespace(
        motion=parse_motion({"paths": [path]}),
        parts=[SimpleNamespace(name=k, shape=s) for k, s in parts.items()],
    )
    row, = check_motion(env)
    assert row.status == "pass", row.message
    assert row.data["poses_checked"] == 7
    reports = row.data["links"]
    assert len(reports) == 2
    assert math.prod(r["speed_ratio"] for r in reports) == pytest.approx(13 / 21)
    for mesh in reports:
        assert min(mesh["locked_overlap_mm3"]) > 0.001


def test_round_bores_high_tooth_count_and_backlash_at_pitch_radius():
    # The root circle on a larger wheel lies outside the base circle.
    gears = train([(0, 0), (0, 24)], [12, 36], 4, 3, 0.1, 0.12)
    for gear, y in zip(gears.values(), [0, 24], strict=True):
        assert gear.is_valid and len(gear.solids()) == 1
        for sign in [-1, 1]:
            assert not gear.is_inside((sign * 1.59, y, 2))
            assert gear.is_inside((sign * 1.61, y, 2))
    # A centered tooth loses a quarter of pair backlash on each flank.
    pitch = 6
    half_width = (math.pi / 2 - 0.12 / 2) / 2
    for sign in [-1, 1]:
        for delta, inside in [(-0.01, True), (0.01, False)]:
            a = sign * (half_width + delta) / pitch
            assert gears["driver"].is_inside((pitch * math.cos(a), pitch * math.sin(a), 2)) == inside


@pytest.mark.parametrize(("changes", "reason"), [
    ({"centers": [(0, 0)]}, "two or three"),
    ({"centers": [(0, 0, 0), (18, 0, 1)]}, "XY"),
    ({"teeth": [12.5, 22]}, "whole"),
    ({"teeth": [11, 22]}, "whole"),
    ({"shaft": 16}, "roots"),
    ({"flat": 1.95}, "engagement"),
    ({"gap": -0.05}, "nonnegative"),
    ({"backlash": 3}, "tooth tip"),
    ({"centers": [(0, 0), (18, 0), (40, 0)], "teeth": [18, 18, 18]}, "same module"),
    ({"centers": [(0, 0), (18, 0), (0, 0)], "teeth": [18, 18, 18]}, "separate"),
])
def test_invalid_train_dimensions_are_actionable(changes, reason):
    inputs = {"centers": [(0, 0), (18, 0)], "teeth": [18, 18], "face": 3,
              "shaft": 4, "gap": 0.1, "backlash": 0.12}
    with pytest.raises(ValueError, match=reason):
        train(**(inputs | changes))
