"""Verify functional claims against actual solids, including incorrect declarations."""

import json

import pytest
from build123d import Box, Cylinder, Pos, RegularPolygon, Rot, extrude
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv
from hotend_engine.checks.contract import contract
from hotend_engine.checks.functional import interface, screen_intent
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import FunctionalInterface, parse_contract


def target(behavior, **kw):
    return FunctionalInterface.model_validate(dict(kind="interface", id="connection",
        between=["moving", "fixed"], behavior=behavior, provenance="measured", **kw))


def scene(first, second, *, intent=None, req=None):
    parts = [NamedPart("moving", first, "#123456"), NamedPart("fixed", second, "#654321")]
    goal = parse_contract({"name": "Check", "parts": ["moving", "fixed"],
                           "requirements": [req.model_dump(mode="json")]}) if req else None
    return CheckEnv(parts, BuildContext(None, None, None), CheckOptions(contract=True, interface_intent=intent),
                    contract=goal)


def clearance():
    return Cylinder(4, 16), Cylinder(10, 8) - Cylinder(4.1, 15)


def test_offset_orbit_cannot_fake_drive_or_suppress_discovery():
    req = target("drive", origin=[1, 0, 0], max_play_deg=15)
    env = scene(*clearance(), intent="drive", req=req)
    met, note, _ = interface(env, req)
    assert met is None and "axis" in note
    row, = screen_intent(env)
    assert row.data["actionable"] and row.data["met"] is False


def test_tipping_a_round_pin_about_another_axis_is_not_a_drive():
    req = target("drive", origin=[0, 0, 0], max_play_deg=8)
    env = scene(*(Rot(Y=90) * shape for shape in clearance()))
    assert interface(env, req)[0] is None
    assert interface(env, req.model_copy(update={"axis": "x"}))[0] is False


def test_bounded_recognition_reports_unverified_instead_of_an_engine_error():
    host = extrude(RegularPolygon(8, 520), amount=3) - Cylinder(5.2, 10)
    req = target("drive", origin=[0, 0, 0], max_play_deg=8)
    met, note, _ = interface(scene(Cylinder(5, 8), host), req)
    assert met is None and "axis" in note


def test_an_ambiguous_stepped_shaft_cannot_select_a_second_pair():
    pin = Cylinder(5, 6) + Pos(0, 0, 4) * Cylinder(3, 2)
    env = scene(pin, Cylinder(8, 10) - Cylinder(5.2, 14), intent="drive")
    env.parts.extend(NamedPart(n, Pos(30, 0, 0) * s, "#123456")
                     for n, s in zip(("another", "journal"), clearance(), strict=True))
    result, = screen_intent(env)
    assert result.data["met"] is None and not result.data["actionable"]


def test_a_freely_rotating_journal_can_be_the_goal():
    req = target("free_rotation", min_gap_mm=0.09, max_gap_mm=0.11)
    env = scene(*clearance(), intent="free_rotation", req=req)
    assert not screen_intent(env)
    row, = contract(env)
    assert row.status == "pass", row.message
    assert row.data["samples"] == 17 and row.data["sampled_only"]
    assert json.loads(row.data["interface_target"])["max_gap_mm"] == 0.11
    assert interface(env, target("free_rotation", min_gap_mm=0.2))[0] is False


def test_geometric_stop_is_opposite_of_clear_travel():
    bar = Box(4, 6, 6)
    plate = Pos(8, 0, 0) * Box(2, 20, 20)
    env = scene(bar, plate)
    for behavior, direction, verdict in (
        ("slide", 8, False), ("slide", -8, True),
        ("retention", 8, True), ("retention", -8, False),
    ):
        ok, _, data = interface(env, target(behavior, travel_mm=direction, axis="x"))
        assert ok is verdict
        if direction > 0:
            assert data["first_obstruction"] == 5.5
    intersecting = scene(bar, Box(5, 6, 6))
    assert interface(intersecting, target("retention", travel_mm=3))[0] is False


