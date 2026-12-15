"""The use contract (`USE` with characteristics and caveats): its shape, its ties within the
script, the state of each characteristic read from its proof alone, the card rule, and a
thing declared from sizes of PARAMS. Invented shapes and numbers only."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest
from fit_helpers import context
from pydantic import ValidationError

from hotend_engine.errors import ModelError
from hotend_engine.model import (
    REQUIRE_USE_TEXT,
    check_use_parts,
    check_use_required,
    load_model,
)
from hotend_engine.use_contract import (
    CHECKED,
    NOT_CHECKED,
    NOT_DECLARED,
    NOT_MET,
    ON_GUESS,
    QUESTION,
    characteristic_state,
    contract_rows,
    open_lines,
)
from hotend_fit import contract, fit, kinds
from hotend_fit.components import ComponentError
from hotend_fit.components.declared import declare_thing

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

CHAR = {"id": "holds", "what": "Keeps the block in", "feature": "lip all round",
        "proof": {"requirement": "grip", "aspect": "hold"}}


def use(**extra) -> contract.UseBrief:
    return contract.parse_use({"kind": "holder", "characteristics": [CHAR], **extra})


# ---- shape --------------------------------------------------------------------------------

@pytest.mark.parametrize("proof", [
    {}, {"requirement": "a", "test_piece": "b"}, {"aspect": "hold"},
    {"measure": "w", "aspect": "room"}, {"cannot_check": "two\nlines"},
])
def test_a_proof_is_exactly_one_tie(proof):
    with pytest.raises(ValidationError):
        use(characteristics=[{**CHAR, "proof": proof}])


@pytest.mark.parametrize("caveat", [
    {"id": "c", "what": "x"}, {"id": "c", "what": "x", "handled_by": "holds", "accepted": "y"},
])
def test_a_caveat_is_answered_once(caveat):
    with pytest.raises(ValidationError):
        use(caveats=[caveat])


def test_ids_are_unique_and_long_lines_are_kept_to_be_cut():
    with pytest.raises(ValidationError):
        use(characteristics=[CHAR, CHAR])
    long = use(characteristics=[{**CHAR, "what": "w" * 500}])
    assert long.characteristics[0].what == "w" * 500 and long.is_contract
    assert not contract.parse_use({"kind": "stand", "needs": ["carries"]}).is_contract


# ---- ties within the script ---------------------------------------------------------------

SCRIPT = '''from build123d import *

PARAMS = {{
    "lip": {{"default": 1.0, "provenance": "guessed"}},
    "wall": {{"default": 2.0, "provenance": "style"}},
    "tab": {{"default": 5.0, "provenance": "standard"}},
}}
CONTRACT = {{"name": "c", "parts": ["body"], "requirements": [
    {{"id": "grip", "kind": "reference_fit", "reference": "block", "fit_class": "hold",
     "params": ["lip"], "provenance": "guessed"}},
    {{"id": "room", "kind": "reference_fit", "reference": "block", "fit_class": "slide",
     "provenance": "guessed"}},
    {{"id": "tall", "kind": "dimension", "part": "body", "name": "height", "value": 10,
     "tolerance": 1, "provenance": "guessed"}}]}}
TEST_PIECES = {{"strip": {{"part": "body", "box": {{"center": [0, 0, 0], "size": [5, 5, 5]}},
                          "tests": ["grip"]}}}}
USE = {use}


def build(p, ctx):
    return {{"body": Box(10, 10, 10)}}
'''


def load(tmp_path: Path, use_value: dict):
    path = tmp_path / "model.py"
    path.write_text(SCRIPT.format(use=json.dumps(use_value)), encoding="utf-8")
    return load_model(path)


def refused(tmp_path, use_value) -> str:
    with pytest.raises(ModelError) as caught:
        load(tmp_path, use_value)
    assert caught.value.type == "UseError"
    return caught.value.message


def with_proof(proof, **item) -> dict:
    return {"kind": "holder", "characteristics": [{**CHAR, **item, "proof": proof}]}


@pytest.mark.parametrize("proof, said", [
    ({"requirement": "nope"},
     "USE characteristic holds: proof requirement nope is not a requirement of CONTRACT"),
    ({"requirement": "tall"},
     ("USE characteristic holds: requirement tall is of kind dimension, which nothing "
     "measures; prove it by a check, a test piece or a measurement")),
    ({"requirement": "room", "aspect": "hold"},
     ("USE characteristic holds: aspect hold reads a requirement with fit_class hold; room "
     "has slide")),
    ({"test_piece": "nope"},
     "USE characteristic holds: proof test_piece nope is not a piece of TEST_PIECES"),
    ({"measure": "nope"},
     "USE characteristic holds: proof measure nope is not a parameter of PARAMS"),
    ({"measure": "wall"},
     ("USE characteristic holds: parameter wall is a style choice; a measurement proves only "
     "a guessed, web or measured size")),
    ({"measure": "tab"},
     ("USE characteristic holds: parameter tab is standard, which a measurement by the maker "
     "does not settle; a measurement proves only a guessed, web or measured size")),
])
def test_every_tie_must_resolve(tmp_path, proof, said):
    assert refused(tmp_path, with_proof(proof)) == said


def test_caveats_parts_and_needs_are_tied_too(tmp_path):
    assert refused(tmp_path, {**with_proof({"requirement": "grip"}),
                              "caveats": [{"id": "c", "what": "x", "handled_by": "other"}]}) == (
        "USE caveat c: handled_by other is not a characteristic of this USE")
    assert refused(tmp_path, {**with_proof({"requirement": "grip"}), "needs": ["grips"]}) == (
        "USE lists both needs and characteristics; write characteristics only")
    model = load(tmp_path, with_proof({"requirement": "grip"}, part="lid"))
    with pytest.raises(ModelError) as caught:
        check_use_parts(model, ["body"])
    assert caught.value.message == ("USE characteristic holds: part lid is not a part build "
                                    "returns")
    check_use_parts(load(tmp_path, with_proof({"requirement": "grip"}, part="body")), ["body"])


def test_a_write_by_the_assistant_needs_a_characteristic(tmp_path):
    for value in ({"kind": "holder", "needs": ["grips"]}, {"kind": "holder"}):
        with pytest.raises(ModelError) as caught:
            check_use_required(load(tmp_path, value), "PLA")
        assert caught.value.message == REQUIRE_USE_TEXT
    check_use_required(load(tmp_path, with_proof({"requirement": "grip", "aspect": "hold"})),
                       "PLA")


# ---- the card rule ------------------------------------------------------------------------

CARD = {
    "schema": 1, "kind": "holder", "what": "Holds one invented block.",
    "required": [
        {"id": "holds", "what": "Keeps the block in",
         "proof_forms": [{"requirement": "reference_fit", "fit_class": "hold",
                          "aspect": "hold"}], "report": "Did it stay in?"},
        {"id": "comes_out", "what": "Lets the block out by hand",
         "proof_forms": [{"requirement": "reference_fit", "aspect": "way_out"},
                         {"test_piece": True}], "report": "Did it come out?"}],
    "optional": [{"id": "drop", "what": "Takes a knock", "cannot_check_allowed": True,
                  "report": "Did it take the knock?"}],
    "caveats": [{"id": "short_lip", "what": "A short lip lets go", "families": "all"},
                {"id": "stiff", "what": "Stiff plastic does not stretch",
                 "families": ["PLA"]}],
    "review": {"views": ["front", "iso"], "look_for": ["the lip on every side"]},
}


@pytest.fixture(autouse=True)
def no_shipped_cards(monkeypatch):
    """These tests read the rules on invented kinds: no shipped card takes part unless a test
    asks for the invented one (`card`)."""
    monkeypatch.setattr(kinds, "cards", dict)


@pytest.fixture
def card(monkeypatch, no_shipped_cards):
    parsed = kinds.parse_card(CARD, "holder")
    monkeypatch.setattr(kinds, "cards", lambda: {"holder": parsed})
    return parsed


def test_the_card_rule_names_what_is_left_out(tmp_path, card):
    model = load(tmp_path, with_proof({"requirement": "room"}))
    with pytest.raises(ModelError) as caught:
        check_use_required(model, "PLA")
    assert caught.value.message == (
        "USE of kind holder leaves out what its card requires: characteristic holds (Keeps "
        "the block in) is proven in a way the card does not take; prove it by a "
        "reference_fit requirement with fit_class hold (aspect hold); characteristic comes_out (Lets the block out by hand) proven by a "
        "reference_fit requirement (aspect way_out) or a test piece; caveat short_lip (A "
        "short lip lets go) answered by handled_by or accepted; caveat stiff (Stiff plastic "
        "does not stretch) answered by handled_by or accepted. Read the card: read_docs "
        "\"kind holder\"")
    whole = {"kind": "holder", "characteristics": [
        {**CHAR, "proof": {"requirement": "grip", "aspect": "hold"}},
        {"id": "comes_out", "what": "out", "feature": "open top",
         "proof": {"test_piece": "strip"}}],
        "caveats": [{"id": "short_lip", "what": "x", "handled_by": "holds"}]}
    check_use_required(load(tmp_path, whole), "TPU")   # stiff is a PLA caveat
    with pytest.raises(ModelError):
        check_use_required(load(tmp_path, whole), "PLA")


def test_on_other_builds_what_is_left_out_is_a_row_of_its_own(tmp_path, card):
    model = load(tmp_path, with_proof({"requirement": "room"}))
    rows, caveats = contract_rows(model.use, "PLA", [], model.param_specs, model.contract,
                                  model.test_pieces)
    # holds is declared with a proof the card does not take: its own row says so, once.
    assert [(row["id"], row["state"]) for row in rows] == [
        ("holds", NOT_DECLARED), ("comes_out", NOT_DECLARED)]
    assert rows[0]["by"] == "card:holder" and rows[0]["what"] == "Keeps the block in"
    assert rows[0]["next"].endswith(": the card does not take this proof")
    assert [(c["id"], c["answer"]) for c in caveats] == [
        ("short_lip", NOT_DECLARED), ("stiff", NOT_DECLARED)]
    assert open_lines({"characteristics": rows})[0] == "holds not declared (card:holder)"


def test_a_broken_card_is_refused():
    with pytest.raises(kinds.CardError):
        kinds.parse_card({**CARD, "kind": "stand"}, "holder")
    with pytest.raises(kinds.CardError):
        kinds.parse_card({**CARD, "required": [{**CARD["required"][0], "proof_forms": [
            {"requirement": "standoff", "aspect": "hold"}]}]}, "holder")
    assert kinds.parse_card(CARD, "holder").required[0].id == "holds"


# ---- states -------------------------------------------------------------------------------

def requirements(tmp_path):
    model = load(tmp_path, with_proof({"requirement": "grip"}))
    return model, {r.id: r for r in model.contract.requirements}


def row(check, **data):
    return {"id": check, "data": data}


def state(model, reqs, proof, checks, specs=None):
    item = contract.UseCharacteristic(id="x", what="w", feature="f", proof=proof)
    return characteristic_state(item, reqs, checks, specs or model.param_specs,
                                model.test_pieces)


def test_a_requirement_is_checked_only_when_nothing_under_it_is_a_guess(tmp_path):
    model, reqs = requirements(tmp_path)
    firm = {"lip": {"provenance": "measured"}}
    room = row("contract", kind="requirement", requirement="room", met=True,
               pockets=[{"clearance_provenance": "calibrated"}])
    proof = contract.UseProof(requirement="room")
    # The requirement itself is tagged guessed.
    assert state(model, reqs, proof, [room])[0] == ON_GUESS
    firm_reqs = {**reqs, "room": reqs["room"].model_copy(update={"provenance": "measured"})}
    assert state(model, firm_reqs, proof, [room], firm) == (CHECKED, "contract:room", None)
    assumed = row("contract", kind="requirement", requirement="room", met=True,
                  pockets=[{"clearance_provenance": "guessed"}])
    assert state(model, firm_reqs, proof, [assumed], firm)[0] == ON_GUESS
    asked = row("contract", kind="requirement", requirement="room", met=True,
                question={"text": "q"}, pockets=[])
    assert state(model, firm_reqs, proof, [asked], firm)[0] == ON_GUESS
    assert state(model, reqs, proof, [])[0] == NOT_CHECKED
    no = row("contract", kind="requirement", requirement="room", met=False)
    assert state(model, reqs, proof, [no])[:2] == (NOT_MET, "contract:room")
    open_ = row("contract", kind="requirement", requirement="room", met=None)
    assert state(model, reqs, proof, [open_])[0] == QUESTION


def test_an_on_guess_row_says_the_test_piece_then_the_sizes_then_the_gauge(tmp_path):
    model, reqs = requirements(tmp_path)
    grip = row("contract", kind="requirement", requirement="grip", met=True,
               hold={"verdict": "held"}, pockets=[{"clearance_provenance": "calibrated"}])
    proof = contract.UseProof(requirement="grip", aspect="hold")
    assert state(model, reqs, proof, [grip]) == (ON_GUESS, "contract:grip/hold",
                                                 "print test piece strip")
    model.test_pieces = None
    assert state(model, reqs, proof, [grip])[2] == "measure lip"
    firm = {"lip": {"provenance": "measured"}}
    assert state(model, reqs, proof, [grip], firm)[2] == "print the fit gauge"


def test_each_aspect_reads_only_its_own_rows(tmp_path):
    model, reqs = requirements(tmp_path)
    firm = {"lip": {"provenance": "measured"}}
    firm_reqs = {**reqs, "room": reqs["room"].model_copy(update={"provenance": "measured"})}
    pocket = {"kind": "pocket", "reference": "block", "pocket": "p", "fit_class": "slide",
              "provenance": "calibrated", "offsets_provenance": "calibrated",
              "target_provenance": "calibrated"}

    def read(aspect, *checks):
        return state(model, firm_reqs, contract.UseProof(requirement="room", aspect=aspect),
                     list(checks), firm)[0]

    assert read("way_out", row("reference_fit", **pocket, path_clear=True)) == CHECKED
    assert read("way_out", row("reference_fit", **pocket, path_clear=False)) == NOT_MET
    assert read("way_out") == NOT_CHECKED
    # A pocket of another class is not this requirement's.
    assert read("way_out", row("reference_fit", **{**pocket, "fit_class": "hold"},
                               path_clear=True)) == NOT_CHECKED
    assert read("room", row("reference_fit", **pocket, clearance_proven=True)) == CHECKED
    assert read("room", row("reference_fit", **pocket, clearance_proven=False)) == NOT_MET
    keep = {"kind": "component", "component": "block", "placed": True, "pocket": "p",
            "keep_outs_examined": 2, "keep_outs_not_handled": []}
    base = row("reference_fit", **pocket, path_clear=True)
    assert read("keep_outs", base, row("reference_fit", **keep, collisions=[],
                                       keep_outs_covered=[])) == CHECKED
    assert read("keep_outs", base, row("reference_fit", **keep, collisions=[],
                                       keep_outs_covered=[{"feature": "x"}])) == NOT_MET
    # Nothing to read when the reference is no component.
    assert read("keep_outs", base) == NOT_CHECKED


def test_test_pieces_measurements_and_cannot_check(tmp_path):
    model, reqs = requirements(tmp_path)
    assert state(model, reqs, contract.UseProof(test_piece="strip"), [])[0] == "to_test"
    assert state(model, reqs, contract.UseProof(measure="lip"), [])[:2] == (
        "to_measure", "measure:lip")
    assert state(model, reqs, contract.UseProof(measure="lip"), [],
                 {"lip": {"provenance": "measured"}})[0] == "measured"
    assert state(model, reqs, contract.UseProof(cannot_check="a drop"), [])[0] == "cannot_check"


def test_no_state_word_claims_success():
    from hotend_engine import use_contract

    claims = {"met", "holds", "fits", "passes", "pass", "passed"}
    for word in use_contract.STATES:
        if word != "not_met":
            assert not claims & set(word.split("_")), word


# ---- declared things ----------------------------------------------------------------------

SPECS = {"bw": {"default": 60.0, "provenance": "measured", "unit": "mm"},
         "bh": {"default": 30.0, "provenance": "guessed", "unit": "mm"},
         "bd": {"default": 8.0, "provenance": "web", "source": "r3", "unit": "mm"},
         "br": {"default": 4.0, "provenance": "guessed", "unit": "mm"},
         "be": {"default": 1.5, "provenance": "measured", "unit": "mm"},
         "load": {"default": 130.5, "provenance": "measured", "unit": "g"},
         "look": {"default": 2.0, "provenance": "style", "unit": "mm"}}


def resolver():
    made = fit.resolver_for(context())
    made.set_params({name: spec["default"] for name, spec in SPECS.items()}, SPECS)
    return made


def test_a_thing_takes_its_sizes_and_their_standing_from_params():
    r = resolver()
    block = declare_thing(r, "block", width="bw", height="bh", depth="bd", corner_radius="br",
                          edge_radius="be")
    assert block.size == (60.0, 30.0, 8.0) and block.origin == "declared"
    assert [block.standing(s) for s in ("width", "height", "depth", "edge_radius")] == [
        "measured", "guessed", "web", "measured"]
    assert block.provenance == "guessed" and block.questions() == []
    unverified = {d.path for d in block.unverified()}
    assert unverified == {"envelope.height", "envelope.depth", "envelope.corner_profile"}
    assert len(block.edge_section()) > 2 and r.references["block"] is block.reference
    assert declare_thing(r, "block", width="bw", height="bh", depth="bd",
                         corner_radius="br", edge_radius="be") is block


def test_an_edge_not_given_is_unknown_and_asked_for():
    block = declare_thing(resolver(), "block", width="bw", height="bh", depth="bd")
    assert not block.edge_known and block.standing("edge_radius") == "unknown"
    assert block.edge_section() == [(0.0, 0.0), (0.0, 8.0)]
    assert block.questions()[0]["requirement"] == "block_edge"
    assert "optional edge radius" in block.questions()[0]["text"]
    assert "envelope.edge_radius" in {d.path for d in block.unverified()}
    assert block.reference.source["edge"] == {"radius": None, "standing": "unknown"}


@pytest.mark.parametrize("sizes, said", [
    ({"width": 60}, "not a number"),
    ({"width": "nope"}, "is not a parameter of PARAMS"),
    ({"width": "look"}, "a style value"),
    ({"width": "load"}, "which is not in mm"),
    ({"corner_radius": "load"}, "which is not in mm"),
    ({"corner_radius": "bw"}, "corner_radius is 60 mm"),
    ({"edge_radius": "bw"}, "edge_radius is 60 mm"),
])
def test_a_thing_refuses_numbers_unknown_names_style_and_out_of_bounds(sizes, said):
    given = {"width": "bw", "height": "bh", "depth": "bd", **sizes}
    with pytest.raises(ComponentError, match=said):
        declare_thing(resolver(), "block", **given)


def test_the_check_rebuilds_a_thing_from_its_own_parameters():
    r = resolver()
    declare_thing(r, "block", width="bw", height="bh", depth="bd", corner_radius="br")
    declared = r.declarations()
    assert declared["things"] == [{"name": "block", "label": "block", "kind": "thing",
                                   "sizes": {"width": "bw", "height": "bh", "depth": "bd",
                                             "corner_radius": "br", "edge_radius": None}}]
    assert "components" not in declared
    again = resolver()
    again.restore(declared)
    assert again.restore_problems == [] and again.components["block"].size == (60, 30, 8)
    # The check's own values decide: a value out of bounds there is not rebuilt.
    other = fit.resolver_for(context())
    other.set_params({**{n: s["default"] for n, s in SPECS.items()}, "bw": 900.0}, SPECS)
    other.restore(declared)
    assert "width is 900 mm" in other.restore_problems[0]
    broken = resolver()
    broken.restore({**declared, "things": [{"name": "block", "sizes": {}}]})
    assert broken.restore_problems


# ---- the readers, row by row ---------------------------------------------------------------

POCKET = {"kind": "pocket", "reference": "block", "pocket": "p", "fit_class": "slide",
          "provenance": "calibrated", "offsets_provenance": "calibrated",
          "target_provenance": "calibrated"}
FIRM = {"lip": {"provenance": "measured"}}


def firm_room(tmp_path):
    model, reqs = requirements(tmp_path)
    return model, {**reqs, "room": reqs["room"].model_copy(update={"provenance": "measured"})}


def test_keep_outs_not_examined_is_not_checked_and_one_waiting_is_a_question(tmp_path):
    model, reqs = firm_room(tmp_path)
    proof = contract.UseProof(requirement="room", aspect="keep_outs")
    base = row("reference_fit", **POCKET, path_clear=True)
    keep = {"kind": "component", "component": "block", "placed": True, "pocket": "p",
            "collisions": [], "keep_outs_covered": [], "keep_outs_not_handled": []}
    # No feature with a keep-out was examined: nothing was checked, and running the checks
    # again would not settle it.
    assert state(model, reqs, proof, [base, row("reference_fit", **keep,
                                                keep_outs_examined=0)], FIRM) == (
        NOT_CHECKED, None, ("nothing with a keep-out was examined: the thing declares no "
        "opening targets; prove it with a test piece or a measurement"))
    # A thing with no keep-out at all that collides with a part: not met all the same.
    bump = row("reference_fit", **{**keep, "collisions": [{"feature": "body", "volume": 1.0}]},
               keep_outs_examined=0)
    assert state(model, reqs, proof, [base, bump], FIRM)[0] == NOT_MET
    # A covered keep-out of a feature the model never asked for waits for a decision.
    waiting = row("reference_fit", **{**keep, "keep_outs_not_handled": [
        {"feature": "side_button", "part": "body", "volume": 2.0},
        {"feature": "camera", "part": "body", "volume": 1.0}]}, keep_outs_examined=3)
    assert state(model, reqs, proof, [base, waiting], FIRM) == (
        QUESTION, "contract:room/keep_outs",
        "open the keep-outs of camera, side_button or decide that they may be covered")
    # A collision, or a keep-out the model asked for that is covered: not met.
    hit = row("reference_fit", **{**keep, "collisions": [{"feature": "x", "volume": 1.0}]},
              keep_outs_examined=1)
    covered = row("reference_fit", **{**keep, "keep_outs_covered": [{"feature": "x"}]},
                  keep_outs_examined=1)
    for checks in ([base, hit], [base, covered], [base, hit, waiting]):
        assert state(model, reqs, proof, checks, FIRM)[0] == NOT_MET
    clear = row("reference_fit", **keep, keep_outs_examined=1)
    assert state(model, reqs, proof, [base, clear], FIRM)[0] == CHECKED


def test_the_way_out_of_a_held_pocket_follows_its_way(tmp_path):
    model, reqs = firm_room(tmp_path)
    proof = contract.UseProof(requirement="room", aspect="way_out")

    def read(**data):
        return state(model, reqs, proof, [row("reference_fit", **POCKET, **data)], FIRM)

    # Stretch and spring cuts by their bend at the tightest gap.
    assert read(held={"way": "stretch", "bound": {"ok": True}})[0] == CHECKED
    assert read(held={"way": "spring_cuts", "bound": {"ok": False}})[0] == NOT_MET
    assert read(held={"way": "stretch", "bound": {"state": "not_decided"}})[0] == QUESTION
    assert read(held={"way": "stretch", "bound": {}})[0] == NOT_CHECKED
    # An unknown way does not let the thing out.
    assert read(held={"way": "press"}, path_clear=True)[0] == NOT_MET
    assert read(held={"way": None}, path_clear=True)[0] == NOT_MET
    # A split frame: met on a guess, as the old reading had it, unless the path is blocked.
    for clear in (True, None):
        assert read(held={"way": "split_frame"}, path_clear=clear,
                    frame_fastening="not_checked")[0] == ON_GUESS
    assert read(held={"way": "split_frame"}, path_clear=False,
                frame_fastening="declared")[0] == NOT_MET
    # A pocket that is not held goes by its path; an unread path is not checked.
    assert read(path_clear=True)[0] == CHECKED
    assert read(path_clear=None)[0] == NOT_CHECKED


def test_a_split_frame_says_what_its_row_carries():
    from hotend_engine.use_contract import _way_out

    req = type("R", (), {"reference": "block", "fit_class": "slide"})()
    for fastening, clear, words in (
            ("declared", True, ("split frame: the thing goes in once the frame is off; what "
             "keeps the frame on is declared, not checked by Hotend")),
            ("not_checked", None, ("split frame: the thing goes in once the frame is off (its "
             "path out is not read); what keeps the frame on is not checked"))):
        answer = _way_out([row("reference_fit", **POCKET, held={"way": "split_frame"},
                               path_clear=clear, frame_fastening=fastening)], req)
        assert answer.met is True and answer.guesses == (words,)


def test_a_size_of_the_reference_that_is_not_verified_is_a_guess(tmp_path):
    model, reqs = firm_room(tmp_path)
    bare = {**reqs, "room": reqs["room"].model_copy(update={"params": []})}
    specs = {**FIRM, "bw": {"provenance": "guessed", "label": "Block width"}}
    proof = contract.UseProof(requirement="room", aspect="room")
    pocket = {**POCKET, "clearance_proven": True}
    assert state(model, bare, proof, [row("reference_fit", **pocket, body_unverified=[])],
                 specs)[0] == CHECKED
    assert state(model, bare, proof, [row("reference_fit", **pocket,
                                          body_unverified=["bw"])], specs) == (
        ON_GUESS, "contract:room/room", "measure Block width")
    # A size with no parameter (an edge not given) is named by its place on the reference.
    # A size with no parameter (an edge not given) is named by its place on the reference,
    # for an aspect that reads the edge; the room does not.
    assert state(model, bare, proof, [row("reference_fit", **pocket,
                                          body_unverified=["bw", "edge_radius"])], specs)[2] == (
        "measure Block width")
    hold = contract.UseProof(requirement="room", aspect="way_out")
    assert state(model, bare, hold, [row("reference_fit", **pocket, path_clear=True,
                                         body_unverified=["edge_radius"])], specs) == (
        ON_GUESS, "contract:room/way_out", "measure the edge rounding of block")
    # A size name from a component file stays as it is.
    assert state(model, bare, proof, [row("reference_fit", **pocket,
                                          body_unverified=["depth"])], specs)[2] == (
        "measure the depth of block")


def test_the_hold_margin_counts_for_a_hold_and_no_aspect_only(tmp_path):
    model, reqs = requirements(tmp_path)
    firm = {**reqs, "grip": reqs["grip"].model_copy(update={"provenance": "measured"})}
    pocket = {**POCKET, "fit_class": "hold", "clearance_proven": True}
    keep = {"kind": "component", "component": "block", "placed": True, "pocket": "p",
            "collisions": [], "keep_outs_covered": [], "keep_outs_not_handled": [],
            "keep_outs_examined": 1}
    checks = [row("reference_fit", **pocket), row("reference_fit", **keep)]
    for aspect, expected in (("keep_outs", CHECKED), ("room", CHECKED)):
        proof = contract.UseProof(requirement="grip", aspect=aspect)
        assert state(model, firm, proof, checks, FIRM)[0] == expected, aspect
    grip = row("contract", kind="requirement", requirement="grip", met=True,
               pockets=[{"clearance_provenance": "calibrated"}])
    assert state(model, firm, contract.UseProof(requirement="grip"), [grip],
                 FIRM)[0] == ON_GUESS


def test_the_fit_calibration_counts_for_every_aspect_but_keep_outs(tmp_path):
    model, reqs = firm_room(tmp_path)
    assumed = {**POCKET, "provenance": "guessed", "clearance_proven": True}
    keep = {"kind": "component", "component": "block", "placed": True, "pocket": "p",
            "collisions": [], "keep_outs_covered": [], "keep_outs_not_handled": [],
            "keep_outs_examined": 1, "provenance": "guessed"}
    checks = [row("reference_fit", **assumed), row("reference_fit", **keep)]

    def read(aspect):
        return state(model, reqs, contract.UseProof(requirement="room", aspect=aspect),
                     checks, FIRM)[0]

    assert read("keep_outs") == CHECKED
    assert read("room") == ON_GUESS


def test_an_optional_characteristic_takes_only_a_proof_the_card_takes(tmp_path, card):
    whole = {"kind": "holder", "characteristics": [
        {**CHAR, "proof": {"requirement": "grip", "aspect": "hold"}},
        {"id": "comes_out", "what": "out", "feature": "open top",
         "proof": {"test_piece": "strip"}},
        {"id": "drop", "what": "Takes a knock", "feature": "walls",
         "proof": {"measure": "lip"}}],
        "caveats": [{"id": "short_lip", "what": "x", "handled_by": "holds"}]}
    model = load(tmp_path, whole)
    with pytest.raises(ModelError) as caught:
        check_use_required(model, "TPU")
    assert caught.value.message == (
        "USE of kind holder leaves out what its card requires: characteristic drop (Takes a "
        "knock) is proven in a way the card does not take; prove it by cannot_check with why. "
        "Read the card: read_docs \"kind holder\"")
    rows, _ = contract_rows(model.use, "TPU", [], model.param_specs, model.contract,
                            model.test_pieces)
    drop = next(r for r in rows if r["id"] == "drop")
    assert drop["state"] == NOT_DECLARED and drop["by"] == "card:holder"
    assert drop["next"] == "prove it by cannot_check with why: the card does not take this proof"
    assert [r["id"] for r in rows] == ["holds", "comes_out", "drop"]
    # Left out, an optional characteristic is no gap.
    whole["characteristics"] = whole["characteristics"][:2]
    check_use_required(load(tmp_path, whole), "TPU")


def test_a_cannot_check_proof_carries_its_why(tmp_path):
    model = load(tmp_path, with_proof({"cannot_check": "w" * 400}))
    rows, _ = contract_rows(model.use, "PLA", [], model.param_specs, model.contract,
                            model.test_pieces)
    proof = rows[0]["proof"]
    assert proof["kind"] == "cannot_check" and proof["ref"] is None
    assert proof["why_cut"] is True and 0 < len(proof["why"]) < 400
    model = load(tmp_path, with_proof({"requirement": "grip", "aspect": "hold"}))
    rows, _ = contract_rows(model.use, "PLA", [], model.param_specs, model.contract,
                            model.test_pieces)
    assert rows[0]["proof"]["why"] is None and rows[0]["proof"]["why_cut"] is False


def test_twelve_caveats_are_taken_and_a_thirteenth_refused():
    caveats = [{"id": f"c{i}", "what": "w", "accepted": "fine"} for i in range(12)]
    assert len(use(caveats=caveats).caveats) == 12
    with pytest.raises(ValidationError):
        use(caveats=[*caveats, {"id": "c12", "what": "w", "accepted": "fine"}])


def test_caveats_without_a_characteristic_get_the_plain_error(tmp_path, card):
    value = {"kind": "holder", "caveats": [{"id": "short_lip", "what": "x", "accepted": "ok"}]}
    with pytest.raises(ModelError) as caught:
        check_use_required(load(tmp_path, value), "PLA")
    assert caught.value.message == REQUIRE_USE_TEXT
