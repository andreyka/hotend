"""The `hold` fit: its class by family, the held check per band of the rim,
the contract row that never fails on a guess, the spring_lip card and the narrow way the
trapped verdict gives way. Invented shapes only: the `brick` of test_fit_reference.

Most cases use the calibrated table of fit_helpers (hole offset 0.06 +/- 0.01): with the
guessed defaults a snug hold on the 60 mm brick prints anywhere from -0.10 to +0.30 mm per
side, and no lip both passes the PLA bend at a 9 mm cut and holds past the 0.3 mm margin."""

from __future__ import annotations

import sys
from pathlib import Path

import numpy as np
import pytest
from build123d import Align, Box, Location, Plane, Polygon, Pos, extrude, mirror
from fit_helpers import check_env, context, write_table

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from reference_stand_in import box_mesh

from hotend_engine.checks import run_checks
from hotend_engine.checks.reference_fit import FRAME_NOT_CHECKED
from hotend_engine.use_brief import use_brief
from hotend_fit import cards, fit
from hotend_fit.cards import CardError
from hotend_fit.contract import parse_contract, parse_use
from hotend_fit.reference import NOT_AT_CORNERS, Reference, verify_pocket

TPU = {"id": "tpu-95a", "family": "TPU"}
WALL, BACK = 1.6, 1.6
LIP_SPECS = {"lip": {"default": 1.0, "provenance": "guessed", "label": "Lip (measure)"}}


def brick(provenance: str = "measured", height: float = 8.0) -> Reference:
    """A rigid 60 x 30 slab, 8 mm high unless told, standing on z = 0, centred on the Z axis."""
    vertices, triangles = box_mesh((60.0, 30.0, height), (-30.0, -15.0, 0.0))
    return Reference("brick", vertices, triangles, provenance=provenance)


def resolver(tmp_path: Path | None = None, material: dict | None = None) -> fit.FitResolver:
    extra = {"material": material} if material else {}
    if tmp_path is not None:
        extra["calibration_path"] = str(write_table(tmp_path))
    return fit.resolver_for(context(**extra))


def gaps(pocket) -> tuple[float, float, float]:
    """(drawn, tightest, loosest) gap per side of the pocket, as the resolver prints it."""
    printed = pocket.resolver.robustness(pocket.clearance)["printed"].values()
    return pocket.clearance.gap, min(printed), max(printed)


def reach_for(pocket, overlap: float) -> float:
    """The lip as drawn over the thing whose overlap past the loosest gap is `overlap`."""
    drawn, _, loose = gaps(pocket)
    return overlap + 2 * loose - drawn


def reach_at_tight(pocket, y_tight: float) -> float:
    """The lip as drawn whose reach at the tightest printed gap is `y_tight`."""
    drawn, tight, _ = gaps(pocket)
    return y_tight - (drawn - tight)


def open_case(pocket, above: float):
    """A shell around the brick, open at the top, its walls `above` mm over the thing."""
    shell = Pos(0, 0, -BACK) * pocket.room(offset=pocket.offset + WALL, top=BACK + above)
    return pocket.cut(shell, at=Pos(0, 0, 0), through=True)


def lip_zone(pocket, above: float) -> tuple[float, float]:
    low = pocket.depth * pocket.scale + pocket.top_gap
    return low, pocket.depth * pocket.scale + above


def outer(pocket, half: float) -> float:
    return half * pocket.scale + pocket.offset + WALL


def side_strip(pocket, side: str, reach: float, z: tuple[float, float], span: float | None = None):
    """A lip on one side of the brick reaching `reach` over it, `span` mm either side of the
    side's middle (inside its band): by default 11 mm on a short side (22 of its 24 mm band)
    and 16 on a long one (32 of 48), so a side held by it holds by half its length."""
    if span is None:
        span = 11.0 if side[1] == "x" else 16.0
    sign = 1.0 if side[0] == "+" else -1.0
    half = 30.0 if side[1] == "x" else 15.0
    inner, out = half - reach, outer(pocket, half)
    size = out - inner
    across = (size, 2 * span) if side[1] == "x" else (2 * span, size)
    middle = sign * (inner + size / 2)
    at = (middle, 0.0) if side[1] == "x" else (0.0, middle)
    return Pos(at[0], at[1], z[0]) * Box(*across, z[1] - z[0], align=(Align.CENTER, Align.CENTER, Align.MIN))


def corner_pad(pocket, sx: float, sy: float, reach: float, z: tuple[float, float]):
    """An L-shaped lip at one corner of the brick, reaching `reach` over it along both sides
    of the corner band (|x| >= 24, |y| >= 12)."""
    ox, oy = outer(pocket, 30.0), outer(pocket, 15.0)
    along_x = Box(ox - (30.0 - reach), oy - 12.0, z[1] - z[0], align=(Align.MIN, Align.MIN, Align.MIN))
    along_y = Box(ox - 24.0, oy - (15.0 - reach), z[1] - z[0], align=(Align.MIN, Align.MIN, Align.MIN))
    pad = Pos(30.0 - reach, 12.0, z[0]) * along_x + Pos(24.0, 15.0 - reach, z[0]) * along_y
    if sx < 0:
        pad = mirror(pad, Plane.YZ)
    if sy < 0:
        pad = mirror(pad, Plane.XZ)
    return pad