def test_slide_bounds_respect_an_actual_gap():
    env = scene(Box(4, 2, 2), Box(30, 6, 6) - Box(32, 2.4, 2.4))
    req = target("slide", travel_mm=5, axis="x", max_gap_mm=0.25, min_gap_mm=0.15)
    assert interface(env, req)[0]
    assert interface(env, req.model_copy(update={"max_gap_mm": 0.18}))[0] is False


@pytest.mark.parametrize("offset,width,expected", [
    (0, 2.4, True), (0.1, 2.4, False), (0, 2.8, False), (0, 2.1, False),
])
def test_equal_nearest_gaps_do_not_prove_side_restraint(offset, width, expected):
    # All guides have 0.05 mm vertical clearance. Test the two side walls separately.
    env = scene(Pos(0, offset, 0) * Box(4, 2, 2), Box(30, 6, 6) - Box(32, width, 2.1))
    req = target("slide", travel_mm=5, axis="x", side_axis="y",
                 min_side_play_mm=0.15, max_side_play_mm=0.25, max_gap_mm=0.06)
    ok, note, data = interface(env, req)
    assert data["smallest_gap_mm"] == pytest.approx(0.05)
    assert ok is expected, note
    if ok:
        assert len(data["side_tests"]) == 6


def test_a_guide_can_lose_one_wall_at_the_end_of_its_stroke():
    channel = Box(30, 6, 6) - Box(32, 2.4, 2.4) - Pos(10, 2, 0) * Box(12, 3, 4)
    env = scene(Box(1, 2, 2), channel)
    req = target("slide", travel_mm=6, axis="x", side_axis="y", max_side_play_mm=0.25)
    ok, note, data = interface(env, req)
    assert ok is False and "+y" in note
    assert data["side_tests"][-1]["station_mm"] == 6


def test_local_seat_is_checked_in_the_correct_location():
    env = scene(Pos(0, 0, 2.25) * Box(6, 6, 2), Box(20, 20, 2))
    req = target("seat", gap_mm=0.25, seat_at=[0, 0, 1])
    met, _, data = interface(env, req)
    assert met and data["actual_gap_mm"] == pytest.approx(0.25)
    assert interface(env, req.model_copy(update={"seat_at": (8.0, 0.0, 1.0)}))[0] is False


@pytest.mark.parametrize("kind,options", [
    ("slide", {"travel_mm": 2, "side_axis": "z", "max_side_play_mm": 1}),
    ("slide", {"travel_mm": 2, "side_axis": "y"}),
    ("drive", {"max_play_deg": 5, "side_axis": "x", "max_side_play_mm": 1}),
    ("drive", {}), ("drive", {"max_play_deg": True}), ("free_rotation", {"travel_mm": 5}),
    ("slide", {"travel_mm": 0}), ("retention", {"travel_mm": 1, "max_gap_mm": 1}),
    ("seat", {"gap_mm": 0}), ("slide", {"travel_mm": 1, "min_gap_mm": 2, "max_gap_mm": 1}),
])
def test_incoherent_measurements_are_rejected(kind, options):
    with pytest.raises(ValidationError):
        target(kind, **options)



@pytest.mark.parametrize("sign", [-1, 1])
def test_swept_stroke_finds_a_thin_stop_between_scheduled_positions(sign):
    env = scene(Box(0.05, 2, 2), Pos(sign * 0.5, 0, 0) * Box(0.04, 5, 5))
    for behavior, expected in (("slide", False), ("retention", True)):
        req = target(behavior, axis="x", travel_mm=sign * 16)
        ok, note, data = interface(env, req)
        assert ok is expected, note
        assert data["samples"] == 18 and data["sweep"] == "blocked"
        assert data["first_obstruction"] == pytest.approx(sign * 0.5)
        assert data["overlap_mm3"] == pytest.approx(0.16)


