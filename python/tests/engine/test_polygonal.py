"""Independent solids for keyed shaft discovery and directional angular play."""

import json
import math

import pytest
from build123d import (
    Axis,
    Box,
    Cylinder,
    Pos,
    RegularPolygon,
    Rot,
    export_step,
    extrude,
    import_step,
)

from hotend_engine.checks import CheckEnv
from hotend_engine.checks.functional import interface, screen_intent
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import FunctionalInterface


def _bar(radius, n=6, length=16):
    return Pos(0, 0, -length / 2) * extrude(RegularPolygon(radius, n), amount=length)


def _pair(shaft, housing, *, intent=None):
    parts = [NamedPart("one", shaft, "#aaaaaa"), NamedPart("two", housing, "#bbbbbb")]
    return CheckEnv(parts, BuildContext(None, None, None), CheckOptions(interface_intent=intent))


def _check(env, behavior="drive", **options):
    if behavior == "drive":
        options.setdefault("max_play_deg", 6)
    req = FunctionalInterface.model_validate(dict(
        id="key", kind="interface", behavior=behavior, provenance="measured",
        between=["one", "two"], **options))
    return interface(env, req)


@pytest.mark.parametrize("axis,pose", [("x", Rot(Y=90)), ("y", Rot(X=-90)), ("z", Rot())])
@pytest.mark.parametrize("reverse", [True, False])
def test_unequal_play_on_each_side_matches_contacts_on_reimported_bodies(tmp_path, axis, pose, reverse):
    mount = Pos(22, -10, 11) * pose * Rot(Z=13)
    shaft = mount * Rot(Z=1) * _bar(5)
    wheel = mount * (Cylinder(12, 8) - _bar(5.2))
    assert export_step(wheel, tmp_path / "wheel.step")
    wheel = import_step(tmp_path / "wheel.step")
    a, b = (wheel, shaft) if reverse else (shaft, wheel)
    env = _pair(a, b)
    ok, reason, data = _check(env, axis=axis)
    assert ok is True, reason
    direction = data["rotation_axis"]
    assert direction["center"] == pytest.approx([22, -10, 11])
    assert direction["pin"] == ("two" if reverse else "one")
    assert data["profile_mm"]["engagement"] == pytest.approx([8, 8])
    report = data["drive_profile"]
    assert report["sides"] == 6 and report["witness_overlap_mm3"] > 0.001
    pos, neg = report["play_positive_deg"], report["play_negative_deg"]
    assert pos - neg == pytest.approx(2 if reverse else -2)
    # Independently straddle each reported boundary with the original solids.
    pivot = Axis((22, -10, 11), tuple(int(axis == c) for c in "xyz"))
    for sign, play in [(1, pos), (-1, neg)]:
        assert a.rotate(pivot, sign * (play - 0.1)).distance_to(b) > 0
        assert (a.rotate(pivot, sign * (play + 0.1)) & b).volume > 0
    assert _check(env, axis=axis, max_play_deg=5)[0] is False
    assert _check(env, axis=axis, profile_limits={"side_gap": [0, 1]})[0] is None
    assert _check(env, axis=axis, min_engagement_mm=2)[0] is None


def test_a_stop_between_every_sample_is_verified_from_the_flats():
    shaft = Rot(Z=11.25) * _bar(5, n=8)
    hub = Box(15, 15, 10) - _bar(4.95 / math.cos(math.pi / 8), n=8)
    for i in range(16):
        assert (Rot(Z=i * 22.5) * shaft).distance_to(hub) > 0
    ok, _, data = _check(_pair(shaft, hub), "free_rotation")
    assert ok is False and 0 < data["first_contact_deg"] < 11.25
    assert data["drive_profile"]["witness_overlap_mm3"] > 0.001


@pytest.mark.parametrize("size,met,actionable", [(5.2, True, False), (5.5, False, False),
                                                (6, False, True)])
def test_inferred_hex_key_keeps_estimated_play_advisory(size, met, actionable):
    env = _pair(_bar(5), Cylinder(12, 8) - _bar(size), intent="drive")
    row, = screen_intent(env)
    assert row.status == "warn" and row.data["scope"] == "inferred"
    assert row.data["met"] is met and row.data["actionable"] is actionable
    assert row.data["measurement"]["profile_type"] == "polygonal"
    replay = json.loads(row.data["replay"]["interface_target"])
    assert replay["provenance"] == "guessed" and replay["max_play_deg"] == 10


def test_open_clearance_and_profile_limits_remain_distinct():
    env = _pair(_bar(5), Box(18, 18, 8) - _bar(6))
    limits = {"side_gap": [0.86, 0.87], "engagement": [8, 8]}
    ok, reason, data = _check(env, "free_rotation", min_gap_mm=0.19,
                              max_gap_mm=0.87, profile_limits=limits)
    assert ok is True, reason
    assert data["corner_clearance_mm"] == pytest.approx(3 * math.sqrt(3) - 5)
    assert _check(env, "free_rotation", min_gap_mm=0.2)[0] is False
    assert _check(env, "free_rotation", max_gap_mm=0.85)[0] is False
    assert _check(env, "free_rotation", profile_limits={"radial_gap": [0, 1]})[0] is None


def test_compromised_or_ambiguous_stock_cannot_supply_a_drive():
    pin = _bar(5)
    hub = Cylinder(12, 8) - _bar(5.2)
    for a, b in [(Pos(0.04, 0, 0) * pin, hub), (Pos(0, 0, 15) * pin, hub),
                 (pin - Cylinder(0.3, 30), hub), (pin, hub - Pos(9, 0, 0) * Box(1, 1, 1)),
                 (pin, hub - Rot(Y=90) * Cylinder(0.3, 30)),
                 (pin, Cylinder(12, 8) - _bar(5 / math.cos(math.pi / 6))),
                 (pin, Cylinder(12, 8) - _bar(5.2, n=8))]:
        env = _pair(a, b, intent="drive")
        assert _check(env)[0] is None
        row, = screen_intent(env)
        assert row.data["met"] is None and not row.data["actionable"]
    assert _check(_pair(pin, hub), axis="x", origin=[0, 0, 0])[0] is None
    assert _check(_pair(pin, hub), origin=[0.1, 0, 0])[0] is None
    assert _check(_pair(_bar(5.3), hub))[0] is False