def framed(pocket, pieces: list):
    """The open case and a separate frame of lips on top of it (named removable)."""
    case = open_case(pocket, above=pocket.top_gap)
    frame = pieces[0]
    for piece in pieces[1:]:
        frame = frame + piece
    return {"case": case, "frame": frame}


def contract_rows(shapes: dict, r, contract_parts: list[str]) -> list:
    env = check_env(shapes, r, mesh=False, contract=True, only=("contract", "reference_fit"))
    env.contract = parse_contract({"name": "t", "parts": contract_parts, "requirements": [
        {"id": "grip", "kind": "reference_fit", "reference": "brick", "fit_class": "hold",
         "params": ["lip"], "provenance": "guessed"}]})
    env.param_specs = LIP_SPECS
    return run_checks(env)


def row(results, check_id: str, kind: str):
    found = [r for r in results if r.id == check_id and r.data.get("kind") == kind]
    assert len(found) == 1, [(r.id, r.data.get("kind"), r.message[:80]) for r in results]
    return found[0]


def held_of(results) -> dict:
    return row(results, "reference_fit", "pocket").data["held"]


# --- 1. the class by family ---------------------------------------------------------------


def test_1_hold_resolves_by_family():
    for material, resolved in ((TPU, "stretch"), ({"id": "pla-basic", "family": "PLA"}, "snug"),
                               ({"id": "pa6-x", "family": "PA6"}, "snug")):
        r = resolver(material=material)
        clearance = r.clearance("hold", 60.0, printed_peg=False)
        assert clearance.fit_class == "hold" and clearance.resolved_as == resolved, material
        assert clearance.target == pytest.approx(r.clearance(resolved, 60.0, printed_peg=False).target)
        assert r.robustness(clearance)["window"] == list(fit.ALL_FIT_CLASSES[resolved].window(60.0))
    pocket = brick().pocket("hold", ctx=resolver(), name="b")
    assert pocket.drawn_as == "snug"
    assert "hold" in fit.RESOLVED_CLASSES and "hold" not in fit.ALL_FIT_CLASSES
    # A hold requirement lists its lip.
    with pytest.raises(Exception, match="a hold fit lists the size of its lip in params"):
        parse_contract({"name": "t", "parts": ["case"], "requirements": [
            {"id": "grip", "kind": "reference_fit", "reference": "brick", "fit_class": "hold",
             "provenance": "guessed"}]})


# --- 2. bands, by share ---------------------------------------------------------------------


@pytest.mark.parametrize(("lips", "held_by", "status"), [
    (("+x", "-x"), "opposite_sides", "warn"),
    (("+x",), None, "fail"),
    (("corners",), "corners", "warn"),
    (("three_corners",), None, "fail"),
])
def test_2_bands_on_the_brick_hold_on_opposite_sides_or_all_four_corners(tmp_path, lips, held_by, status):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    reach = reach_for(pocket, 0.5)
    if lips == ("corners",):
        pieces = [corner_pad(pocket, sx, sy, reach, z) for sx in (1, -1) for sy in (1, -1)]
    elif lips == ("three_corners",):
        pieces = [corner_pad(pocket, sx, sy, reach, z) for sx, sy in ((1, 1), (1, -1), (-1, 1))]
    else:
        pieces = [side_strip(pocket, side, reach, z) for side in lips]
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    held = held_of(results)
    assert held["held_by"] == held_by, held["bands"]
    assert held["outline"] == "verified" and held["way"] == "split_frame"
    grip = row(results, "contract", "requirement")
    assert grip.status == status, grip.message
    if status == "fail":
        assert "is not met: the lip does not hold the thing: " in grip.message
        assert "a holding fit needs two opposite sides, each held along at least half" in grip.message
    else:
        words = "two opposite sides (+x and -x)" if held_by == "opposite_sides" else "all four corners"
        assert f"by at least 0.3 mm beyond the loosest gap on {words}" in grip.message
    bands = {b["band"]: b for b in held["bands"]}
    assert set(bands) == {"+x", "-x", "+y", "-y", "+x+y", "+x-y", "-x+y", "-x-y"}
    assert held["min_share"] == 0.25 and held["min_share_provenance"] == "guessed"


