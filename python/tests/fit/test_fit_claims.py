"""Claims prove their label: a fit counts for a joint only through a card that makes it, the
way in is read like the way out, an old weak proof no longer counts for a card that split
its claim, and a stored version that declares a claim a card no longer has is read with
that claim not checked. Invented shapes and numbers only."""

from __future__ import annotations

import json
from pathlib import Path
from types import SimpleNamespace

import pytest

from hotend_engine.model import load_model
from hotend_engine.use_contract import (
    CHECKED,
    NOT_CHECKED,
    NOT_MET,
    characteristic_state,
    contract_rows,
)
from hotend_fit import contract, kinds

SCRIPT = '''from build123d import *

PARAMS = {{"lip": {{"default": 1.0, "provenance": "measured"}}}}
CONTRACT = {{"name": "c", "parts": ["body", "lid"], "requirements": [
    {{"id": "pegs", "kind": "fit", "card": "peg_hole", "between": ["body", "lid"],
     "fit_class": "snug", "provenance": "measured"}},
    {{"id": "snaps", "kind": "fit", "card": "snap_lid", "between": ["body", "lid"],
     "fit_class": "snug", "provenance": "measured"}},
    {{"id": "room", "kind": "reference_fit", "reference": "block", "fit_class": "slide",
     "provenance": "measured"}}]}}
TEST_PIECES = {{"strip": {{"part": "body", "box": {{"center": [0, 0, 0], "size": [5, 5, 5]}},
                          "tests": ["room"]}}}}
USE = {use}


def build(p, ctx):
    return {{"body": Box(10, 10, 10), "lid": Box(10, 10, 2)}}
'''

PLAIN = {"kind": "other", "characteristics": [
    {"id": "x", "what": "w", "feature": "f", "proof": {"test_piece": "strip"}}]}


def load(tmp_path: Path, use_value: dict):
    path = tmp_path / "model.py"
    path.write_text(SCRIPT.format(use=json.dumps(use_value)), encoding="utf-8")
    return load_model(path)


def met(requirement: str) -> dict:
    return {"id": "contract", "data": {"kind": "requirement", "requirement": requirement,
                                       "met": True, "cards": []}}


def read(model, requirement: str, aspect: str | None, checks: list[dict]):
    item = contract.UseCharacteristic(
        id="x", what="w", feature="f",
        proof=contract.UseProof(requirement=requirement, aspect=aspect))
    reqs = {r.id: r for r in model.contract.requirements}
    return characteristic_state(item, reqs, checks, model.param_specs, model.test_pieces)


def test_a_fit_counts_for_a_joint_only_through_a_card_that_makes_it(tmp_path):
    model = load(tmp_path, PLAIN)
    checks = [met("pegs"), met("snaps")]
    # Pegs in their holes are no lid, however well they fit; the maker reads plain words.
    state, by, step = read(model, "pegs", "lid", checks)
    assert (state, by) == (NOT_CHECKED, None)
    assert step == ("this is the fit of a peg in its hole, not of the lid: prove the lid by "
                    "its own joint or a test piece")
    assert "_" not in step and "aspect" not in step and "pegs" not in step
    assert read(model, "snaps", "lid", checks)[:2] == (CHECKED, "contract:snaps/lid")
    assert read(model, "pegs", "hinge", checks)[0] == CHECKED
    assert read(model, "pegs", "seat", checks)[0] == CHECKED
    assert read(model, "snaps", "hinge", checks)[0] == NOT_CHECKED
    assert read(model, "pegs", "mount", checks)[0] == NOT_CHECKED
    # Not met is not met through the joint too.
    failed = [{"id": "contract", "data": {**met("snaps")["data"], "met": False}}]
    assert read(model, "snaps", "lid", failed)[0] == NOT_MET


def test_a_fit_is_always_between_two_printed_parts(tmp_path):
    use = {**PLAIN, "kind": "other"}
    bad = SCRIPT.replace('"between": ["body", "lid"],\n     "fit_class": "snug", '
                         '"provenance": "measured"}},\n    {{"id": "snaps"',
                         '"between": ["body", "body"],\n     "fit_class": "snug", '
                         '"provenance": "measured"}},\n    {{"id": "snaps"', 1)
    assert bad != SCRIPT
    path = tmp_path / "model.py"
    path.write_text(bad.format(use=json.dumps(use)), encoding="utf-8")
    with pytest.raises(Exception, match="two different parts"):
        load_model(path)