def test_minimum_gap_over_the_whole_stroke_includes_off_grid_stations():
    env = scene(Box(0.1, 1, 1), Pos(0.5, 1.04, 0) * Box(0.1, 1, 1))
    req = target("slide", axis="x", travel_mm=16, min_gap_mm=0.15)
    ok, note, data = interface(env, req)
    assert ok is False and data["sweep"] == "clear", note
    assert data["smallest_gap_mm"] > 0.4  # at the scheduled samples
    assert data["swept_min_gap_mm"] == pytest.approx(0.04)


@pytest.mark.parametrize("sign", [-1, 1])
def test_a_tube_swept_around_a_post_is_not_a_block_of_stock(sign):
    env = scene(Cylinder(3, 5) - Cylinder(2, 7), Cylinder(1.9, 20))
    req = target("slide", travel_mm=sign * 6, min_gap_mm=0.08)
    ok, note, data = interface(env, req)
    assert ok is True and data["sweep"] == "clear" and not data["sampled_only"], note
    assert data["sweep_method"] == "verified_prism"
    assert data["swept_min_gap_mm"] == pytest.approx(0.1)
    assert interface(env, target("retention", travel_mm=sign * 6))[0] is False


def test_a_swept_bounding_box_intersection_is_not_a_rigid_stop():
    pocket = Box(8, 6, 5) - Pos(0, 0, 2.5) * Box(6, 4, 5)
    env = scene(pocket, Pos(0, 0, 1) * Box(1, 1, 1))
    for behavior in ("retention", "slide"):
        ok, _, data = interface(env, target(behavior, axis="x", travel_mm=0.5))
        assert ok is None and data["sweep"] == "unresolved"
        assert data["sweep_method"] == "bounding_box" and "first_obstruction" not in data


def test_sweep_fault_is_unverified_for_motion_and_retention(monkeypatch):
    from hotend_engine.checks import linear_stroke

    def broken(*args):
        raise RuntimeError("kernel unavailable")

    monkeypatch.setattr(linear_stroke, "_prism", broken)
    env = scene(Box(1, 1, 1), Pos(10, 0, 0) * Box(1, 1, 1))
    for behavior in ("slide", "retention"):
        ok, _, data = interface(env, target(behavior, travel_mm=0.5))
        assert ok is None and data["sweep"] == "unresolved"


@pytest.mark.parametrize("behavior", ["drive", "free_rotation"])
def test_initial_engagement_is_measured_on_the_actual_span(behavior):
    pin, host = clearance()
    options = {}
    if behavior == "drive":
        pin = pin - Pos(9, 0, 0) * Box(12, 24, 26)
        bore = Cylinder(4.1, 12) - Pos(9.1, 0, 0) * Box(12, 24, 26)
        host = Cylinder(10, 8) - bore
        options["max_play_deg"] = 5
    req = target(behavior, min_engagement_mm=6, **options)
    for z, expected, length in ((0, True, 8), (9, False, 3)):
        ok, note, data = interface(scene(Pos(0, 0, z) * pin, host), req)
        assert ok is expected, note
        assert data["engagement_mm"] == pytest.approx(length)


def test_a_cross_hole_cannot_certify_an_uninterrupted_journal():
    pin, host = clearance()
    wall = host - Rot(Y=90) * Cylinder(1, 24)
    ok, _, data = interface(scene(pin, wall), target("free_rotation", min_engagement_mm=7))
    assert ok is None and "engagement_mm" not in data


def test_legacy_interface_digest_survives_an_absent_engagement_limit():
    from hotend_engine.checks.contract import target_sha256

    old = FunctionalInterface.model_validate({
        "kind": "interface", "id": "motion", "between": ["runner", "track"],
        "behavior": "slide", "axis": "x", "travel_mm": 50, "provenance": "guessed",
    })
    assert "min_engagement_mm" not in old.model_dump_json()
    assert target_sha256(old) == "ddaed85de55180537de5537ec22fba3c9354e80df60c262214f289501c1f16ef"
    assert target_sha256(target("free_rotation", min_engagement_mm=4)) != target_sha256(
        target("free_rotation", min_engagement_mm=6))
    with pytest.raises(ValidationError):
        target("slide", travel_mm=4, min_engagement_mm=1)