def test_2b_a_single_nub_does_not_hold(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    reach = reach_for(pocket, 0.5)
    # A nub 3 mm wide in the middle of each long side: about 5 % of the 60 mm side.
    pieces = [side_strip(pocket, side, reach, z, span=1.5) for side in ("+y", "-y")]
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    held = held_of(results)
    bands = {b["band"]: b for b in held["bands"]}
    # About 3 of the side band's 48 mm: a share of its own stations, not of the whole rim.
    assert 0.05 < bands["+y"]["share"] < 0.25 and not bands["+y"]["holds"]
    assert bands["+y"]["reach_max_mm"] == pytest.approx(reach, abs=1e-6)
    assert held["held_by"] is None


def test_2c_a_lip_that_tapers_out_along_most_of_a_side_holds(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    oy = outer(pocket, 15.0)
    pieces = []
    for sign in (1, -1):
        # From 1.2 mm over the thing at x = -24 to nothing at x = +24 (80 % of the side).
        points = [(-24.0, sign * (15.0 - 1.2)), (24.0, sign * 15.0), (24.0, sign * oy), (-24.0, sign * oy)]
        if sign < 0:
            points.reverse()
        pieces.append(Pos(0, 0, z[0]) * extrude(Polygon(*points, align=None), z[1] - z[0]))
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    held = held_of(results)
    bands = {b["band"]: b for b in held["bands"]}
    assert bands["+y"]["reach_min_mm"] < 0.05 and bands["+y"]["reach_max_mm"] > 1.0
    assert bands["+y"]["share"] > 0.5 and bands["+y"]["holds"]
    assert held["held_by"] == "opposite_sides" and held["held_bands"] == ["+y", "-y"]


# --- 3. the margin, and the boundary of a FAIL --------------------------------------------------


@pytest.mark.parametrize(("overlap", "pla", "tpu"), [(0.25, "short", "short"), (0.5, "held", "short")])
def test_3_the_margin_depends_on_the_family(tmp_path, overlap, pla, tpu):
    for material, expected, margin in ((None, pla, 0.3), (TPU, tpu, 0.8)):
        r = resolver(tmp_path if material is None else None, material)
        pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
        z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
        reach = reach_for(pocket, overlap)
        pieces = [side_strip(pocket, side, reach, z) for side in ("+x", "-x")]
        results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
        held = held_of(results)
        assert held["verdict"] == expected, (material, held["bands"][:2])
        assert held["margin_mm"] == margin and held["margin_provenance"] == "guessed"
        grip = row(results, "contract", "requirement")
        assert grip.status == "warn", grip.message
        if expected == "short":
            assert (f"the lip reaches past the loosest gap by {overlap:.2f} mm on +x and -x, under "
                    f"the {margin:g} mm margin, which is a guess; print the lip test piece to try "
                    "it") in grip.message
            assert grip.data["met"] is None and not grip.data.get("not_checkable")


@pytest.mark.parametrize(("overlap", "status", "said"), [
    (0.0, "fail", "is not met: the lip does not hold the thing: "),
    (0.01, "warn", "is not decided: the lip reaches past the loosest gap by 0.01 mm"),
    (0.3, "warn", "is met: the lip reaches past the thing by at least 0.3 mm"),
])
def test_3b_only_a_lip_that_reaches_nowhere_fails(tmp_path, overlap, status, said):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    reach = reach_for(pocket, overlap)
    pieces = [side_strip(pocket, side, reach, z) for side in ("+x", "-x")]
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    grip = row(results, "contract", "requirement")
    assert grip.status == status and said in grip.message, grip.message
    bands = {b["band"]: b for b in held_of(results)["bands"]}
    assert bands["+x"]["overlap_loose_mm"] == pytest.approx(overlap, abs=1e-6)


# --- 4 and 5. never a plain pass; a guessed outline decides nothing ----------------------------


def test_4_a_verified_held_lip_is_met_on_a_guess_never_a_pass(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    pieces = [side_strip(pocket, side, reach_for(pocket, 0.6), z) for side in ("+x", "-x")]
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    grip = row(results, "contract", "requirement")
    assert grip.status == "warn" and grip.data["met"] is True
    assert "is met" in grip.message and "It rests on a guess: The 0.3 mm the lip must reach past " \
        "the gap is a guess for PLA. Print the lip test piece and say whether the thing stays " \
        "in, is too tight or too loose." in grip.message
    assert grip.data["question"]["guessed_params"] == ["lip"]
    for words in ("will hold", "will fit"):
        assert words not in grip.message


@pytest.mark.parametrize("overlap", [0.6, -0.2])
def test_5_a_guessed_outline_is_a_question_held_or_not(tmp_path, overlap):
    r = resolver(tmp_path)
    pocket = brick("guessed").pocket("hold", ctx=r, name="b", removable="frame")
    z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
    pieces = [side_strip(pocket, side, reach_for(pocket, overlap), z) for side in ("+x", "-x")]
    results = contract_rows(framed(pocket, pieces), r, ["case", "frame"])
    held = held_of(results)
    assert held["outline"] == "guessed" and held["verdict"] == "guessed_outline"
    grip = row(results, "contract", "requirement")
    assert grip.status == "warn" and grip.data["met"] is None
    words = "two opposite sides (+x and -x)" if overlap > 0 else \
        "neither two opposite sides nor all four corners"
    assert (f"The thing's outline is a guess, so the lip cannot be judged yet: as drawn it holds on "
            f"{words}. Measure the thing, or print the lip test piece.") in grip.message


# --- 6 to 9j. the trapped verdict and the spring cuts -------------------------------------------


def spring_case(pocket, reach: float, cut_depth: float | None, *, at=None, declared=None):
    """The open case with lips on +x and -x and, with `cut_depth`, spring cuts."""
    case = open_case(pocket, above=2.0)
    z = lip_zone(pocket, 2.0)
    for side in ("+x", "-x"):
        case = case + side_strip(pocket, side, reach, z)
    if cut_depth is None:
        return case, None
    lip = cards.spring_lip(pocket, WALL, cut_depth=cut_depth, ctx=pocket.resolver, _at=at)
    case = lip.apply_a(case)
    if declared is not None:
        pocket.spring_lip = {**pocket.spring_lip, "cut_depth": declared}
    return case, lip


def rim_top(pocket) -> float:
    """The height of the open case's rim (`open_case(pocket, above=2.0)`)."""
    return pocket.depth * pocket.scale + 2.0


def trapped_words(report) -> str:
    worst = max(report.data["blocked"], key=lambda entry: entry["volume"])
    return (f"the thing is trapped: '{worst['part']}' has {worst['volume']:.1f} mm3 of material in "
            "its way out along +Z (an undercut or a rim narrower than the thing). Open the pocket "
            "along that direction, or name a part that is taken off first in `removable`")


def assert_trapped_as_ever(report):
    assert report.problems == [trapped_words(report)], report.problems
    assert report.message == (f"The hold pocket 'b' for 'brick' is not proven: "
                              f"{trapped_words(report)}.")
    assert "goes_on" not in report.data


def needs_of(results, family: str = "PLA") -> dict:
    use = parse_use({"kind": "case", "holds": "brick", "needs": ["grips", "removable"]})
    brief = use_brief(use, {"id": "pla-basic", "family": family}, [r_.to_json() for r_ in results])
    return {need["need"]: need for need in brief["needs"]}


def test_6_a_bend_that_fails_as_drawn_leaves_the_thing_trapped(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, 1.2, 5.0)
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["at_corners"] and bound["ok"] is False and bound["state"] == "fails"
    assert bound["arm_mm"] == pytest.approx(8.0 - (rim_top(pocket) - 5.0), abs=1e-6)
    assert bound["strain"] == pytest.approx(1.5 * bound["wall_mm"] * bound["y_tight_mm"]
                                            / bound["arm_mm"] ** 2)
    assert bound["strain_drawn"] > bound["limit"]
    assert_trapped_as_ever(report)
    assert report.cautions[0].startswith("the spring cuts bend ")
    assert bound["root_by"] == "slot"
    assert report.cautions[0] == (
        f"the spring cuts bend {100 * bound['strain']:.1f} % at the tightest gap; PLA is taken to "
        f"allow 2 % (a guess). Cut deeper than {bound['arm_mm']:.1f} mm below the lip, make the "
        "lip shallower or the wall thinner")
    results = contract_rows({"case": case}, r, ["case"])
    assert needs_of(results)["removable"]["state"] == "not_met"


def test_6b_a_failing_bend_whose_arm_reaches_the_floor_does_not_say_cut_deeper(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, 1.2, 11.0)
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["state"] == "fails" and bound["root_by"] == "floor"
    assert bound["arm_mm"] == pytest.approx(8.0, abs=1e-6)
    assert_trapped_as_ever(report)
    assert report.cautions == [(
        f"the spring cuts bend {100 * bound['strain']:.1f} % at the tightest gap; PLA is taken to "
        "allow 2 % (a guess). The arm already reaches the pocket's floor: make the lip shallower "
        "or the wall thinner")]
    assert "Cut deeper" not in report.cautions[0]


def test_7_without_the_card_the_lip_stays_trapped_and_says_what_would_let_it_in(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, 1.2, None)
    report = verify_pocket(pocket, [("case", case)])
    assert report.data["held"]["way"] == "none" and report.data["held"]["bound"] is None
    assert_trapped_as_ever(report)
    assert report.cautions == [("A stiff lip that reaches 1.20 mm would crack or never go on; "
                                "add spring cuts, split the frame, or print in TPU.")]


def test_8_a_bend_that_passes_as_drawn_but_not_at_the_tightest_gap_is_not_decided(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    drawn, tight, loose = gaps(pocket)
    assert drawn - tight >= 0.1 and loose - tight >= 0.02
    arm = 8.0 - (rim_top(pocket) - 9.0)
    y_max = 0.02 * arm ** 2 / (1.5 * WALL)
    case, _ = spring_case(pocket, reach_at_tight(pocket, y_max + 0.05), 9.0)
    results = contract_rows({"case": case}, r, ["case"])
    pocket_row = row(results, "reference_fit", "pocket")
    bound = pocket_row.data["held"]["bound"]
    assert bound["arm_mm"] == pytest.approx(arm, abs=1e-6)
    assert bound["y_tight_mm"] == pytest.approx(y_max + 0.05, abs=1e-6)
    assert bound["y_drawn_mm"] == pytest.approx(y_max + 0.05 - (drawn - tight), abs=1e-6)
    assert bound["strain_drawn"] <= bound["limit"] < bound["strain"]
    assert bound["state"] == "not_decided" and bound["ok"] is None
    # No failure on a guess: the trapped verdict becomes a caution, the row a warning.
    assert pocket_row.status == "warn" and pocket_row.data["problems"] == []
    assert "goes_on" not in pocket_row.data and pocket_row.data["path_clear"] is False
    assert (f"Whether the thing goes in is not decided: the spring cuts bend "
            f"{100 * bound['strain_drawn']:.1f} % as drawn and {100 * bound['strain']:.1f} % at the "
            "tightest gap this printer may print; PLA is taken to allow 2 % (a guess). Print the "
            "lip test piece or calibrate the printer") in pocket_row.data["cautions"]
    assert "trapped" not in pocket_row.message
    assert pocket_row.message.startswith(
        "The seated part clears in CAD. Straight insertion is blocked. "
        "Test the spring lip before printing the whole part."
    )
    needs = needs_of(results)
    assert needs["removable"] == {"need": "removable", "state": "question",
                                  "by": "pocket:b/spring_cuts"}
    grip = row(results, "contract", "requirement")
    assert needs["grips"]["state"] == {True: "met_on_guess", False: "not_met",
                                       None: "question"}[grip.data["met"]]


def test_9_corner_cuts_whose_bend_passes_at_the_tightest_gap_let_the_thing_in(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12.0).pocket("hold", ctx=r, name="b")
    case, lip = spring_case(pocket, reach_at_tight(pocket, 0.6), 13.0)
    assert [slot[:2] for slot in lip.slots] == [(30.0, 15.0), (30.0, -15.0), (-30.0, -15.0), (-30.0, 15.0)]
    results = contract_rows({"case": case}, r, ["case"])
    pocket_row = row(results, "reference_fit", "pocket")
    assert pocket_row.status == "pass", pocket_row.message
    assert "Straight insertion is blocked" not in pocket_row.message
    bound = pocket_row.data["held"]["bound"]
    assert bound["ok"] is True and bound["state"] == "passes" and bound["carrier"] == "case"
    assert [s["cut_depth_measured_mm"] for s in bound["slots"]] == pytest.approx([13.0] * 4, abs=1e-6)
    assert ("the thing goes on by the spring cuts: "
            f"{100 * bound['strain']:.1f} % bend at the tightest gap, under 2 % for "
            "PLA (a guess)") in pocket_row.message
    assert pocket_row.data["held"]["held_by"] == "opposite_sides"
    grip = row(results, "contract", "requirement")
    assert grip.status == "warn" and grip.data["met"] is True and "is met" in grip.message
    assert needs_of(results)["removable"]["state"] == "met_on_guess"

    # The same cuts declared but never cut: the probe finds the wall whole, and nothing changes.
    r2 = resolver(tmp_path)
    bare = brick(height=12.0).pocket("hold", ctx=r2, name="b")
    case2, _ = spring_case(bare, reach_at_tight(bare, 0.6), None)
    bare.spring_lip = {"cuts": 4, "cut_depth": 13.0, "cut_width": 1.0, "wall": WALL,
                       "at": [tuple(slot) for slot in lip.slots]}
    report = verify_pocket(bare, [("case", case2)])
    assert_trapped_as_ever(report)
    assert report.cautions == [("spring_lip declares 4 cuts but 4 of them are not in case; cut "
                                "them with apply_a")]


def test_9b_cuts_in_the_middle_of_the_sides_leave_the_bend_unknown(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    middle = [(30.0, 0.0, 1.0, 0.0), (0.0, -15.0, 0.0, -1.0), (-30.0, 0.0, -1.0, 0.0),
              (0.0, 15.0, 0.0, 1.0)]
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), 9.0, at=middle)
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["at_corners"] is False and bound["ok"] is None and bound["state"] is None
    assert report.cautions == [NOT_AT_CORNERS]
    assert NOT_AT_CORNERS == ("the spring cuts are not all at the corners, so Hotend cannot work "
                              "out the bend")
    assert_trapped_as_ever(report)


def test_9c_the_arm_runs_from_the_slot_bottom_as_cut_not_as_declared(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 5.0, declared=9.0)
    assert pocket.spring_lip["cut_depth"] == 9.0
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["cut_depth_declared_mm"] == 9.0
    assert [s["cut_depth_measured_mm"] for s in bound["slots"]] == pytest.approx([5.0] * 4, abs=1e-6)
    arm = 8.0 - (rim_top(pocket) - 5.0)
    assert bound["arm_mm"] == pytest.approx(arm, abs=1e-6) and bound["root_by"] == "slot"
    assert bound["strain"] == pytest.approx(1.5 * bound["wall_mm"] * 0.6 / arm ** 2, rel=1e-6)
    assert bound["ok"] is False
    assert_trapped_as_ever(report)


def test_9d_the_arm_ends_at_the_lip_and_starts_at_the_slot_bottom_or_the_floor(tmp_path):
    for cut, root_by in ((9.0, "slot"), (11.0, "floor")):
        r = resolver(tmp_path)
        pocket = brick().pocket("hold", ctx=r, name="b")
        case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), cut)
        bound = verify_pocket(pocket, [("case", case)]).data["held"]["bound"]
        root = max(rim_top(pocket) - cut, 0.0)
        assert bound["z_lip_mm"] == 8.0 and bound["root_by"] == root_by, cut
        assert bound["z_root_mm"] == pytest.approx(root, abs=1e-6)
        assert bound["arm_mm"] == pytest.approx(8.0 - root, abs=1e-6)
        assert [s["bottom_mm"] for s in bound["slots"]] == pytest.approx([rim_top(pocket) - cut] * 4,
                                                                         abs=1e-6)
        assert bound["strain"] == pytest.approx(
            1.5 * bound["wall_mm"] * bound["y_tight_mm"] / bound["arm_mm"] ** 2)


def test_9e_a_part_taller_than_the_rim_does_not_deepen_the_cuts(tmp_path):
    arms = []
    for post in (False, True):
        r = resolver(tmp_path)
        pocket = brick().pocket("hold", ctx=r, name="b")
        case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), 9.0)
        parts = [("case", case)]
        if post:
            # A tall part beside the case, in nobody's way.
            parts.append(("post", Pos(60, 0, 0) * Box(4, 4, 40, align=(Align.CENTER, Align.CENTER, Align.MIN))))
        bound = verify_pocket(pocket, parts).data["held"]["bound"]
        assert bound["carrier"] == "case"
        arms.append(bound["arm_mm"])
    assert arms[1] == pytest.approx(arms[0], abs=1e-9)
    assert arms[0] == pytest.approx(8.0 - (rim_top(pocket) - 9.0), abs=1e-6)


