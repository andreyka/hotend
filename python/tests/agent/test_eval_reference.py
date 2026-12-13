"""Analytic STEP comparisons in a shared coordinate frame, without a provider."""

from __future__ import annotations

import math
from pathlib import Path

import pytest
from build123d import (
    Box,
    Circle,
    Compound,
    Cylinder,
    Pos,
    Rectangle,
    export_step,
    extrude,
)

from hotend_agent.eval_reference import compare


def _step(folder: Path, name: str, shape) -> Path:
    path = folder / f"{name}.step"
    export_step(shape, path)
    return path


def test_different_constructions_same_offset_part(tmp_path: Path) -> None:
    ref = Pos(12, -7, 3) * Box(40, 24, 8) - Pos(18, -3, 3) * Cylinder(3, 12)
    profile = Rectangle(40, 24) - Pos(6, 4) * Circle(3)
    other = Pos(12, -7, -1) * extrude(profile, amount=8)
    result = compare(_step(tmp_path, "cut", ref), _step(tmp_path, "profile", other))
    assert result["passed"] is True, result
    assert isinstance(result["why"], str) and result["why"]
    assert result["reference_solids"] == result["candidate_solids"] == 1
    assert result["iou"] == pytest.approx(1)
    for key in ("missing_mm3", "extra_mm3", "max_bound_error_mm"):
        assert result[key] == pytest.approx(0, abs=1e-6)


def test_moving_a_hole_preserves_volume_and_bounds_but_not_fit(tmp_path: Path) -> None:
    blank = Box(40, 24, 8)
    ref = _step(tmp_path, "right", blank - Pos(6, 4, 0) * Cylinder(3, 12))
    other = _step(tmp_path, "left", blank - Pos(-5, -3, 0) * Cylinder(3, 12))
    result = compare(ref, other)
    assert result["passed"] is False and result["why"]
    assert result["max_bound_error_mm"] == pytest.approx(0, abs=1e-6)
    # Disjoint through holes. The union fills the entire original blank.
    hole = math.pi * 3**2 * 8
    assert result["missing_mm3"] == pytest.approx(hole)
    assert result["extra_mm3"] == pytest.approx(hole)
    assert result["iou"] == pytest.approx(1 - 2 * hole / (40 * 24 * 8))


def test_size_error_keeps_direction_and_absolute_units(tmp_path: Path) -> None:
    small = _step(tmp_path, "small", Box(10, 6, 4))
    large = _step(tmp_path, "large", Box(11, 6, 4))
    for a, b, missing, extra in [(small, large, 0, 24), (large, small, 24, 0)]:
        result = compare(a, b)
        assert result["passed"] is False
        assert result["max_bound_error_mm"] == pytest.approx(0.5)
        assert result["missing_mm3"] == pytest.approx(missing)
        assert result["extra_mm3"] == pytest.approx(extra)
        assert result["iou"] == pytest.approx(10 / 11)


def test_displacement_and_volume_limits_are_independent(tmp_path: Path) -> None:
    ref = _step(tmp_path, "reference", Box(10, 10, 10))
    shifted = _step(tmp_path, "translated", Pos(0, 0.005, 0) * Box(10, 10, 10))
    # A small shift is within the default bound tolerance but displaces 0.5 mm3 per side.
    result = compare(ref, shifted)
    assert result["passed"] is False
    assert result["max_bound_error_mm"] == pytest.approx(0.005)
    assert result["missing_mm3"] == pytest.approx(0.5)
    assert result["extra_mm3"] == pytest.approx(0.5)
    assert compare(ref, shifted, max_error_mm3=1.1)["passed"] is True
    assert compare(ref, shifted, max_error_mm3=1.1, max_displacement_mm=0.001)["passed"] is False


def test_assembly_order_is_irrelevant_but_solid_count_matters(tmp_path: Path) -> None:
    a = Pos(-8, 0, 1) * Box(4, 4, 2)
    b = Pos(8, 0, 1) * Cylinder(2, 2)
    ref = _step(tmp_path, "assembly", Compound(children=[a, b]))
    other = _step(tmp_path, "reversed", Compound(children=[b, a]))
    result = compare(ref, other)
    assert result["passed"] is True, result
    assert result["reference_solids"] == result["candidate_solids"] == 2
    # An extra solid inside the same bounding box and below the volume allowance.
    stray = Pos(0, 0, 1) * Box(0.1, 0.1, 0.1)
    extra = _step(tmp_path, "extra", Compound(children=[b, stray, a]))
    result = compare(ref, extra)
    assert result["passed"] is False and result["why"]
    assert result["reference_solids"] == 2 and result["candidate_solids"] == 3


def test_shifted_seam_changes_parts_even_when_the_union_is_identical(tmp_path: Path) -> None:
    def split_at(x: float) -> Compound:
        left = Pos(x / 2, 0, 0) * Box(x, 4, 2)
        right = Pos((x + 10) / 2, 0, 0) * Box(10 - x, 4, 2)
        return Compound(children=[left, right])

    ref = _step(tmp_path, "split_5", split_at(5))
    assert compare(ref, _step(tmp_path, "matching", split_at(5)))["passed"] is True
    result = compare(ref, _step(tmp_path, "split_6", split_at(6)))
    assert result["passed"] is False and result["why"]
    assert result["reference_solids"] == result["candidate_solids"] == 2
    assert result["iou"] == pytest.approx(1)
    for key in ("missing_mm3", "extra_mm3", "max_bound_error_mm"):
        assert result[key] == pytest.approx(0, abs=1e-6)


def test_overlapping_assembly_cannot_match_itself(tmp_path: Path) -> None:
    invalid = Compound(children=[Box(4, 4, 4), Pos(3, 0, 0) * Box(4, 4, 4)])
    path = _step(tmp_path, "overlap", invalid)
    result = compare(path, path)
    assert result["passed"] is False and result["why"]


def test_both_step_files_must_be_readable(tmp_path: Path) -> None:
    good = _step(tmp_path, "valid", Box(4, 4, 4))
    bad = tmp_path / "broken.step"
    bad.write_text("invalid STEP geometry", encoding="ascii")
    for invalid in [tmp_path / "missing.step", bad]:
        for a, b in [(good, invalid), (invalid, good)]:
            result = compare(a, b)
            assert result["passed"] is False
            assert isinstance(result["why"], str) and result["why"]


@pytest.mark.parametrize("key", ["max_displacement_mm", "max_error_mm3"])
@pytest.mark.parametrize("value", [-0.01, math.nan, math.inf, -math.inf])
def test_invalid_limits_raise(tmp_path: Path, key: str, value: float) -> None:
    part = _step(tmp_path, "valid", Box(1, 1, 1))
    with pytest.raises(ValueError):
        compare(part, part, **{key: value})


def test_malformed_step_cli_returns_one_json_record(tmp_path: Path) -> None:
    import json
    import subprocess
    import sys

    invalid = tmp_path / "bad.step"
    invalid.write_text("invalid STEP geometry", encoding="utf-8")
    result = subprocess.run([sys.executable, "-m", "hotend_agent.eval_reference",
                             str(invalid), str(invalid)], check=False, capture_output=True, timeout=60)
    assert result.returncode == 1
    assert json.loads(result.stdout)["passed"] is False
