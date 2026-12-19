"""Assembled profiles inside actual contract checks and their STEP replay."""

import json
from types import SimpleNamespace

import pytest
from build123d import Box, Cylinder, Pos
from pydantic import ValidationError

from hotend_engine.checks.contract import target_sha256
from hotend_engine.checks.functional import interface
from hotend_engine.measure import run_queries
from hotend_engine.parts import NamedPart
from hotend_fit.contract import FunctionalInterface


def requirement(behavior="slide", **options):
    if behavior in ("slide", "retention"):
        options.setdefault("travel_mm", -2)
    return FunctionalInterface.model_validate({
        "kind": "interface", "between": ["item", "holder"], "behavior": behavior,
        "id": "gauge", "provenance": "guessed", **options,
    })


def pair(item, holder):
    return [NamedPart("item", item, "#eeeeee"), NamedPart("holder", holder, "#363636")]


def measure(parts, *args, **kwargs):
    return interface(SimpleNamespace(parts=parts), requirement(*args, **kwargs))


@pytest.mark.parametrize("limits", [
    {}, {"side_gap": [0.25, 0.12]}, {"side_gap": [0.1, True]}, {"floor": [0.1, 2]},
    {"bad": [1, 2]}, {"radial_gap": [-0.1, 1]}, {"side_gap": [0.1, float("inf")]},
    {"radial_gap": [0.15, 0.2], "side_gap": [0.1, 1]}, {"axial_play": [1, 4]},
])
def test_incoherent_limits_rejected(limits):
    with pytest.raises(ValidationError):
        requirement(profile_limits=limits)


def test_declaration_omitted_by_default_and_limits_bound_to_target():
    ref = requirement()
    assert "profile_limits" not in ref.model_dump_json()
    a = requirement(profile_limits={"side_gap": [0.15, 0.3]})
    b = requirement(profile_limits={"side_gap": [0.15, 0.4]})
    assert len({target_sha256(r) for r in (ref, a, b)}) == 3


def test_closest_gap_can_pass_while_the_opposite_wall_is_too_far_away():
    parts = pair(Pos(0.10, 0, 0) * Box(6, 5, 8), Box(14, 12, 22) - Box(6.6, 5.4, 26))
    assert measure(parts, min_gap_mm=0.15, max_gap_mm=0.3)[0] is True
    ok, text, data = measure(parts, profile_limits={"side_gap": [0.15, 0.3]})
    assert ok is False and "side_gap" in text
    assert data["profile_mm"]["side_gap"] == pytest.approx([0.2, 0.4])
    assert measure(parts, profile_limits={"side_gap": [0.2, 0.4]})[0] is True


def test_square_first_contact_respects_axis_and_cannot_replace_the_requested_drive():
    parts = pair(Box(5, 5, 12), Cylinder(7, 7) - Box(5.3, 5.3, 14))
    ok, _, data = measure(parts, "drive", max_play_deg=4)
    assert ok and 3 < data["first_contact_deg"] < 4
    assert measure(parts, "drive", max_play_deg=3)[0] is False
    assert measure(parts, "drive", max_play_deg=4, origin=[0.3, 0, 1])[0] is None
    assert measure(parts, "drive", max_play_deg=4, profile_limits={"radial_gap": [0, 1]})[0] is None


def test_a_retainer_can_stop_too_late_and_its_shoulder_can_be_too_small():
    pin = Cylinder(2.5, 14) + Pos(0, 0, 8) * Cylinder(4.75, 2)
    collar = Cylinder(8, 12) - Cylinder(2.7, 17)
    goals = {"axial_play": [0.9, 1.1], "shoulder_overlap": [2, 3], "radial_gap": [0.1, 0.25]}
    for parts, direction in [(pair(pin, collar), -2), (pair(collar, pin), 2)]:
        def check(limits, parts=parts, direction=direction):
            return measure(parts, "retention", travel_mm=direction, profile_limits=limits)[0]

        assert check(goals) is True
        assert check(goals | {"axial_play": [0.2, 0.8]}) is False
        assert check(goals | {"shoulder_overlap": [2.2, 3]}) is False
        assert measure(parts, "retention", travel_mm=-direction, profile_limits=goals)[0] is False


def test_contact_alone_cannot_certify_flushness_or_floor():
    parts = pair(Pos(0, 0, 1.5) * Cylinder(4, 3), Box(14, 14, 6) - Pos(0, 0, 2) * Cylinder(4.1, 4))
    options = {"seat_at": [1, 0, 0], "gap_mm": 0}
    limits = {"floor": [3, 5], "flush": [-0.02, 0.02], "seat_depth": [3, 3]}
    assert measure(parts, "seat", profile_limits=limits, **options)[0] is True
    assert measure(parts, "seat", profile_limits={"floor": [4, 5]}, **options)[0] is False
    parts[0] = NamedPart("item", Pos(0, 0, 1.6) * Cylinder(4, 3.2), "#cccccc")
    assert measure(parts, "seat", profile_limits=limits, **options)[0] is False


def test_unsupported_stock_does_not_hide_a_real_interference():
    base = Box(20, 20, 7) - Cylinder(4.1, 12) - Pos(8, 0, 0) * Cylinder(1, 12)
    for radius, verdict in [(4, None), (5, False)]:
        parts = pair(Cylinder(radius, 10), base)
        assert measure(parts, profile_limits={"radial_gap": [0, 1]})[0] is verdict


def test_query_is_read_only_and_never_reuses_a_different_axis():
    parts = pair(Cylinder(3.5, 15), Cylinder(6, 9) - Cylinder(3.67, 16))
    q = {"kind": "joint_profile", "moving": "item", "fixed": "holder", "axis": "z"}
    rows = run_queries(parts, (q, q | {"axis": "x"}, q | {"fixed": "item"},
                               q | {"axis": "Z"}, q | {"extra": 2}, q))
    assert rows[0] == rows[-1] and rows[0]["ok"]
    assert rows[0]["radial_gap_mm"] == pytest.approx(0.17)
    assert rows[0]["bore_type"] == "through" and rows[0]["kind"] == q["kind"]
    assert len(json.dumps(rows[0])) < 1500
    assert all(not r["ok"] for r in rows[1:-1])



@pytest.mark.parametrize("reverse", [True, False])
def test_profile_rejects_tipping_or_pivoting_on_a_remote_axis(reverse):
    shaft = Box(10, 6, 22)
    case = Box(24, 24, 12) - Box(13, 13, 16)
    parts = pair(case, shaft) if reverse else pair(shaft, case)
    for axis, origin in [("x", [0, 0, 0]), ("z", [0, 80, 0])]:
        ok, _, _ = measure(parts, "drive", max_play_deg=5, axis=axis, origin=origin)
        assert ok is None
    assert measure(parts, "drive", max_play_deg=5, origin=[0, 0, 0])[0] is False


def test_a_corner_can_hit_between_all_scheduled_angular_samples():
    parts = pair(Box(10, 2, 22), Box(25, 25, 12) - Box(10.1, 10.1, 16))
    ok, message, data = measure(parts, "free_rotation", origin=[0, 0, 0],
                                profile_limits={"side_gap": [0, 5]})
    assert ok is False and "corner" in message
    assert 0 < data["first_contact_deg"] < 11


def test_submicron_interference_over_a_large_area_still_blocks_drive():
    parts = pair(Box(35, 35, 100), Box(50, 50, 80) - Box(34.9999992, 34.9999992, 90))
    ok, _, data = measure(parts, "drive", max_play_deg=5, profile_limits={"side_gap": [0, 0.4]})
    assert ok is False and data["overlap_mm3"] > 0.001