def test_the_way_in_reads_the_path_like_the_way_out(tmp_path):
    model = load(tmp_path, PLAIN)
    pocket = {"kind": "pocket", "reference": "block", "pocket": "p", "fit_class": "slide",
              "provenance": "calibrated", "offsets_provenance": "calibrated",
              "target_provenance": "calibrated"}

    def way_in(clear):
        return read(model, "room", "insertion",
                    [{"id": "reference_fit", "data": {**pocket, "path_clear": clear}}])[0]

    assert way_in(True) == CHECKED
    assert way_in(False) == NOT_MET
    assert read(model, "room", "insertion", [])[0] == NOT_CHECKED
    assert "insertion" in contract.USE_ASPECTS["reference_fit"]


def proof(requirement_kind: str | None = None, **extra):
    if requirement_kind is None:
        return contract.UseProof(**extra), {}
    requirement = SimpleNamespace(kind=requirement_kind, card="peg_hole", fit_class="snug")
    return contract.UseProof(requirement="r", **extra), {"r": requirement}


def takes(kind: str, claim: str, given) -> bool:
    card = kinds.card_for(kind)
    wanted = next(c for c in card.required + card.optional if c.id == claim)
    use_proof, reqs = given
    return any(form.accepts(use_proof, reqs) for form in wanted.proof_forms)


@pytest.mark.parametrize("kind, claim", [
    ("enclosure", "lid_closes"),   # a fit of any joint said nothing of the lid
    ("clip", "grips"),             # a fit of any joint said nothing of the grip
    ("articulated", "moves"),      # a fit that is no hinge says nothing of a joint moving
    ("bracket", "mounts"),         # it mounts to a wall, never to a printed part
    ("holder", "mounts"),
])
def test_an_old_weak_proof_no_longer_counts(kind, claim):
    assert not takes(kind, claim, proof("fit"))


@pytest.mark.parametrize("kind, claim", [
    ("bracket", "mounts"), ("holder", "mounts"), ("enclosure", "mounts_align"),
])
def test_mount_location_can_use_an_exact_bore_but_an_empty_volume_is_insufficient(kind, claim):
    assert takes(kind, claim, proof("through_bore"))
    assert not takes(kind, claim, proof("keepout_box"))


def test_the_split_claims_take_their_own_proofs():
    assert takes("enclosure", "lid_closes", proof("fit", aspect="lid"))
    assert takes("articulated", "moves", proof("fit", aspect="hinge"))
    assert takes("enclosure", "board_goes_in", proof("reference_fit", aspect="insertion"))
    assert not takes("enclosure", "board_goes_in", proof("reference_fit", aspect="room"))
    assert takes("enclosure", "mounts_align", proof(measure="lip"))
    assert not takes("enclosure", "mounts_align", proof("fit"))
    assert takes("stand", "goes_in", proof("reference_fit", aspect="insertion"))
    assert takes("bracket", "mounts", proof(measure="lip"))
    # The claims a card no longer has.
    for kind, claim in (("enclosure", "board_fits"), ("holder", "fits")):
        card = kinds.card_for(kind)
        assert claim not in {c.id for c in card.required + card.optional}
        assert claim in kinds.retired_ids(kind)


def test_a_stand_that_shows_only_room_in_its_slot_leaves_the_way_in_out(tmp_path):
    use = {"kind": "stand", "characteristics": [
        {"id": "seat", "what": "room", "feature": "slot",
         "proof": {"requirement": "room", "aspect": "room"}},
        {"id": "stable", "what": "stands", "feature": "base",
         "proof": {"test_piece": "strip"}}]}
    model = load(tmp_path, use)
    gaps = kinds.missing(model.use, "PETG", {r.id: r for r in model.contract.requirements})
    assert [g["id"] for g in gaps if g["item"] == "characteristic"] == ["goes_in"]


def rows_of(model, checks):
    rows, _ = contract_rows(model.use, "PETG", checks, model.param_specs, model.contract,
                            model.test_pieces)
    return {row["id"]: row for row in rows}


