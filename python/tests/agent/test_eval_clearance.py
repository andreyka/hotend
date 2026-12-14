"""Clearance, access and retention are separate geometric questions."""

from __future__ import annotations

import pytest
from build123d import Box, Pos, RectangleRounded, Rot, export_step, extrude

from hotend_agent.eval_geometry import measure


def _check(tmp_path, shape, name, passes, angle=0):
    path = tmp_path / "part.step"
    export_step(Pos(-51, 22, 13.7) * Rot(0, 0, angle) * shape, path)
    evidence = measure(path, name)
    assert "probe failed" not in evidence["why"], evidence
    assert evidence["passed"] is passes, evidence
    return evidence["why"]


def _tray():
    # One note well and two narrower ones. Floor at zero, rim 24 mm high.
    tray = Pos(0, 0, 11) * Box(182, 84, 26)
    for x, width in [(-50, 78), (15, 48), (65, 48)]:
        tray -= Pos(x, 0, 13) * Box(width, 80, 26)
    return tray


@pytest.mark.parametrize(("sill", "width", "passes"), [
    (9, 26, True), (16, 24, True), (2, 26, False), (9, 78, False),
])
@pytest.mark.parametrize("turn", [0, 90])
def test_outer_access_requires_a_retaining_wall(tmp_path, sill, width, passes, turn):
    tray = _tray() - Pos(-50, -41, sill + 12) * Box(width, 4, 24)
    _check(tmp_path, tray, "drawer_tray", passes, turn)


@pytest.mark.parametrize("defect", ["low_divider", "wall_slot", "false_floor", "no_floor",
                                    "hood", "small_stop", "low_outer_slot"])
def test_tray_rejects_fake_or_obstructed_wells(tmp_path, defect):
    tray = _tray()
    if defect == "low_divider":
        # A shortfall of just 0.05 mm defeats full-depth separation.
        tray -= Pos(40, 0, 22.95) * Box(4, 80, 6)
    elif defect == "wall_slot":
        # Superficially three wells at both the top and the base.
        tray -= Pos(40, 0, 12) * Box(4, 8, 0.4)
    elif defect == "false_floor":
        tray += Pos(65, 0, 3) * Box(48, 80, 6)
    elif defect == "no_floor":
        tray -= Pos(65, 0, -1) * Box(48, 80, 4)
    elif defect == "hood":
        tray += Pos(-50, 0, 23) * Box(8, 84, 2)
    elif defect == "small_stop":
        # Lower than the mesh slicing tolerance, but blocks the exact seat.
        tray += Pos(-50, 0, 0.01) * Box(1, 1, 0.02)
    else:
        tray -= Pos(-50, -41, 2) * Box(16, 4, 0.5)
    _check(tmp_path, tray, "drawer_tray", False)


def _case(shift=0, corner=0.66):
    # Gap on all sides 0.66 mm, with a square-ended bar at the positive Y end.
    case = Pos(0, 0, 5) * Box(86, 136, 14)
    case -= extrude(RectangleRounded(81.32, 131.32, corner), amount=14)
    case -= Pos(0, 52.5 + shift, -5) * extrude(RectangleRounded(81.32, 26.32, 0.66), amount=6)
    return case


@pytest.mark.parametrize("sign", [-1, 1])
@pytest.mark.parametrize(("intrusion", "passes"), [(-0.01, True), (0.002, True),
                                                   (0.006, False), (0.02, False)])
def test_camera_stays_fixed_to_the_seated_phone(tmp_path, sign, intrusion, passes):
    case = _case(sign * (0.66 + intrusion))
    why = _check(tmp_path, case, "phone_case", passes, 90)
    if not passes:
        assert "camera blocked" in why


@pytest.mark.parametrize(("corner", "passes"), [(2.1, True), (2.26, True), (2.3, False), (2.5, False)])
def test_rounding_must_preserve_the_square_body(tmp_path, corner, passes):
    # A square corner lies inside the arc up to r*(1 - 1/sqrt(2)) <= gap + inset.
    why = _check(tmp_path, _case(corner=corner), "phone_case", passes)
    if not passes:
        assert "phone body blocked" in why


@pytest.mark.parametrize(("bottom", "problem"), [
    (10.2, "rigid vertical insertion blocked"),
    (9.98, "seated phone body blocked"),
])
def test_retaining_lips_in_the_path_or_in_the_body(tmp_path, bottom, problem):
    case = _case() + Pos(41, 0, bottom + 0.5) * Box(3, 54, 1)
    assert problem in _check(tmp_path, case, "phone_case", False)


def test_a_small_bump_cannot_become_a_new_supported_floor(tmp_path):
    case = _case() + Pos(0, 0, 0.01) * Box(2, 2, 0.02)
    why = _check(tmp_path, case, "phone_case", False)
    assert "seated phone body blocked" in why
