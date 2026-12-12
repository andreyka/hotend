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
