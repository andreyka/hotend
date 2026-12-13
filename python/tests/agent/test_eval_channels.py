"""The floor, dividers and end stops serve different functions on a cell tray."""

from __future__ import annotations

import pytest
from build123d import Box, Pos, Rot, export_step

from hotend_agent.eval_geometry import measure


@pytest.mark.parametrize("turn", [0, 90])
@pytest.mark.parametrize(("height", "break_rail", "passes"), [
    (7, False, True), (6.6, False, False), (8, True, False),
])
def test_rails_allow_low_end_stops_but_must_retain_the_cells(tmp_path, turn, height, break_rail, passes):
    tray = Pos(0, 0, 2) * Box(70, 55, 4)
    for i in range(4):
        tray -= Pos((i - 1.5) * 17, 0, 4) * Box(15, 51, 4)
    for i in range(5):
        tray += Pos((i - 2) * 17, 0, 2 + height / 2) * Box(2, 55, height)
    if break_rail:
        tray -= Pos(0, 0, 6.1) * Box(3, 11, 0.4)
    export_step(Pos(17, -23, 8) * Rot(0, 0, turn) * tray, tmp_path / "tray.step")
    evidence = measure(tmp_path / "tray.step", "battery_tray")
    assert "probe failed" not in evidence["why"], evidence
    assert evidence["passed"] is passes, evidence
