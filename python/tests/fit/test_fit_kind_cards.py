"""The kind cards that ship with Hotend (python/hotend_fit/kinds/<kind>.json): one per kind
but `other`, found at the installed package path, each valid, each pointing at recipes and
cards that exist, each declarable without a check, and each found by read_docs "kind <kind>"."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path

import pytest

from hotend_engine.docs import MAX_KIND_DOC_CHARS, build_index, search
from hotend_fit import contract, kinds

INSTALLED = Path(importlib.util.find_spec("hotend_fit").origin).parent / "kinds"
KINDS = [kind for kind in contract.USE_KINDS if kind != "other"]


@pytest.mark.parametrize("kind", KINDS)
def test_every_kind_but_other_has_a_valid_card_at_the_installed_path(kind):
    path = INSTALLED / f"{kind}.json"
    assert path.is_file(), path
    assert path.stat().st_size <= kinds.MAX_CARD_BYTES
    card = kinds.parse_card(json.loads(path.read_text(encoding="utf-8")), kind)
    assert kinds.cards()[kind] == card
    assert not (INSTALLED / "other.json").exists()


@pytest.mark.parametrize("kind", KINDS)
def test_a_card_starts_from_recipes_and_cards_that_exist(kind):
    import hotend_fit.cards
    import hotend_fit.recipes

    card = kinds.cards()[kind]
    recipes = Path(hotend_fit.recipes.__file__).parent
    for name in card.start.recipes:
        assert (recipes / f"{name}.py").is_file(), name
    for name in card.start.cards:
        assert hasattr(hotend_fit.cards, name) or (
            Path(hotend_fit.cards.__file__).parent / f"{name}.py").is_file(), name


@pytest.mark.parametrize("kind", KINDS)
def test_every_required_characteristic_takes_a_proof_that_needs_no_check(kind):
    """A maker can always declare a card's kind: each required characteristic takes a test
    piece, a measurement or cannot_check, besides any check."""
    for item in kinds.cards()[kind].required:
        assert (item.cannot_check_allowed
                or any(form.test_piece or form.measure for form in item.proof_forms)), item.id


def use_of(card, *, drop: str | None = None, answer: bool = True):
    """A USE that takes every required characteristic of the card by a test piece (or
    cannot_check) and accepts every caveat."""
    items = []
    for item in card.required:
        if item.id == drop:
            continue
        proof = ({"test_piece": "piece"} if any(f.test_piece for f in item.proof_forms)
                 else {"measure": "size"} if any(f.measure for f in item.proof_forms)
                 else {"cannot_check": "nothing checks it"})
        items.append({"id": item.id, "what": item.what, "feature": "body", "proof": proof})
    caveats = ([{"id": c.id, "what": c.what, "accepted": "fine here"} for c in card.caveats]
               if answer else [])
    return contract.parse_use({"kind": card.kind, "characteristics": items,
                               "caveats": caveats})


@pytest.mark.parametrize("kind", KINDS)
def test_a_use_that_declares_the_card_leaves_nothing_out_in_any_family(kind):
    card = kinds.cards()[kind]
    for family in contract.USE_FAMILIES:
        assert kinds.missing(use_of(card), family, {}) == [], family
        assert kinds.card_error(use_of(card), family, {}) == ""
    # One required characteristic left out is named.
    dropped = card.required[0].id
    gaps = kinds.missing(use_of(card, drop=dropped), "PLA", {})
    assert [(g["item"], g["id"]) for g in gaps] == [("characteristic", dropped)]
    # Caveats left out: those that apply to the family, and only those.
    for family in contract.USE_FAMILIES:
        left = {g["id"] for g in kinds.missing(use_of(card, answer=False), family, {})}
        assert left == {c.id for c in card.caveats if c.applies(family)}, family


def test_the_list_kinds_query_finds_every_card_with_its_first_line():
    """The gateway's `list_kinds` sends QUERY (its KINDS_QUERY) and keeps the entries of kind
    `kind`; every card is among the 20 hits it asks for, and the first line of each is
    "Kind <kind>: <what>", which the list shows."""
    rust = Path(__file__).resolve().parents[3] / "crates/hotend-core/src/gateway/render.rs"
    assert f'pub const KINDS_QUERY: &str = "{kinds.QUERY}";' in rust.read_text()
    entries, _ = build_index()
    hits = search(entries, kinds.QUERY, 20)
    found = {hit["name"]: hit["doc"] for hit in hits if hit["kind"] == "kind"}
    assert set(found) == {f"hotend_fit.kinds.{kind}" for kind in KINDS}
    for kind in KINDS:
        assert found[f"hotend_fit.kinds.{kind}"].splitlines()[0] == (
            f"Kind {kind}: {kinds.cards()[kind].what}")
    assert set(kinds.QUERY.split()) == {"kind", *KINDS}


@pytest.mark.parametrize("kind", KINDS)
def test_read_docs_kind_finds_the_card_whole(kind):
    entries, _ = build_index()
    found = search(entries, f"kind {kind}", 3)
    assert found[0]["name"] == f"hotend_fit.kinds.{kind}" and found[0]["kind"] == "kind"
    card = kinds.cards()[kind]
    text = kinds.card_text(card)
    assert len(text) <= MAX_KIND_DOC_CHARS
    assert found[0]["doc"] == text
    for item in card.required:
        assert f"- {item.id}: " in text
    for caveat in card.caveats:
        assert f"- {caveat.id} (" in text