def test_9f_a_groove_in_the_middle_of_the_wall_is_no_cut(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), None)
    slots = cards.spring_lip(pocket, WALL, cut_depth=9.0, ctx=r).slots
    top = rim_top(pocket)
    for u, v, du, dv in slots:
        # A groove 0.3 of the wall wide in its middle, 9 mm deep from the rim: both faces stay.
        middle = pocket.offset + WALL / 2
        turn = float(np.degrees(np.arctan2(dv, du)))
        case = case - Location((u + du * middle, v + dv * middle, top + 1.0), (0, 0, 1), turn) * Box(
            0.3 * WALL, 1.0, 10.0, align=(Align.CENTER, Align.CENTER, Align.MAX))
    pocket.spring_lip = {"cuts": 4, "cut_depth": 9.0, "cut_width": 1.0, "wall": WALL,
                         "at": [tuple(slot) for slot in slots]}
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["uncut_slots"] == 4 and bound["ok"] is False
    assert_trapped_as_ever(report)
    assert report.cautions == [("spring_lip declares 4 cuts but 4 of them are not in case; cut "
                                "them with apply_a")]


def test_9f2_a_slot_cut_only_across_a_declared_thinner_wall_is_no_cut(tmp_path):
    # Across the wall as built only the probe near its outer face meets the uncut part.
    declared = 0.9
    for through, uncut in ((declared, 4), (WALL + 0.5, 0)):
        r = resolver(tmp_path)
        pocket = brick().pocket("hold", ctx=r, name="b")
        case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), None)
        slots = cards.spring_lip(pocket, declared, cut_depth=9.0, ctx=r).slots
        top = rim_top(pocket)
        for u, v, du, dv in slots:
            # From 2 mm inside the thing's outline out to `through` past the wall's inner
            # face, 9 mm deep from the rim.
            inner, outer_ = -2.0, pocket.offset + through
            middle = (inner + outer_) / 2
            turn = float(np.degrees(np.arctan2(dv, du)))
            case = case - Location((u + du * middle, v + dv * middle, top + 1.0), (0, 0, 1), turn) * Box(
                outer_ - inner, 1.0, 10.0, align=(Align.CENTER, Align.CENTER, Align.MAX))
        pocket.spring_lip = {"cuts": 4, "cut_depth": 9.0, "cut_width": 1.0, "wall": declared,
                             "at": [tuple(slot) for slot in slots]}
        report = verify_pocket(pocket, [("case", case)])
        bound = report.data["held"]["bound"]
        assert bound["wall_declared_mm"] == declared
        # Probed again across the wall as built, which is thicker than declared.
        assert bound["slot_span_mm"] == pytest.approx(WALL, abs=0.01)
        assert bound["wall_measured_mm"] >= WALL - 0.01
        assert bound["uncut_slots"] == uncut, through
        if uncut:
            assert bound["ok"] is False
            assert_trapped_as_ever(report)
            assert report.cautions == [("spring_lip declares 4 cuts but 4 of them are not in "
                                        "case; cut them with apply_a")]
        else:
            assert bound["at_corners"] and bound["state"] is not None


