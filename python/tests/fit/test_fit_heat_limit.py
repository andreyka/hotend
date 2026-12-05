"""The heat limit: the material's figure and the place of use's peak, both guesses with their
reason; TPU, a filled filament and an unknown family without a number; the requirement's
shape; its state in the use contract read from its own row; an assumed place said as an
assumption; and the optional characteristic takes_heat on six cards. Invented rows only."""

from __future__ import annotations

import typing

import pytest
from pydantic import ValidationError

from hotend_engine import docs
from hotend_engine.use_contract import (
    CANNOT_CHECK,
    NOT_MET,
    ON_GUESS,
    characteristic_state,
    contract_rows,
)
from hotend_fit import contract, kinds
from hotend_fit.materials import HEAT_FILLED, HEAT_UNKNOWN, PLACES, heat_limit

HEAT = {"id": "heat", "kind": "heat_limit", "place": "indoors", "place_from": "assumed",
        "provenance": "guessed"}
TAKES = {"id": "takes_heat", "what": "Keeps its shape where it is used", "feature": "body",
         "proof": {"requirement": "heat"}}


def _contract(**change):
    return contract.parse_contract({"name": "stand", "parts": ["stand"],
                                    "requirements": [{**HEAT, **change}]})


def _row(met, **heat):
    return {"id": "contract", "status": "pass", "data": {
        "kind": "requirement", "requirement": "heat", "requirement_kind": "heat_limit",
        "met": met, "heat": heat}}


FIGURES = {"family": "PLA", "limit_c": 50, "limit_source": None, "place": "indoors",
           "place_words": "indoors", "place_peak_c": 30, "place_from": "assumed"}


def test_each_family_has_a_guessed_figure_with_its_reason_or_none():
    pla = heat_limit("pla-basic", "PLA")
    assert pla.limit_c == 50 and pla.provenance == "guessed" and pla.source is None
    assert "glass transition" in pla.why
    assert [heat_limit(f"{f.lower()}-x", f).limit_c for f in ("PETG", "ABS", "ASA")] == [
        70, 90, 90]
    assert heat_limit("tpu-95a", "TPU").startswith("TPU is soft at room temperature")
    assert heat_limit("pla-cf", "PLA") == HEAT_FILLED
    assert heat_limit("nylon", "PA") == HEAT_UNKNOWN
    assert heat_limit(None, "") == HEAT_UNKNOWN
    # Every place of use has its peak and its reason, and the requirement names them all.
    assert set(PLACES) == set(typing.get_args(contract.HeatPlace))
    assert all(place.peak_c > 0 and place.why and place.provenance == "guessed"
               for place in PLACES.values())


def test_the_requirement_names_a_place_and_where_it_came_from():
    req = _contract().requirements[0]
    assert req.kind == "heat_limit" and req.place == "indoors" and req.place_from == "assumed"
    for bad in ({"place": "oven"}, {"place_from": "maybe"}):
        with pytest.raises(ValidationError):
            _contract(**bad)
    with pytest.raises(ValidationError):
        contract.parse_contract({"name": "s", "parts": ["s"], "requirements": [
            {k: v for k, v in HEAT.items() if k != "place_from"}]})
    # Its guesses are said in its own row, never asked as a size to measure.
    assert contract.open_questions(_contract(), {}) == []


def test_the_state_is_read_from_the_heat_row_alone():
    reqs = {"heat": _contract().requirements[0]}
    item = contract.parse_use({"kind": "stand", "characteristics": [TAKES]}).characteristics[0]

    def state(rows):
        return characteristic_state(item, reqs, rows, {}, None)

    # Met, on an assumed place: on a guess, and the maker is asked where it is used.
    assert state([_row(True, **FIGURES)]) == (
        ON_GUESS, "contract:heat", "tell the maker that indoors is assumed; they can name another place")
    # Met where the request said it: still on the guessed figures.
    said = {**FIGURES, "place_from": "said"}
    assert state([_row(True, **said)]) == (
        ON_GUESS, "contract:heat", "a print used there settles it")
    # Not met: another material, or the real place.
    assert state([_row(False, **said)]) == (
        NOT_MET, "contract:heat",
        "choose a material that takes the heat indoors, or say where it is really used")
    # No number for the material: cannot be checked, with the reason.
    assert state([_row(None, cannot="TPU is soft")]) == (
        CANNOT_CHECK, "contract:heat", "TPU is soft")
    assert state([])[0] == "not_checked"


def test_an_assumed_place_is_an_assumption_the_maker_reads():
    use = contract.parse_use({"kind": "stand", "characteristics": [TAKES]})
    rows, caveats = contract_rows(use, "PLA", [_row(True, **FIGURES)], {}, _contract(), None)
    assert rows[0]["state"] == ON_GUESS
    assert {"id": "place_heat", "answer": "accepted", "ref": None,
            "what": "Where it is used: indoors", "what_cut": False, "why_cut": False,
            "why": "assumed: the request did not say where it is used"} in caveats
    said = _contract(place_from="said")
    rows, caveats = contract_rows(use, "PLA", [_row(True, **FIGURES)], {}, said, None)
    assert all(c["id"] != "place_heat" for c in caveats)


@pytest.mark.parametrize("kind", ["case", "stand", "bracket", "clip", "holder", "enclosure"])
def test_six_cards_offer_takes_heat_proven_by_the_heat_limit(kind):
    card = kinds.card_for(kind)
    row = next(row for row in card.optional if row.id == "takes_heat")
    assert row.what == "Keeps its shape where it is used"
    assert [form.requirement for form in row.proof_forms] == ["heat_limit"]
    assert row.cannot_check_allowed and row.report.startswith("Did it keep its shape")


def test_the_new_places_carry_their_peaks_and_reasons():
    assert (PLACES["sunny_window"].peak_c, PLACES["dishwasher"].peak_c,
            PLACES["steam"].peak_c) == (55, 75, 100)
    assert PLACES["sunny_window"].why == "a dark part in direct sun behind glass passes 50 C"
    assert PLACES["steam"].words == "in steam or boiling water"
    assert PLACES["dishwasher"].words == "in a dishwasher"


@pytest.mark.parametrize("query", ["heat limit", "heat_limit"])
def test_the_docs_show_the_requirement_and_every_place(query):
    # What takes_heat's proof form names, and the words a maker uses, both find the
    # requirement with its example and the whole list of places: no failed write needed.
    entries, _ = docs.build_index()
    found = docs.search(entries, query, 3)
    assert found[0]["name"] == "hotend_fit.contract.HeatLimit", [f["name"] for f in found]
    words = " ".join(found[0]["doc"].split())
    assert '{"id": "heat", "kind": "heat_limit", "place": "indoors", "place_from": "assumed",' in words
    assert all(place in words for place in PLACES), words
    assert not words.endswith("[...]")


def test_articulated_has_no_takes_heat():
    assert all(row.id != "takes_heat" for row in kinds.card_for("articulated").optional)
