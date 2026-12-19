"""The two shaft parts may move together even when their geometry transmits nothing."""

import json
import math
from types import SimpleNamespace

import pytest
from build123d import Box, Cylinder, Plane, Pos, Rot

from hotend_engine.checks import CheckEnv, engagement, motion, run_checks
from hotend_engine.checks.engagement import MAX_SHAFT_TESTS, shaft_engagement
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_motion

ORIGIN, AXIS = (0, 0, 0), (0, 0, 1)


def _flat(radius=5, flat=3):
    return Cylinder(radius, 10) - Pos(flat + 5, 0, 0) * Box(10, 20, 12)


def _hub(flat=3.1):
    return Cylinder(8, 6) - _flat(5.2, flat)


def _motion(driver, follower, *names):
    parts = [NamedPart("shaft", driver, "#009900"), NamedPart("wheel", follower, "#00aa00")]
    mechanism = {
        "joints": {"shaft": {"kind": "revolute", "origin": ORIGIN, "axis": AXIS, "travel": 20},
                   "wheel": {"kind": "revolute", "origin": (0, 0, 2), "axis": (0, 0, -2)}},
        "links": [{"kind": "shaft", "driver": "shaft", "follower": "wheel"}],
    }
    paths = [{"id": name, "mechanism": mechanism, "steps": 2} for name in names]
    return run_checks(CheckEnv(parts, BuildContext(None, None, None), CheckOptions(only=("motion",)),
                               motion=parse_motion({"paths": paths})))


def test_d_shaft_bounds_play_in_both_directions_on_the_starting_solids():
    shaft = _flat()
    center = tuple(shaft.center())
    row, = _motion(shaft, _hub(), "spin")
    assert row.status == "pass", row.message
    assert "angular play" in row.message and "Rigid coupling is assumed" in row.message
    link, = row.to_json()["data"]["links"]
    assert link["speed_ratio"] == -1
    report = link["engagement"]
    assert report["status"] == "blocked" and report["initial_overlap_mm3"] == 0
    assert report["pair_tests"] == MAX_SHAFT_TESTS == 1 + len(report["probes"])
    angles = {p["angle_deg"] for p in report["probes"] if p["overlap_mm3"] > 0.001}
    bounds = report["play_upper_by_direction_deg"]
    assert -bounds["negative"] in angles and bounds["positive"] in angles
    assert report["play_upper_deg"] == sum(bounds.values())
    # First physical contact occurs when the corner (3, 4) reaches x=3.1.
    contact = math.degrees(math.acos(3 / 5) - math.acos(3.1 / 5))
    assert all(contact < upper < contact + 0.4 for upper in bounds.values())
    assert tuple(shaft.center()) == pytest.approx(center)


def test_round_sliding_fit_warns_despite_collision_free_synchronous_moves():
    row, = _motion(Cylinder(5, 10), Cylinder(8, 6) - Cylinder(5.2, 10), "spin")
    assert row.data["poses_checked"] == 3 and row.status == "warn"
    assert "unverified" in row.message and "assumes rigid coupling" in row.message
    report = row.data["links"][0]["engagement"]
    assert report["status"] == "free_at_samples" and report["play_upper_deg"] is None
    assert all(p["overlap_mm3"] == 0 for p in report["probes"])


def test_loose_d_only_blocks_when_a_larger_probe_is_allowed():
    shaft, wheel = _flat(), _hub(flat=4.3)
    small = shaft_engagement(shaft, wheel, ORIGIN, AXIS, max_play_deg=0.4)
    assert small["status"] == "free_at_samples"
    assert {p["angle_deg"] for p in small["probes"][:2]} == {-0.4, 0.4}
    large = shaft_engagement(shaft, wheel, ORIGIN, AXIS, max_play_deg=30)
    assert large["status"] == "blocked"
    assert all(10 < angle <= 30 for angle in large["play_upper_by_direction_deg"].values())