def test_9g_the_wall_is_the_thickest_reading_along_the_arm_and_up_it(tmp_path):
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), 9.0)
    root = rim_top(pocket) - 9.0
    arm = 8.0 - root
    # A rib 1 mm thick outside the +x wall, around three quarters along it and only up to a
    # third of the arm: one of the nine readings sees it.
    ox = outer(pocket, 30.0)
    rib = Pos(ox - 0.01, 6.0, -BACK) * Box(1.01, 2.0, BACK + root + arm / 3,
                                          align=(Align.MIN, Align.CENTER, Align.MIN))
    report = verify_pocket(pocket, [("case", case + rib)])
    bound = report.data["held"]["bound"]
    assert bound["wall_measured_mm"] == pytest.approx(ox + 1.0 - (30.0 * pocket.scale + pocket.offset),
                                                      abs=1e-3)
    assert bound["wall_mm"] == bound["wall_measured_mm"] > WALL + 0.9


def test_9h_an_arm_whose_wall_no_ray_finds_leaves_the_bend_unknown(tmp_path):
    from hotend_fit.reference import WALL_NOT_MEASURED

    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.3), 9.0)
    root = rim_top(pocket) - 9.0
    # A window through the +y wall over most of its length, between the root and the lip.
    window = Pos(0, 15.0 + pocket.offset + WALL / 2, root + 0.2) * Box(
        44.0, WALL + 2.0, 8.0 - root - 0.4, align=(Align.CENTER, Align.CENTER, Align.MIN))
    report = verify_pocket(pocket, [("case", case - window)])
    bound = report.data["held"]["bound"]
    assert bound["wall_unmeasured"] == ["+y"] and bound["ok"] is None and bound["state"] is None
    assert WALL_NOT_MEASURED == "the wall could not be measured"
    assert report.cautions == [WALL_NOT_MEASURED]
    assert_trapped_as_ever(report)


