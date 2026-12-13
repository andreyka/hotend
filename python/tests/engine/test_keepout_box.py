"""Tests for explicit 3D keep-outs at maker-supplied coordinates."""

from __future__ import annotations

import pytest
from build123d import Box, Pos, RectangleRounded, extrude
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv
from hotend_engine.checks.contract import contract
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_contract


def spec(center=(0, 0, 0), size=(4, 15, 3), **extra):
    return {"protocol": 0, "name": "housing", "parts": ["shell"], "requirements": [
        {"id": "port_path", "kind": "keepout_box", "part": "shell", "size": list(size),
         "center": list(center), "provenance": "measured", **extra}]}


def check(body, **kwargs):
    env = CheckEnv([NamedPart("shell", body, "#ff6000")], BuildContext(None, None, None),
                   CheckOptions(contract=True, only=("contract",)), None, None,
                   contract=parse_contract(spec(**kwargs)), param_specs={})
    row, = contract(env)
    return row


@pytest.mark.parametrize("x", [-5, 0, 3.75])
def test_shifting_port_must_follow_gauge_without_changing_outer_size(x):
    wall = Box(26, 4, 12)
    housing = wall - Pos(x, 0, 0) * Box(4, 10, 3)
    result = check(housing, center=(x, 0, 0))
    assert result.status == "pass" and result.data["intrusion_mm3"] == 0
    bad = check(housing, center=(x + .12, 0, 0))
    assert bad.status == "fail" and bad.data["met"] is False
    assert 1 < bad.data["intrusion_mm3"] < 2
    assert bad.data["target_sha256"] != result.data["target_sha256"]
    assert "blocks" in bad.message and "obstruction_bounds" in bad.data


def test_thin_bridge_between_the_two_ends_blocks_the_entire_path():
    housing = Box(18, 5, 8) - Box(5, 11, 4)
    housing += Pos(0, .57, 0) * Box(6, .03, 1)
    assert check(housing).status == "fail"


def test_back_wall_camera_offset_and_radius_are_independent_constraints():
    # The rear opening follows a rounded envelope. A flush square camera
    # overlaps the top corners, even when both configured sizes are right.
    shell = Pos(0, 0, .6) * Box(84, 134, 1.2)
    aperture = Pos(0, 0, -1) * extrude(RectangleRounded(80.6, 130.6, 5), amount=4)
    camera = Pos(0, 49, .6) * Box(90, 34, 5)
    shell = shell - (aperture & camera)
    for offset, expected in [(0, "fail"), (6, "pass"), (25, "fail")]:
        center = (0, 65 - offset - 12.5, -.8)
        assert check(shell, center=center, size=(80, 25, 4)).status == expected


def test_vacuous_positions_and_uncertain_inputs_never_prove_fit():
    housing = Box(20, 5, 12) - Box(6, 8, 4)
    assert check(housing, center=(0, 100, 0)).status == "fail"
    assert check(housing, size=(.005, 4, 1)).status == "skipped"
    assert check(housing, provenance="guessed").status == "warn"
    for bad in [spec(center=(0, 1)), spec(size=(0, 1, 1)), spec(center=(0, float("nan"), 1)),
                spec(size=(4, 1, float("inf"))), spec(extra=3)]:
        with pytest.raises((ValidationError, ValueError)):
            parse_contract(bad)


def test_occt_failure_cannot_clear_a_part(monkeypatch):
    def fail(*args, **kwargs):
        raise RuntimeError("simulated boolean failure")

    from importlib import import_module

    monkeypatch.setattr(import_module("hotend_engine.checks.contract"), "_pocket_solids", fail)
    result = check(Box(20, 5, 12))
    assert result.data["met"] is None and result.status != "pass"
