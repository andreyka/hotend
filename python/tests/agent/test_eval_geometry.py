"""Independent STEP controls. Near misses keep most of the requested geometry intact."""

from __future__ import annotations

from pathlib import Path
from typing import Any

import pytest
from build123d import (
    Box,
    Compound,
    Cylinder,
    Pos,
    RegularPolygon,
    Rot,
    export_step,
    extrude,
)

from hotend_agent import eval_geometry, evals


def _cup(sides: int):
    outside = extrude(RegularPolygon(radius=60, side_count=sides), amount=95)
    inside = extrude(RegularPolygon(radius=57, side_count=sides), amount=95)
    return outside - Pos(0, 0, 2) * inside


def _tray(count: int, width: float, length: float, height: float):
    pitch = width + 2
    body = Box(pitch * count + 2, length + 4, height)
    for index in range(count):
        body -= Pos((index - (count - 1) / 2) * pitch, 0, 2) * Box(width, length, height)
    return body


def _assembly(probe: str, good: bool):
    if probe == "steamer_basket":
        base = Cylinder(36, 54) - Pos(0, 0, 2) * Cylinder(33, 54)
        lid = Cylinder(36, 2) if good else Box(72, 72, 2)
        return Compound(children=[base, Pos(0, 0, 28.1) * lid])
    length = 190 if probe == "snap_box" else 110
    base = Box(length, 78, 40) - Pos(0, 0, 2) * Box(length - 4, 74, 40)
    lid = Pos(0, 0, 21.1) * Box(length, 78, 2)
    if probe == "hooked_box":
        x = 48 if good else 0
        base += Pos(x, 31, 0) * Cylinder(4, 40)
        base -= Pos(x, 31, 2) * Cylinder(1.3, 40)
        lid -= Pos(x, 31, 21) * Cylinder(1.7, 4)
    elif probe == "board_enclosure":
        # Correct dimensions on the wrong wall must not satisfy the USB brief.
        if good:
            base -= Pos(length / 2, 0, 2) * Box(8, 12, 7)
        else:
            base -= Pos(0, 39, 2) * Box(12, 8, 7)
    else:
        base -= Pos(length / 2, 0, 2) * Box(8, 10 if good else 8, 12)
    return Compound(children=[base, lid])


def _control(probe: str, good: bool) -> Any:
    if probe == "coaster":
        return Cylinder(48, 5) - Pos(0, 0, 2) * Cylinder(42 if good else 40, 5)
    if probe == "pen_cup":
        return _cup(6 if good else 8)
    if probe == "drawer_tray":
        return _tray(3 if good else 2, 77, 100, 30)
    if probe == "battery_tray":
        return _tray(4 if good else 3, 15, 51, 11)
    if probe == "phone_case":
        body = Box(136, 86, 12) - Pos(0, 0, 2) * Box(132, 82, 12)
        return body - Pos(52 if good else 0, 0, -5) * Box(26, 81, 4)
    return _assembly(probe, good)


def _observed_cards(brief: evals.Brief) -> list[dict[str, Any]]:
    return [{"id": "fit_pairs", "status": "pass",
             "data": {"kind": "pair", "card": card, "instance": f"{card}_{i}",
                      "fit_class": "thread_free" if card != "peg_hole" else "sliding",
                      "nominal": 3.0}}
            for card, count in brief.expect.instances for i in range(count)]


@pytest.mark.parametrize("brief", [b for b in evals.BRIEFS if b.expect.probe], ids=lambda b: b.id)
def test_step_probe_distinguishes_near_miss(brief: evals.Brief, tmp_path: Path) -> None:
    path = tmp_path / "model.step"
    for good in (True, False):
        model = _control(brief.id, good)
        export_step(model, str(path))
        result = eval_geometry.measure(path, brief.id)
        assert "probe failed" not in result["why"], result
        assert result["passed"] is good, result
        shot = evals.Snapshot(geometry=result, checks=_observed_cards(brief))
        assert evals.task_shape(brief.expect, shot).passed is good
        if good:
            moved = Pos(80, -55, 22) * Rot(0, 0, 90) * model
            export_step(moved, str(path))
            rotated = eval_geometry.measure(path, brief.id)
            assert rotated["passed"], rotated
        if good and brief.expect.instances:
            # Repeated measurements from one instance cannot stand in for another.
            shot.checks[0]["data"]["nominal"] = 4
            assert evals.task_shape(brief.expect, shot).passed is False
            shot.checks = _observed_cards(brief)
            shot.checks.pop()
            if shot.checks:
                shot.checks.append(shot.checks[-1])
            assert evals.task_shape(brief.expect, shot).passed is False