def test_9i_lip_left_over_a_corner_leaves_the_bend_unknown(tmp_path):
    from hotend_fit.reference import CORNER_LIP

    r = resolver(tmp_path)
    pocket = brick(height=12.0).pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13.0)
    low, high = lip_zone(pocket, 2.0)
    oy = outer(pocket, 15.0)
    for sx in (1, -1):
        for sy in (1, -1):
            # A lip 0.4 mm over the long side in its corner band, clear of the slot.
            across = oy - (15.0 - 0.4)
            case = case + Pos(sx * 26.5, sy * (15.0 - 0.4 + across / 2), low) * Box(
                3.0, across, high - low, align=(Align.CENTER, Align.CENTER, Align.MIN))
    report = verify_pocket(pocket, [("case", case)])
    bound = report.data["held"]["bound"]
    assert bound["corner_lip"] is True and bound["ok"] is None and bound["state"] is None
    assert bound["uncut_slots"] == 0
    assert CORNER_LIP == ("the lip reaches over the corners, where the wall is curved and this "
                          "estimate does not hold; keep the lip on the straight sides")
    assert report.cautions == [CORNER_LIP]
    assert_trapped_as_ever(report)


def test_9j_spring_lip_clears_the_corner_bands_of_a_lip_all_round(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12.0).pocket("hold", ctx=r, name="b")
    shell = Pos(0, 0, -BACK) * pocket.room(offset=pocket.offset + WALL, top=BACK + 2.0)
    case = pocket.cut(shell, at=Pos(0, 0, 0))
    case = case - pocket.room(offset=-0.43, top=4.0)  # a lip all round, corners included
    case = cards.spring_lip(pocket, WALL, cut_depth=13.0, ctx=r).apply_a(case)
    report = verify_pocket(pocket, [("case", case)])
    held = report.data["held"]
    corners = [b for b in held["bands"] if b["kind"] == "corner"]
    assert all(b["reach_max_mm"] == 0.0 for b in corners), corners
    assert all(b["reach_max_mm"] > 0.35 for b in held["bands"] if b["kind"] == "side")
    assert held["bound"]["corner_lip"] is False and held["bound"]["state"] == "passes"
    assert report.problems == [] and "goes on by the spring cuts" in report.message


