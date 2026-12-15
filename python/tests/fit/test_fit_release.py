"""A grip and a plausible strain estimate alone cannot establish a clear opening."""

from types import SimpleNamespace

import pytest
from build123d import Box, Pos, Rot
from test_fit_hold import (
    TPU,
    WALL,
    brick,
    contract_rows,
    open_case,
    outer,
    reach_at_tight,
    resolver,
    row,
    spring_case,
)

from hotend_engine.use_contract import _way_out
from hotend_fit.reference import _restored_spring, verify_pocket


def assert_trapped(r, case):
    assert case.is_valid and len(case.solids()) == 1
    rows = contract_rows({"case": case}, r, ["case"])
    pocket = row(rows, "reference_fit", "pocket")
    assert pocket.status == "fail", pocket.message
    assert pocket.data["held"]["bound"]["ok"] is False
    assert pocket.data["path_clear"] is False
    assert "goes_on" not in pocket.data
    assert row(rows, "contract", "requirement").data["met"] is False
    requirement = SimpleNamespace(reference="brick", fit_class="hold")
    assert _way_out([check.to_json() for check in rows], requirement).met is False
    return pocket.data


def test_a_fused_roof_stops_release_even_when_the_perimeter_stretches():
    r = resolver(material=TPU)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    case = open_case(pocket, above=2)
    roof = Pos(0, 0, 14.5) * Box(2 * outer(pocket, 30), 2 * outer(pocket, 15), 1.5)
    data = assert_trapped(r, case + roof)
    # The old edge-only estimate saw a lip just 0.005 mm deep on this solid roof.
    assert data["stretch_strain"] < data["stretch_limit"]
    (obstruction,) = data["release_obstructions"]
    assert obstruction["part"] == "case" and obstruction["volume"] > 2000


@pytest.mark.parametrize("turned", [False, True])
def test_a_crossbar_on_the_spring_carrier_above_the_grip_probes_traps_the_device(tmp_path, turned):
    r = resolver(tmp_path)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    shell, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13)
    x = outer(pocket, 30) - 0.7
    for sign in (-1, 1):
        shell += Pos(sign * x, 0, 14.5) * Box(1, 4, 2)
    bar = Pos(0, 0, 16) * Box(2 * x + 1, 4, 1.5)
    if turned:
        pocket.at = Pos(75, 44, -5) * Rot(90, 0, 0)
    clean = verify_pocket(pocket, [("case", pocket.at * shell)])
    assert clean.ok and clean.data["held"]["bound"]["ok"] is True
    assert clean.data["release_obstructions"] == []
    data = assert_trapped(r, pocket.at * (shell + bar))
    bound = data["held"]["bound"]
    assert bound["strain"] < bound["limit"] and bound["state"] == "fails"
    (obstruction,) = data["release_obstructions"]
    assert obstruction["part"] == "case" and obstruction["volume"] > 300


def test_an_uncut_case_cannot_claim_corner_slots_in_the_air(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), None)
    n = 2 ** -0.5
    pocket.spring_lip = _restored_spring({
        "cuts": 4, "cut_depth": 13, "wall": WALL, "cut_width": 1,
        "at": [[36 * s, 21 * t, s * n, t * n] for s in (-1, 1) for t in (-1, 1)]})
    data = assert_trapped(r, case)
    assert "measured corners" in data["held"]["bound"]["reason"]


def test_a_missing_wall_on_both_sides_of_a_declared_slot_does_not_count_as_a_cut(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    shell, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13)
    missing = Pos(30, 15, 10) * Box(6, 6, 18)
    data = assert_trapped(r, shell - missing)
    assert "both sides" in data["held"]["bound"]["reason"]


def test_a_web_between_slot_probes_still_ties_the_two_walls_together(tmp_path):
    from build123d import Location

    r = resolver(tmp_path)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13)
    u, v, du, dv = pocket.spring_lip["at"][0]
    # Halfway between the first two radial probes, spanning the whole slot width.
    depth = pocket.offset + WALL * 0.325
    pose = Location((u + du * depth, v + dv * depth, 13), (0, 0, 1), 45)
    web = pose * Box(0.12, 2.0, 1.0)
    data = assert_trapped(r, case + web)
    assert data["held"]["bound"]["uncut_slots"] == 1


def test_a_valid_bend_cannot_approve_release_through_another_part(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12).pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13)
    rows = contract_rows({"case": case, "cap": Pos(0, 0, 16) * Box(62, 3, 1)}, r, ["case", "cap"])
    report = row(rows, "reference_fit", "pocket")
    assert report.status == "fail"
    (block,) = report.data["release_obstructions"]
    assert block["part"] == "cap"
    requirement = SimpleNamespace(reference="brick", fit_class="hold")
    assert _way_out([check.to_json() for check in rows], requirement).met is False


def test_case_guidance_uses_split_frames_when_spring_strain_is_unknown():
    from hotend_fit import kinds

    case = kinds.card_for("case")
    assert case.ways["ABS"] == case.ways["ASA"] == "split_frame"