def test_one_way_block_on_an_oblique_translated_line_reverses_with_axis():
    origin = (5, -13, 8)
    frame = Plane(origin, z_dir=(3, 4, 0))
    shaft, wheel = frame * (Rot(Z=3) * _flat()), frame * _hub(flat=3.3)
    for axis, side in [((6, 8, 0), "positive"), ((-3, -4, 0), "negative")]:
        report = shaft_engagement(shaft, wheel, origin, axis, max_play_deg=5)
        assert report["status"] == "one_sided" and report["play_upper_deg"] is None
        assert 0 < report["play_upper_by_direction_deg"][side] < 5


def test_square_drive_still_blocks_when_the_probe_limit_repeats_the_starting_pose():
    shaft, wheel = Box(5, 5, 10), Cylinder(8, 6) - Box(5.2, 5.2, 10)
    report = shaft_engagement(shaft, wheel, ORIGIN, AXIS, max_play_deg=90)
    assert report["status"] == "blocked"
    assert all(p["overlap_mm3"] == 0 for p in report["probes"][:2])
    assert report["play_upper_deg"] < 10


def test_initial_clash_cannot_supply_bidirectional_evidence():
    shaft, wheel = _flat(), _hub(flat=2.9)
    report = shaft_engagement(shaft, wheel, ORIGIN, AXIS)
    assert report["status"] == "clash" and report["initial_overlap_mm3"] > 0.001
    assert report["probes"] == [] and report["pair_tests"] == 1
    row, = _motion(shaft, wheel, "spin")
    assert row.status == "fail" and row.data["collision"]["step"] == 0


def test_axial_separation_needs_external_hardware_not_a_geometric_lock(monkeypatch):
    wheel = Cylinder(8, 6) - Cylinder(2, 10)
    # The path itself uses the whole budget. Axial separation is invariant under rotation.
    monkeypatch.setattr(motion, "MAX_PAIR_TESTS", 3)
    row, = _motion(wheel, Pos(0, 0, 8) * wheel, "spin")
    assert row.status == "pass" and "external shaft" in row.message
    report = row.data["links"][0]["engagement"]
    assert report["status"] == "separated" and report["axial_gap_mm"] == pytest.approx(2)
    assert report["pair_tests"] == 0 and report["play_upper_deg"] is None


def test_budget_is_shared_across_paths_after_reserving_scheduled_poses(monkeypatch):
    monkeypatch.setattr(motion, "MAX_PAIR_TESTS", 6 + MAX_SHAFT_TESTS)
    first, second = _motion(_flat(), _hub(), "spin", "again")
    assert first.status == "pass" and second.status == "warn"
    assert first.data["poses_checked"] == second.data["poses_checked"] == 3
    report = second.data["links"][0]["engagement"]
    assert report["status"] == "inconclusive" and report["pair_tests"] == 0
    assert "pair budget" in second.message


@pytest.mark.parametrize("bad", [math.nan, -1, 0, math.inf, None])
def test_incomplete_or_invalid_intersections_never_count_as_free_or_blocked(monkeypatch, bad):
    def broken(*args, **kwargs):
        if bad is None:
            raise RuntimeError("private CAD diagnostic")
        return [SimpleNamespace(volume=bad)]

    monkeypatch.setattr(engagement, "boolean_solids", broken)
    report = shaft_engagement(_flat(), _hub(), ORIGIN, AXIS)
    assert report["status"] == "inconclusive" and report["play_upper_deg"] is None
    assert "private" not in json.dumps(report, allow_nan=False)


def test_bad_axes_limits_and_ambiguous_geometry_are_inconclusive():
    shaft, wheel = _flat(), _hub()
    assert shaft_engagement(shaft, wheel, ORIGIN, ORIGIN)["status"] == "inconclusive"
    for limit in (0, -1, True, 181, math.nan):
        report = shaft_engagement(shaft, wheel, ORIGIN, AXIS, max_play_deg=limit)
        assert report["status"] == "inconclusive" and report["pair_tests"] == 0
    pair = shaft + Pos(30, 0, 0) * shaft
    assert shaft_engagement(pair, wheel, ORIGIN, AXIS)["status"] == "inconclusive"