def test_9k_cuts_let_the_thing_in_only_past_the_part_that_carries_them(tmp_path):
    r = resolver(tmp_path)
    pocket = brick(height=12.0).pocket("hold", ctx=r, name="b")
    case, _ = spring_case(pocket, reach_at_tight(pocket, 0.6), 13.0)
    z = lip_zone(pocket, 2.0)
    cap = side_strip(pocket, "+y", 0.5, z) + side_strip(pocket, "-y", 0.5, z)
    report = verify_pocket(pocket, [("case", case), ("cap", cap)])
    bound = report.data["held"]["bound"]
    assert bound["state"] == "passes" and bound["carrier"] == "case"
    assert "cap" in {entry["part"] for entry in report.data["blocked"]}
    assert_trapped_as_ever(report)


# --- 11b. a split frame's fastening -----------------------------------------------------------


def test_11b_a_split_frame_says_its_fastening_is_not_checked_unless_a_fit_declares_it(tmp_path):
    for declared in (False, True):
        r = resolver(tmp_path)
        pocket = brick().pocket("hold", ctx=r, name="b", removable="frame")
        z = (pocket.depth * pocket.scale + pocket.top_gap, pocket.depth * pocket.scale + 2.0)
        pieces = [side_strip(pocket, side, reach_for(pocket, 0.6), z) for side in ("+x", "-x")]
        env = check_env(framed(pocket, pieces), r, mesh=False, contract=True,
                        only=("contract", "reference_fit"))
        requirements = [{"id": "grip", "kind": "reference_fit", "reference": "brick",
                         "fit_class": "hold", "params": ["lip"], "provenance": "guessed"}]
        if declared:
            requirements.append({"id": "frame_on", "kind": "fit", "card": "screw_boss",
                                 "between": ["frame", "case"], "fit_class": "thread_tap",
                                 "provenance": "guessed"})
        env.contract = parse_contract({"name": "t", "parts": ["case", "frame"],
                                       "requirements": requirements})
        env.param_specs = LIP_SPECS
        results = run_checks(env)
        pocket_row = row(results, "reference_fit", "pocket")
        rows = [r_.to_json() for r_ in results]
        use = parse_use({"kind": "case", "holds": "brick", "needs": ["grips", "removable"]})
        brief = use_brief(use, {"id": "pla-basic", "family": "PLA"}, rows)
        needs = {need["need"]: need for need in brief["needs"]}
        assert needs["removable"] == {"need": "removable", "state": "met_on_guess",
                                      "by": "pocket:b/split_frame"}
        if declared:
            assert pocket_row.data["frame_fastening"] == "declared"
            assert FRAME_NOT_CHECKED not in pocket_row.message
            assert brief["frame_fastening"] is None
        else:
            assert pocket_row.data["frame_fastening"] == "not_checked"
            assert pocket_row.status == "warn"
            assert pocket_row.message.endswith("But: what keeps the frame on is not checked by Hotend.")
            assert brief["frame_fastening"] == "not_checked"
        assert brief["built"] == "split_frame"