def test_geometry_evidence_is_required_and_bound_to_the_brief(tmp_path: Path) -> None:
    assert all(b.expect.has_task() for b in evals.BRIEFS)
    brief = next(b for b in evals.BRIEFS if b.id == "coaster")
    missing = eval_geometry.measure(tmp_path / "missing.step", brief.id)
    assert missing["passed"] is False
    shot = evals.Snapshot(geometry={"probe": "pen_cup", "passed": True})
    assert evals.task_shape(brief.expect, shot).passed is False


def test_review_effect_uses_the_recorded_versions(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    hotend = evals.Hotend(tmp_path / "hotend", tmp_path)
    monkeypatch.setattr(hotend, "json", lambda *args: {
        "project": {"id": "p"}, "versions": [{"number": 1}, {"number": 2}]})
    for version, sides in [(1, 8), (2, 6)]:
        folder = tmp_path / "projects" / "p" / "versions" / str(version)
        folder.mkdir(parents=True)
        (folder / "result.json").write_text("{}")
        export_step(_cup(sides), folder / "model.step")
    stats = {"from": 1, "to": 2}
    run = evals.RunLog("a cup", 0, False, 1, 1, 100, 5, "done", review=stats)
    hotend.compare_review_shapes("p", evals.Expect(parts=(1, 1), probe="pen_cup"), [run])
    assert stats["draft_task_shape"] is False and stats["retained_task_shape"] is True
    stats["from"] = 3
    hotend.compare_review_shapes("p", evals.Expect(parts=(1, 1), probe="pen_cup"), [run])
    assert stats["draft_task_shape"] is None


@pytest.mark.parametrize("probe", ["coaster", "pen_cup", "steamer_basket", "drawer_tray", "battery_tray"])
def test_a_wide_shallow_mouth_cannot_hide_a_false_floor(probe: str, tmp_path: Path) -> None:
    path = tmp_path / "model.step"
    if probe == "coaster":
        shape = Cylinder(48, 5) - Pos(0, 0, 4.25) * Cylinder(42, 5)
    elif probe == "pen_cup":
        shape = _cup(6) + Pos(0, 0, -43) * Box(75, 75, 9)
    elif probe == "steamer_basket":
        basket = Cylinder(36, 54) - Pos(0, 0, 8) * Cylinder(33, 54)
        shape = Compound(children=[basket, Pos(0, 0, 28.1) * Cylinder(36, 2)])
    elif probe == "drawer_tray":
        shape = _tray(3, 77, 100, 21)
    else:
        shape = _tray(4, 15, 51, 8)
    export_step(shape, path)
    result = eval_geometry.measure(path, probe)
    assert "probe failed" not in result["why"], result
    assert not result["passed"], result


@pytest.mark.parametrize(("offset", "width", "depth", "obstacle", "passes"), [
    (52.5, 80.4, 4.2, False, True),
    (-52.5, 80.4, 4.2, False, True),
    (50, 80.4, 4.2, False, False),
    (0, 80.4, 4.2, False, False),
    (52.5, 79.5, 4.2, False, False),
    (52.5, 80.4, 3.5, False, False),
    (52.5, 80.4, 4.2, True, False),
])
def test_real_seat_and_camera_prism(offset, width, depth, obstacle, passes, tmp_path: Path) -> None:
    # Asymmetric walls and a 5.37 mm floor, absent from the old fixed sample list.
    floor = -8 + 5.37
    case = Box(140, 87, 16) - Pos(2, 1, floor + 8) * Box(131, 81, 16)
    case -= Pos(2 + offset, 1, floor - depth + 3) * Box(25.2, width, 6)
    if obstacle:
        # A bump well above the seating plane still collides with the phone.
        case += Pos(2, -39, floor + 5) * Box(5, 4, 1)
    path = tmp_path / "model.step"
    export_step(Pos(10, -20, -5) * Rot(0, 0, 90) * case, path)
    result = eval_geometry.measure(path, "phone_case")
    assert "probe failed" not in result["why"], result
    assert result["passed"] is passes, result


def test_blind_countersink_cannot_mount_a_hook(tmp_path: Path) -> None:
    from build123d import BuildPart, CounterSinkHole, Locations

    from hotend_agent import eval_shapes

    with BuildPart() as plate:
        Box(60, 20, 10)
        with Locations((-20, 0, 5), (20, 0, 5)):
            CounterSinkHole(radius=2.25, counter_sink_radius=4.5, counter_sink_angle=90, depth=8)
    path = tmp_path / "blind.step"
    export_step(plate.part, path)
    assert not eval_shapes.holes_in(path)


@pytest.mark.parametrize("probe", ["board_enclosure", "snap_box"])
@pytest.mark.parametrize(("overlap", "passes"), [(2, True), (7, False)])
@pytest.mark.parametrize("angle", [0, 90])
def test_passage_must_remain_clear_with_lid_fitted(
    tmp_path: Path, probe: str, overlap: float, passes: bool, angle: int,
) -> None:
    length = 110 if probe == "board_enclosure" else 190
    base = Box(length, 78, 40) - Pos(0, 0, 2) * Box(length - 4, 74, 40)
    # A 16 x 13 mm top notch. The lid tongue can fit in the notch while still
    # reducing its usable height below either requested clearance.
    base -= Pos(length / 2, 0, 14) * Box(8, 16, 14)
    lid = Pos(0, 0, 21.1) * Box(length, 78, 2)
    lid += Pos(length / 2 - 1, 0, 20.5 - overlap / 2) * Box(1.8, 15, overlap + 1)
    assembly = Pos(67, -23, 11) * Rot(0, 0, angle) * Compound(children=[base, lid])
    path = tmp_path / "passage.step"
    export_step(assembly, path)
    result = eval_geometry.measure(path, probe)
    assert "probe failed" not in result["why"], result
    assert result["passed"] is passes, result


@pytest.mark.parametrize(("radius", "passes"), [(0, False), (0.5, False), (1.3, True)])
def test_corner_bore_must_be_accessible_from_lid(tmp_path: Path, radius: float, passes: bool) -> None:
    base = Box(110, 78, 40) - Pos(0, 0, 2) * Box(106, 74, 40)
    base += Pos(48, 31, 0) * Cylinder(4, 40)
    # Same round bore at mid-height. A cap or pinhole still blocks the pilot.
    base -= Pos(48, 31, 0) * Cylinder(1.3, 6)
    if radius:
        base -= Pos(48, 31, 11) * Cylinder(radius, 21)
    lid = Pos(0, 0, 21.1) * Box(110, 78, 2)
    lid -= Pos(48, 31, 21) * Cylinder(1.7, 4)
    path = tmp_path / "corner.step"
    export_step(Compound(children=[base, lid]), path)
    result = eval_geometry.measure(path, "hooked_box")
    assert "probe failed" not in result["why"], result
    assert result["passed"] is passes, result


@pytest.mark.parametrize("round_rim", [True, False])
@pytest.mark.parametrize(("height", "passes"), [(0.4, False), (1.5, True)])
def test_a_slot_inside_the_required_rim_depth_breaks_containment(
    tmp_path: Path, round_rim: bool, height: float, passes: bool,
) -> None:
    if round_rim:
        body = Cylinder(48, 5) - Pos(0, 0, 2) * Cylinder(42, 5)
    else:
        body = Box(92, 92, 5) - Pos(0, 0, 2) * Box(86, 86, 5)
    # Both slots leave a closed contour at 0.9 mm. Only the higher slot
    # preserves a full millimetre of surrounding rim.
    body -= Pos(44, 0, -0.5 + height) * Box(16, 25, 0.3)
    path = tmp_path / "rim.step"
    export_step(Pos(-10, 24, 4) * body, path)
    result = eval_geometry.measure(path, "coaster")
    assert "probe failed" not in result["why"], result
    assert result["passed"] is passes, result
