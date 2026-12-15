"""Round pockets are checked on the exact CAD solid at one fixed position."""

from __future__ import annotations

import importlib
import textwrap

import pytest
from build123d import Align, Box, Cylinder, Pos
from conftest import ASKED_CHECKS, build_request, prepare_job, run_worker
from pydantic import ValidationError

from hotend_engine import docs
from hotend_engine.checks import CheckEnv
from hotend_engine.checks.contract import contract
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_contract

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)
TARGET = {"id": "seat", "kind": "cylinder_min", "part": "tray", "center": [0, 0, 2],
          "diameter": 82, "depth": 1, "provenance": "measured"}


def promise(**changes):
    return parse_contract({"name": "Tray", "parts": ["tray"],
                           "requirements": [{**TARGET, **changes}]})


def check(shape, **changes):
    env = CheckEnv([NamedPart("tray", shape, "#4c78a8")], BuildContext(None, None, None),
                   CheckOptions(contract=True), contract=promise(**changes))
    result, = contract(env)
    return result


def tray(diameter=82, depth=1):
    shell = Cylinder(diameter / 2 + 3, 2 + depth, align=BOTTOM)
    return shell - Pos(0, 0, 2) * Cylinder(diameter / 2, depth + 1, align=BOTTOM)


@pytest.mark.parametrize("bad", [
    {"diameter": 0}, {"depth": -1}, {"center": [0, 1]}, {"center": [0, 1, float("inf")]},
    {"diameter": float("nan")}, {"part": "other"}, {"axis": "+x"}, {"size": [82, 82, 1]},
])
def test_invalid_targets_rejected(bad):
    with pytest.raises(ValidationError):
        promise(**bad)


@pytest.mark.parametrize(("diameter", "depth"), [(82, 1), (62, 48), (3, 0.5)])
def test_exact_size_and_off_axis_floor_are_supported(diameter, depth):
    shape = Pos(15, -10, -6) * tray(diameter, depth)
    result = check(shape, center=[15, -10, -4], diameter=diameter, depth=depth)
    assert result.status == "pass" and result.data["met"] is True, result.message
    assert result.data["center"] == [15, -10, -4]
    assert result.data["diameter"] == diameter and result.data["depth"] == depth
    assert result.data["parts"] == ["tray"] and result.data["axis"] == "+z"
    assert result.data["requirement_kind"] == "cylinder_min"
    assert result.data["provenance"] == "measured"


def test_enough_room_in_a_rectangular_tray_is_also_a_valid_round_seat():
    shell = Box(90, 100, 6, align=BOTTOM)
    shape = shell - Pos(0, 0, 2) * Box(82, 84, 6, align=BOTTOM)
    assert check(shape).status == "pass"


@pytest.mark.parametrize(("change", "why"), [
    ({"diameter": 82.02}, "too narrow"),
    ({"depth": 1.02}, "outside"),
    ({"center": [0.02, 0, 2]}, "blocked"),
    ({"center": [0, 0, 1.98]}, "blocked"),
    ({"center": [0, 0, 2.02], "depth": 0.9}, "floor"),
])
def test_cannot_relocate_resize_or_swap_depth_to_make_it_fit(change, why):
    result = check(tray(), **change)
    assert result.status == "fail" and result.data["met"] is False, result.message
    assert why in result.message


def test_an_internal_rib_or_a_lip_above_the_required_depth_blocks_entry():
    for height in (2.37, 6.3):
        # A 0.04 mm thick radial fin well away from any mid-height or end slice.
        shape = tray(depth=5) + Pos(40, 7, height) * Box(4, 0.5, 0.04)
        result = check(shape)
        assert result.status == "fail" and "blocked" in result.message, result.message
        low, high = result.data["obstruction_bounds"]
        assert low[2] <= height <= high[2]
        assert "Check material at Z" in result.message


def test_through_bore_and_partial_floor_are_both_unsupported():
    for hole in (Cylinder(41, 10), Pos(-16, 12, 0) * Cylinder(0.2, 10)):
        result = check(tray() - hole)
        assert result.status == "fail" and "floor" in result.message, result.message
        low, high = result.data["missing_floor_bounds"]
        assert low[0] < -16 < high[0] and low[1] < 12 < high[1]
        assert "Check X" in result.message


def test_outside_seat_reports_only_missed_axes_in_the_actual_frame():
    shape = Pos(10, 0, 7) * tray()
    result = check(shape, center=[16, 0, 9], depth=2)
    assert result.status == "fail"
    assert "X bounds -34..54 mm" in result.message
    assert "Z bounds 7..10 mm" in result.message
    assert "Y bounds" not in result.message


def test_rim_must_surround_the_disc_at_every_height():
    # A thin gap halfway up, or a shallow rim with a taller post off to one side.
    gap = tray() - Pos(43, 0, 2.41) * Box(8, 0.5, 0.04)
    low = tray(depth=0.5) + Pos(-42, 0, 2.5) * Box(1, 1, 2)
    for shape in (gap, low):
        result = check(shape)
        assert result.status == "fail" and "open at the side" in result.message, result.message


def test_guesses_stay_visible_and_target_identity_includes_location():
    shape = tray(diameter=84)
    measured = check(shape)
    guessed = check(shape, provenance="guessed")
    assert guessed.status == "warn" and guessed.data["met"] is True
    assert "round pocket" in guessed.data["question"]["text"]
    assert measured.data["target_sha256"] == guessed.data["target_sha256"]
    moved = check(shape, center=[0.1, 0, 2])
    assert moved.status == "pass"
    assert measured.data["target_sha256"] != moved.data["target_sha256"]


def test_incomplete_boolean_never_counts_as_clearance(monkeypatch):
    def broken(*args, **kwargs):
        raise RuntimeError("failed cut")

    monkeypatch.setattr(importlib.import_module("hotend_engine.checks.contract"),
                        "_pocket_solids", broken)
    result = check(tray())
    assert result.status == "fail" and result.data["met"] is None


def test_read_docs_example_builds_and_checks_in_the_real_worker(tmp_path):
    hit, = docs.search(docs.build_index()[0], "cylinder_min", 1)
    assert hit["name"] == "hotend_fit.contract.CylinderMin" and "[...]" not in hit["doc"]
    script = textwrap.dedent(hit["doc"].split("\n\n", 1)[1])
    request = build_request(checks={**ASKED_CHECKS, "require_use": True})
    job = prepare_job(tmp_path / "coaster", request)
    (job / "model.py").write_text(script)
    built = run_worker(job)
    assert built.result["status"] == "ok", built.result.get("error")
    row = built.check("contract", "tray")
    assert row["status"] == "pass" and row["data"]["diameter"] == 68
    room, = built.result["use_brief"]["characteristics"]
    assert room["by"] == "contract:seat" and room["state"] == "checked"