# --- 15. the card ------------------------------------------------------------------------------


def test_15_spring_lip_is_the_eighth_card_and_refuses_what_cannot_spring(tmp_path):
    assert len(cards.CARDS) == 8 and cards.CARDS["spring_lip"] is cards.SpringLip
    assert cards.SpringLip.half_b is None
    pocket = brick().pocket("hold", ctx=resolver(tmp_path), name="b")
    lip = cards.spring_lip(pocket, WALL, cut_depth=9.0, ctx=pocket.resolver)
    assert lip.cuts == 4 and lip.cut_width == 1.0
    for material, said in (({"id": "abs", "family": "ABS"},
                            ("spring_lip: ABS has no spring strain Hotend knows; split the frame "
                             "(name it in removable) or print in TPU")),
                           ({"id": "asa", "family": "ASA"}, "spring_lip: ASA has no spring strain"),
                           (TPU, "spring_lip: TPU holds by stretch; leave the cuts out")):
        r = resolver(material=material)
        held = brick().pocket("hold", ctx=r, name="b")
        with pytest.raises(CardError, match="^" + said.replace("(", r"\(").replace(")", r"\)")):
            cards.spring_lip(held, WALL, cut_depth=9.0, ctx=r)
    r = resolver()
    loose = brick().pocket("loose", ctx=r, name="b")
    with pytest.raises(CardError, match='^spring_lip needs a pocket with fit "hold"$'):
        cards.spring_lip(loose, WALL, cut_depth=9.0, ctx=r)
    # A cut deeper than the wall is high is refused.
    r = resolver(tmp_path)
    pocket = brick().pocket("hold", ctx=r, name="b")
    case = open_case(pocket, above=2.0)
    high = case.bounding_box().size.Z
    with pytest.raises(CardError, match=rf"^spring_lip: cut_depth 30 mm is deeper than the wall is "
                                        rf"high \({high:.1f} mm\)$"):
        cards.spring_lip(pocket, WALL, cut_depth=30.0, ctx=r).apply_a(case)
    with pytest.raises(CardError, match="cuts must be a whole number from 2 to 12"):
        cards.spring_lip(pocket, WALL, cut_depth=9.0, cuts=13, ctx=r)
    # The declaration of a pocket names its cuts, and another process reads them back.
    lip = cards.spring_lip(pocket, WALL, cut_depth=9.0, ctx=r)
    lip.apply_a(case)
    declared = r.declarations()["pockets"][0]["spring_lip"]
    assert declared["cuts"] == 4 and len(declared["at"]) == 4
    other = resolver(tmp_path)
    other.references["brick"] = brick()
    other.restore(r.declarations())
    assert other.restore_problems == [] and other.pockets[0].spring_lip["cut_depth"] == 9.0
    lying = resolver(tmp_path)
    lying.references["brick"] = brick()
    bad = r.declarations()
    bad["pockets"][0]["spring_lip"] = {**declared, "cuts": 99}
    lying.restore(bad)
    assert "its spring cuts are malformed" in lying.restore_problems[0]
    assert np.isfinite(lip.strain)