def test_a_stored_enclosure_with_the_old_board_claim_is_read_not_refused(tmp_path):
    old = {"kind": "enclosure", "characteristics": [
        {"id": "board_fits", "what": "The board fits", "feature": "mounts",
         "proof": {"requirement": "room"}},
        {"id": "lid_closes", "what": "The lid closes", "feature": "snaps",
         "proof": {"requirement": "snaps", "aspect": "lid"}},
        {"id": "ports_open", "what": "Ports line up", "feature": "openings",
         "proof": {"test_piece": "strip"}}]}
    model = load(tmp_path, old)
    rows = rows_of(model, [met("room"), met("snaps")])
    # Its old proof reads as met; the claim it was is not checked all the same.
    assert rows["board_fits"]["state"] == NOT_CHECKED
    assert rows["board_fits"]["by"] == "card:enclosure"
    assert rows["board_fits"]["next"].startswith("Hotend now checks this in parts")
    card = kinds.card_for("enclosure")
    questions = {c.id: c.report for c in card.required + card.optional}
    for claim in ("board_room", "board_goes_in", "mounts_align"):
        assert rows[claim]["state"] == NOT_CHECKED, claim
        assert rows[claim]["next"] == questions[claim]
    assert rows["lid_closes"]["state"] == CHECKED
    assert all(row["state"] != "checked" for cid, row in rows.items() if cid != "lid_closes")


def test_a_stored_holder_with_the_old_fit_claim_is_read_not_refused(tmp_path):
    old = {"kind": "holder", "characteristics": [
        {"id": "fits", "what": "The block fits", "feature": "pocket",
         "proof": {"requirement": "room", "aspect": "room"}},
        {"id": "comes_out", "what": "It lifts out", "feature": "open top",
         "proof": {"test_piece": "strip"}}]}
    model = load(tmp_path, old)
    pocket = {"kind": "pocket", "reference": "block", "pocket": "p", "fit_class": "slide",
              "provenance": "calibrated", "offsets_provenance": "calibrated",
              "target_provenance": "calibrated", "clearance_proven": True}
    rows = rows_of(model, [{"id": "reference_fit", "data": pocket}])
    assert rows["fits"]["state"] == NOT_CHECKED
    assert rows["fits"]["next"].startswith("Hotend now checks this in parts")
    assert rows["room"]["state"] == NOT_CHECKED and rows["room"]["next"].endswith("?")
    assert rows["goes_in"]["state"] == NOT_CHECKED and rows["goes_in"]["next"].endswith("?")


def test_the_card_text_teaches_the_split_to_the_assistant():
    text = kinds.card_text(kinds.card_for("enclosure"))
    for words in ("board_room", "board_goes_in", "mounts_align", "plug_reaches",
                  "aspect insertion", ("aspect lid: a snap_lid, screw_boss, snap_hook or "
                  "standoff fit")):
        assert words in text, words
    assert "board_fits" not in text
    moves = kinds.card_text(kinds.card_for("articulated"))
    assert "aspect hinge: a peg_hole fit" in moves


def test_a_stored_bare_fit_reads_as_the_joint_the_claim_names(tmp_path):
    from hotend_engine.errors import ModelError
    from hotend_engine.model import check_use_required

    def stored(fit: str) -> dict:
        return {"kind": "enclosure", "characteristics": [
            {"id": "lid_closes", "what": "The lid closes", "feature": "lid",
             "proof": {"requirement": fit}}]}

    model = load(tmp_path, stored("snaps"))
    rows = rows_of(model, [met("snaps")])
    assert rows["lid_closes"]["state"] == CHECKED
    assert rows["lid_closes"]["proof"]["aspect"] == "lid"
    model = load(tmp_path, stored("pegs"))
    rows = rows_of(model, [met("pegs")])
    assert rows["lid_closes"]["state"] == NOT_CHECKED
    assert rows["lid_closes"]["next"].startswith("this is the fit of a peg in its hole, not of")
    # A write by the assistant must name the joint.
    with pytest.raises(ModelError, match="lid_closes"):
        check_use_required(load(tmp_path, stored("snaps")), "PETG")
