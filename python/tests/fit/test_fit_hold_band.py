"""The hold band rule: a side holds when half of its straight length is held with no gap over
40 % of it; a lip that ends on the rounded part of a stated edge is held on a guess with the
sentence that says why, one beyond it or on an edge without a stated rounding says nothing;
openings cut at guessed positions where the lip dips are named. Invented shapes and the
public sample phone only."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest
from build123d import Align, Box, Pos
from test_fit_hold import (
    contract_rows,
    framed,
    held_of,
    outer,
    reach_for,
    resolver,
    row,
)

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from reference_stand_in import box_mesh

from hotend_engine import use_contract
from hotend_fit.components import load_component
from hotend_fit.reference import (
    GRIP_STATIONS,
    Reference,
    _band,
    _guessed_openings,
    _longest_gap,
    _outline_stations,
    _signed_area,
    inset_polygon,
    stacked_rings,
)

# A section of the brick's edge: rounded 1 mm in at the back and at the front.
SECTION = [(1.0, 0.0), (0.3, 0.3), (0.0, 1.0), (0.0, 7.0), (0.3, 7.7), (1.0, 8.0)]


def brick(rounded: bool = False) -> Reference:
    """The 60 x 30 x 8 slab of test_fit_hold, measured; `rounded` gives it SECTION."""
    if not rounded:
        vertices, triangles = box_mesh((60.0, 30.0, 8.0), (-30.0, -15.0, 0.0))
        return Reference("brick", vertices, triangles, provenance="measured")
    outline = np.array([(-30.0, -15.0), (30.0, -15.0), (30.0, 15.0), (-30.0, 15.0)])
    rings = [inset_polygon(outline, d) for d, _ in SECTION]
    vertices, triangles = stacked_rings(rings, [z for _, z in SECTION])
    return Reference("brick", vertices, triangles, provenance="measured", profiles={
        "+z": SECTION, "-z": [(d, 8.0 - z) for d, z in reversed(SECTION)]})


def strips(pocket, reach: float, spans: list[tuple[float, float]]) -> list:
    """Lips on both long sides (+y and -y) reaching `reach` over the thing along x in each of
    `spans`, inside the side band (|x| < 24)."""
    low, high = pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0
    out = outer(pocket, 15.0)
    size = out - (15.0 - reach)
    pieces = []
    for sign in (1.0, -1.0):
        for x0, x1 in spans:
            middle = sign * (15.0 - reach + size / 2)
            pieces.append(Pos((x0 + x1) / 2, middle, low) * Box(
                x1 - x0, size, high - low, align=(Align.CENTER, Align.CENTER, Align.MIN)))
    return pieces


def held_and_row(tmp_path, reference, reach_over: float, spans):
    r = resolver(tmp_path)
    pocket = reference.pocket("hold", ctx=r, name="b", removable="frame")
    results = contract_rows(framed(pocket, strips(pocket, reach_for(pocket, reach_over), spans)),
                            r, ["case", "frame"])
    return held_of(results), row(results, "contract", "requirement")


def test_the_longest_gap_counts_runs_from_either_end():
    assert _longest_gap([True, False, False, True]) == 0.5
    assert _longest_gap([False, True, True, True]) == 0.25
    assert _longest_gap([True] * 4) == 0.0 and _longest_gap([]) == 1.0


def test_half_a_side_with_a_long_gap_does_not_hold(tmp_path):
    # 28 of the side's 48 mm held, in two pieces with 20 mm (42 %) between them.
    held, grip = held_and_row(tmp_path, brick(), 0.5, [(-24.0, -10.0), (10.0, 24.0)])
    side = {b["band"]: b for b in held["bands"]}["+y"]
    assert side["share"] > 0.5 and 0.4 < side["longest_gap_share"] < 0.45
    assert side["longest_gap_mm"] == pytest.approx(20.0, abs=1.5)
    assert not side["holds"] and held["held_by"] is None and held["verdict"] == "not_held"
    assert held["side_share"] == 0.5 and held["side_gap"] == 0.4
    assert held["side_provenance"] == "guessed"
    assert grip.status == "fail", grip.message
    assert "the lip does not hold the thing: +x is held along 0% of its length" in grip.message
    assert re.search(r"\+y has a gap of 4[0-9]% of its length \((19|20|21) mm\)", grip.message), grip.message
    assert "each held along at least half of its straight length with no gap over 40%" in grip.message


def test_a_side_with_one_short_gap_holds_and_a_mesh_says_nothing_of_rounding(tmp_path):
    # 36 of 48 mm held, 12 mm (25 %) open in the middle: one port's worth.
    held, grip = held_and_row(tmp_path, brick(), 0.5, [(-24.0, -6.0), (6.0, 24.0)])
    side = {b["band"]: b for b in held["bands"]}["+y"]
    assert side["longest_gap_share"] == pytest.approx(0.25, abs=0.03) and side["holds"]
    assert held["held_by"] == "opposite_sides" and held["held_bands"] == ["+y", "-y"]
    assert held["edge"] == {"rounding_mm": 0.0, "from": "mesh"}
    assert "on two opposite sides (+y and -y)" in grip.message
    assert "rounds" not in grip.message and "slope" not in grip.message
    assert grip.data["hold"]["rounding_from"] == "mesh" and grip.data["hold"]["on_rounding"] == []


@pytest.mark.parametrize("over", [0.5, 1.5])
def test_a_lip_that_ends_on_a_stated_rounding_holds_on_a_guess(tmp_path, over):
    held, grip = held_and_row(tmp_path, brick(rounded=True), over, [(-20.0, 20.0)])
    assert held["edge"]["from"] == "stated"
    assert held["edge"]["rounding_mm"] == pytest.approx(1.0, abs=0.02)
    # Engaged as before: the rounding is not taken from the reach.
    assert held["verdict"] == "held" and held["held_bands"] == ["+y", "-y"], held["bands"]
    side = {b["band"]: b for b in held["bands"]}["+y"]
    assert grip.status == "warn" and grip.data["met"] is True
    assert (side["reach_max_mm"] < 1.0) == (over == 0.5), side
    if side["reach_max_mm"] < 1.0:
        assert side["ends_on_rounding"]
        assert (f"the lip ends {side['reach_max_mm']:.1f} mm in on an edge that rounds 1.0 mm in "
                "(+y, -y): it bears on a slope, so a pull wedges it open; whether it holds "
                "depends on how stiff the lip and the wall are") in grip.message
        assert [s["band"] for s in grip.data["hold"]["on_rounding"]] == ["+y", "-y"]
    else:
        # Beyond the rounding: no sentence.
        assert not side["ends_on_rounding"] and "slope" not in grip.message
        assert grip.data["hold"]["on_rounding"] == []


def test_an_opening_at_a_guessed_position_is_named_on_its_side():
    phone = load_component("sample_phone")
    phone.feature("mode_button")
    phone.feature("side_button")
    frame = phone.reference._frame("+z")
    pocket = SimpleNamespace(reference=phone.reference, _frame=frame,
                             resolver=SimpleNamespace(components={"sample_phone": phone}))
    polygons = [p for p in (np.array(q) for q in frame.base.to_polygons())
                if len(p) >= 3 and _signed_area(p) > 0]
    stations, normals = _outline_stations(polygons, GRIP_STATIONS)
    bands = [_band(s, n, frame.bounds) for s, n in zip(stations, normals, strict=True)]
    def dip_at(x, y):
        overlap = np.full(len(stations), 1.0)
        overlap[int(np.argmin(np.linalg.norm(stations - np.array([x, y]), axis=1)))] = -1.0
        return overlap

    # The lip dips at the mode button, whose height is a guess: named on its side.
    assert _guessed_openings(pocket, stations, bands, dip_at(-40.0, 45.0), 0.3) == {
        "-x": ["mode_button"]}
    # A dip at the side button, whose position is stated: not named.
    assert _guessed_openings(pocket, stations, bands, dip_at(40.0, 10.0), 0.3) == {}
    # Held all round, or short all along the side: no opening breaks the lip.
    assert _guessed_openings(pocket, stations, bands, np.ones(len(stations)), 0.3) == {}
    assert _guessed_openings(pocket, stations, bands, np.full(len(stations), -2.0), 0.3) == {}


@pytest.mark.parametrize("flexible", [False, True])
def test_the_use_contract_names_what_the_hold_rests_on(flexible):
    hold = {"verdict": "held", "rounding_from": "stated", "flexible": flexible,
            "on_rounding": [{"band": "+x", "reach_mm": 0.6}, {"band": "-x", "reach_mm": 0.6}],
            "openings_guessed": {"-x": ["mode_button"]}}
    rows = [{"id": "contract", "status": "warn", "data": {
        "kind": "requirement", "requirement": "grip", "met": True, "hold": hold}}]
    answer = use_contract._hold(rows, SimpleNamespace(id="grip"))
    assert answer.met is True
    assert answer.guesses == (
        ("the lip ends on the rounded edge (+x, -x): it bears on a slope, and how stiff the "
         "lip and the wall are decides whether it holds"),
        "openings at guessed positions on -x: mode_button")
    hint = "a lip that reaches further over the rounding, or a tighter fit, holds better"
    soft = "; a soft lip that gives way is the usual way a case lets go"
    assert answer.hint == hint + (soft if flexible else "")
    assert "will hold" not in answer.hint
    # No rounding stated, or a mesh: no guess about it and no hint.
    plain = use_contract._hold([{**rows[0], "data": {**rows[0]["data"], "hold": {
        "verdict": "held", "rounding_from": "mesh", "on_rounding": []}}}], SimpleNamespace(id="grip"))
    assert plain.guesses == () and plain.hint is None


def test_the_hint_follows_the_test_piece_step():
    # characteristic_state: a held grip with a test piece prints it, then the hint.
    from hotend_fit.contract import parse_contract, parse_use

    contract = parse_contract({"name": "c", "parts": ["case"], "requirements": [
        {"id": "grip", "kind": "reference_fit", "reference": "brick", "fit_class": "hold",
         "params": ["lip"], "provenance": "guessed"}]})
    item = parse_use({"kind": "case", "characteristics": [
        {"id": "grips", "what": "The lip keeps the brick in", "feature": "lip",
         "proof": {"requirement": "grip", "aspect": "hold"}}]}).characteristics[0]
    hold = {"verdict": "held", "rounding_from": "stated", "flexible": True,
            "on_rounding": [{"band": "+y", "reach_mm": 0.6}], "openings_guessed": {}}
    rows = [{"id": "contract", "status": "warn", "data": {
        "kind": "requirement", "requirement": "grip", "met": True, "hold": hold}}]
    pieces = SimpleNamespace(pieces={"lip": SimpleNamespace(tests=["grip"])})
    state, _, step = use_contract.characteristic_state(
        item, {"grip": contract.requirements[0]}, rows, {}, pieces)
    assert state == "on_guess"
    assert step == ("print test piece lip; a lip that reaches further over the rounding, or a "
                    "tighter fit, holds better; a soft lip that gives way is the usual way a "
                    "case lets go")