@pytest.mark.parametrize("names", [["inferred"], [f"req{i}" for i in range(6)]])
def test_inferred_replay_yields_to_explicit_ids_and_capacity(names):
    env = scene(*clearance(), intent="drive")
    env.contract = parse_contract({
        "name": "other roles", "parts": ["moving", "fixed"],
        "requirements": [{"kind": "interface", "id": name, "provenance": "guessed",
                          "between": ["moving", "fixed"], "behavior": "slide", "travel_mm": 1}
                         for name in names],
    })
    row, = screen_intent(env)
    assert row.data["met"] is False and row.data["actionable"]
    assert "replay" not in row.data


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize("behavior", ["drive", "free_rotation"])
def test_a_shifted_round_pin_cannot_be_verified_by_orbiting_an_unrelated_axis(reverse, behavior):
    pose = Pos(6, -7, 1) * Rot(Y=90)
    pin, bore = clearance()
    parts = pose * Pos(0.05, 0, 0) * pin, pose * bore
    options = {"max_play_deg": 10} if behavior == "drive" else {}
    req = target(behavior, axis="x", origin=[45, -7, -1], **options)
    env = scene(*(parts[::-1] if reverse else parts), intent=behavior, req=req)
    result, = contract(env)
    data = result.data
    assert result.status == "skipped" and data["met"] is None and data["not_checkable"]
    assert "1.95 mm" in result.message and "2 mm" in result.message
    conflict = data["axis_conflict"]
    assert conflict["pin"] == ("fixed" if reverse else "moving")
    assert conflict["pin_center"] == pytest.approx([6, -7, 0.95])
    assert conflict["bore_center"] == pytest.approx([6, -7, 1])
    assert conflict["pin_offset_mm"] == pytest.approx(1.95)
    assert conflict["bore_offset_mm"] == pytest.approx(2)
    assert conflict["angle_deg"] == pytest.approx(0)
    assert "engagement" not in data and "journal" not in data
    # A displaced pair also cannot supply the automatic rotation axis.
    row, = screen_intent(env)
    assert row.data["met"] is None and not row.data["actionable"]


@pytest.mark.parametrize("pivot", [0, 0.05])
def test_eccentric_pin_can_turn_around_either_actual_axis(pivot):
    pin, bore = clearance()
    env = scene(Pos(0.05, 0, 0) * pin, bore)
    req = target("free_rotation", origin=[pivot, 0, 42])
    met, _, data = interface(env, req)
    assert met and data["samples"] == 17
    assert "axis_conflict" not in data and "journal" not in data


def test_an_oblique_journal_cannot_be_tipped_to_claim_a_drive():
    pose = Pos(-4, 12, 8) * Rot(Y=30)
    env = scene(*(pose * shape for shape in clearance()))
    req = target("drive", origin=[-4, 12, 8], max_play_deg=10)
    met, _, data = interface(env, req)
    assert met is None and data["axis_conflict"]["angle_deg"] == pytest.approx(30)
    assert data["axis_conflict"]["pin_offset_mm"] == pytest.approx(0)


@pytest.mark.parametrize("behavior", ["drive", "free_rotation"])
def test_explicit_rotating_socket_names_the_bar_and_suppresses_a_duplicate(behavior):
    shaft = Pos(0, 0, 5) * Box(5, 5, 12)
    housing = Box(16, 16, 10) - Pos(0, 0, 4) * Box(5.3, 5.3, 12)
    req = target(behavior, **({"max_play_deg": 5} if behavior == "drive" else {}))
    env = scene(housing, shaft, intent=behavior, req=req)
    assert not screen_intent(env)
    met, _, data = interface(env, req)
    assert met is (behavior == "drive")
    # Engagement runs from the end of the shaft at -1 to the mouth at +5.
    assert data["rotation_axis"] == {"center": (0, 0, 2), "axis": "z",
                                     "pin": "fixed", "socket": "moving"}
    assert interface(env, req.model_copy(update={"min_engagement_mm": 2}))[0] is None
