"""Kind cards: what Hotend knows about a kind of part (docs/PROTOCOL.md section 4.1, "Kind
cards"). One data file per kind of USE's closed list (`<kind>.json` in this folder; `other`
has none): what the kind is, the characteristics a USE of that kind must declare and the
proofs that count for each, the optional ones, the known ways such a part fails (caveats,
per material family where they differ), the usual way to build it per family, the recipes
and cards to start from, the test piece worth declaring, what an independent review looks
at and the question a print report asks per characteristic.

The card rule (`missing`): a USE whose kind has a card lists every required characteristic
with a proof the card accepts and answers every caveat of the card for the build's material
family. On a write by the assistant what is missing is a model error (`card_error`); on any
other build it is a row of the use brief of its own, `not_declared` (cards change between
releases, a stored version never breaks on one).

The text of a card is Hotend's own, from general engineering knowledge; every number in it
is a guess with its reason. A card is data: it is read, never run.
"""

from __future__ import annotations

import json
from functools import cache
from pathlib import Path
from typing import Annotated, Any, Literal

from pydantic import BaseModel, ConfigDict, Field, ValidationError, model_validator

from ..contract import FIT_JOINTS, USE_ASPECTS, USE_KINDS, UseAspect, UseWay

DATA_DIR = Path(__file__).resolve().parent
#: The words the gateway's `list_kinds` searches the docs index for (its KINDS_QUERY): "kind"
#: and every kind with a card, each a name word of its card's entry.
QUERY = "kind case holder stand clip enclosure bracket articulated"
SCHEMA = 1
MAX_CARD_BYTES = 64_000
MAX_CARD_ERROR = 1000
Name = Annotated[str, Field(pattern=r"^[a-z][a-z0-9_]{0,31}$")]
Line = Annotated[str, Field(min_length=1, max_length=300)]
RequirementKind = Literal["cavity_min", "cylinder_min", "through_bore", "d_shaft", "thread_pair",
                          "keepout_box", "outer_max",
                          "wall_min", "fit", "reference_fit", "standoff", "heat_limit", "stability"]
FitClass = Literal["cradle", "stretch", "loose", "slide", "snug", "hold"]


class _Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True, allow_inf_nan=False)


class ProofForm(_Strict):
    """A proof a card accepts for a characteristic: a requirement of a kind (with a fit class
    and an aspect when given), a test piece, or a measurement."""

    requirement: RequirementKind | None = None
    fit_class: FitClass | None = None
    aspect: UseAspect | None = None
    test_piece: Literal[True] | None = None
    measure: Literal[True] | None = None

    @model_validator(mode="after")
    def _one(self) -> ProofForm:
        given = [k for k in ("requirement", "test_piece", "measure") if getattr(self, k)]
        if len(given) != 1:
            raise ValueError("a proof form is exactly one of requirement, test_piece, measure")
        if (self.fit_class or self.aspect) and self.requirement is None:
            raise ValueError("fit_class and aspect go only with a requirement")
        if self.aspect is not None and self.aspect not in USE_ASPECTS.get(self.requirement, ()):
            raise ValueError(f"a {self.requirement} requirement has no aspect {self.aspect}")
        return self

    def words(self) -> str:
        if self.test_piece:
            return "a test piece"
        if self.measure:
            return "a measurement"
        words = f"a {self.requirement} requirement"
        if self.fit_class:
            words += f" with fit_class {self.fit_class}"
        if self.aspect in FIT_JOINTS and self.requirement == "fit":
            # A fit counts for a joint only through a card that makes it.
            cards = list(FIT_JOINTS[self.aspect])
            words += (f" (aspect {self.aspect}: a {', '.join(cards[:-1])} or {cards[-1]} fit)"
                      if len(cards) > 1 else f" (aspect {self.aspect}: a {cards[0]} fit)")
        elif self.aspect:
            words += f" (aspect {self.aspect})"
        return words

    def accepts(self, proof: Any, requirements: dict) -> bool:
        """Whether a USE proof (`hotend_fit.contract.UseProof`) is of this form."""
        if self.test_piece:
            return proof.test_piece is not None
        if self.measure:
            return proof.measure is not None
        requirement = requirements.get(proof.requirement) if proof.requirement else None
        return (requirement is not None and requirement.kind == self.requirement
                and (self.fit_class is None
                     or getattr(requirement, "fit_class", None) == self.fit_class)
                and (self.aspect is None or proof.aspect == self.aspect))


class CardCharacteristic(_Strict):
    id: Name
    what: Line
    proof_forms: tuple[ProofForm, ...] = Field(default=(), max_length=6)
    cannot_check_allowed: bool = False
    report: Line

    @model_validator(mode="after")
    def _some_proof(self) -> CardCharacteristic:
        if not self.proof_forms and not self.cannot_check_allowed:
            raise ValueError(f"{self.id}: no proof counts for it")
        return self

    def forms_words(self) -> str:
        forms = [form.words() for form in self.proof_forms]
        if self.cannot_check_allowed:
            forms.append("cannot_check with why")
        return " or ".join(forms)


class CardCaveat(_Strict):
    id: Name
    what: Line
    families: Literal["all"] | tuple[Literal["PLA", "PETG", "ABS", "ASA", "TPU"], ...]

    def applies(self, family: str) -> bool:
        if self.families == "all":
            return True
        return bool(family) and family in self.families


class CardStart(_Strict):
    recipes: tuple[Name, ...] = ()
    cards: tuple[Name, ...] = ()


class CardTestPiece(_Strict):
    for_: Name = Field(alias="for")
    what: Line


class CardReview(_Strict):
    views: tuple[Literal["front", "back", "left", "right", "top", "bottom", "iso"], ...]
    sections: tuple[Line, ...] = Field(default=(), max_length=6)
    look_for: tuple[Line, ...] = Field(min_length=1, max_length=8)


class KindCard(_Strict):
    schema_: Literal[1] = Field(alias="schema")
    kind: Literal["case", "holder", "stand", "clip", "enclosure", "bracket", "articulated"]
    what: Line
    required: tuple[CardCharacteristic, ...] = Field(min_length=1, max_length=8)
    optional: tuple[CardCharacteristic, ...] = Field(default=(), max_length=8)
    caveats: tuple[CardCaveat, ...] = Field(default=(), max_length=12)
    ways: dict[Literal["PLA", "PETG", "ABS", "ASA", "TPU"], UseWay] = Field(default_factory=dict)
    start: CardStart = CardStart()
    test_piece: CardTestPiece | None = None
    review: CardReview
    search: Line | None = None

    @model_validator(mode="after")
    def _ids(self) -> KindCard:
        ids = [c.id for c in self.required + self.optional]
        if len(set(ids)) != len(ids):
            raise ValueError("a characteristic id is used twice")
        caveats = [c.id for c in self.caveats]
        if len(set(caveats)) != len(caveats):
            raise ValueError("a caveat id is used twice")
        if self.test_piece is not None and self.test_piece.for_ not in ids:
            raise ValueError("the test piece is for a characteristic the card does not have")
        return self


class CardError(ValueError):
    """A kind card's file is wrong. The message says which and what."""


def parse_card(raw: Any, kind: str) -> KindCard:
    try:
        card = KindCard.model_validate(raw)
    except ValidationError as exc:
        from ..contract import describe_errors

        raise CardError(f"the card of {kind} is not valid: {describe_errors(exc)}") from None
    if card.kind != kind:
        raise CardError(f"the card in {kind}.json is for {card.kind}")
    return card


@cache
def cards() -> dict[str, KindCard]:
    """The kind cards of this installation, by kind. A broken card raises CardError: cards
    ship with Hotend and a test loads every one."""
    found = {}
    for kind in USE_KINDS:
        path = DATA_DIR / f"{kind}.json"
        if kind == "other" or not path.is_file():
            continue
        if path.stat().st_size > MAX_CARD_BYTES:
            raise CardError(f"the card of {kind} is too large")
        found[kind] = parse_card(json.loads(path.read_text(encoding="utf-8")), kind)
    return found


def card_for(kind: str) -> KindCard | None:
    return cards().get(kind)


def card_text(card: KindCard) -> str:
    """A card in plain words, as `read_docs "kind <kind>"` answers it: what the kind is, what
    a USE of it must declare and with which proofs, the caveats to answer per family, the
    usual way, where to start, the test piece worth declaring and what a review looks at."""
    lines = [f"Kind {card.kind}: {card.what}",
             "Required: declare each in USE under this id, proven by one of its forms."]
    for item in card.required:
        lines.append(f"- {item.id}: {item.what}. Proof: {item.forms_words()}.")
    if card.optional:
        lines.append("Optional: when declared, proven by one of its forms.")
        for item in card.optional:
            lines.append(f"- {item.id}: {item.what}. Proof: {item.forms_words()}.")
    if card.caveats:
        lines.append("Caveats: answer each that applies to the build's family, by handled_by "
                     "(a characteristic) or accepted (why it does not matter here).")
        for caveat in card.caveats:
            families = "all" if caveat.families == "all" else ", ".join(caveat.families)
            lines.append(f"- {caveat.id} ({families}): {caveat.what}.")
    if card.ways:
        lines.append("Usual way: " + ", ".join(f"{family} {way}"
                                               for family, way in card.ways.items()) + ".")
    start = [f"recipes {', '.join(card.start.recipes)}"] if card.start.recipes else []
    start += [f"cards {', '.join(card.start.cards)}"] if card.start.cards else []
    if start:
        lines.append("Start from: " + "; ".join(start) + ".")
    if card.test_piece is not None:
        lines.append(f"Test piece worth declaring, for {card.test_piece.for_}: "
                     f"{card.test_piece.what}.")
    lines.append("A review looks at: " + "; ".join(card.review.look_for) + ".")
    if card.search:
        lines.append(f"Worth searching: {card.search}.")
    return "\n".join(lines)


def list_kinds() -> dict:
    """The kinds of USE and which have a card, with what each is (read_docs "kind <kind>"
    gives a card in full)."""
    have = cards()
    return {"kinds": [{"kind": kind, "card": kind in have,
                       "what": have[kind].what if kind in have else None}
                      for kind in USE_KINDS]}


# Claims an earlier card had and this one splits, by kind: a stored USE that declares one is
# read, never refused, and the claim is not checked, with what replaced it (in words a maker
# reads). Cards change between releases; a stored version never breaks on one.
RETIRED: dict[str, dict[str, str]] = {
    "enclosure": {"board_fits": "Hotend now checks this in parts: room for the board, the way "
                                "in, the mounting holes and the plugs; see those rows"},
    "holder": {"fits": "Hotend now checks this in parts: room for the thing and the way in; "
                       "see those rows"},
}


def retired_ids(kind: str) -> dict[str, str]:
    """The claim ids a kind's card no longer has, with what replaced each."""
    return RETIRED.get(kind, {})


def missing(use: Any, family: str, requirements: dict) -> list[dict]:
    """What a USE leaves out of its kind's card, as entries `{"item": "characteristic" |
    "caveat", "id", "what", "forms", "declared"?}` (forms: the proofs that count, in words;
    declared: the characteristic is there, proven by a form the card does not take, which
    for an optional one is the only way it is a gap). Empty for a kind without a card and
    for a USE written before the use contract (needs)."""
    card = card_for(use.kind)
    if card is None or not use.is_contract:
        return []
    declared = {item.id: item for item in use.characteristics}
    found = []

    def taken(wanted: CardCharacteristic, item: Any) -> bool:
        return (any(form.accepts(item.proof, requirements) for form in wanted.proof_forms)
                or (wanted.cannot_check_allowed and item.proof.cannot_check is not None))

    # A required one must be there with a proof the card takes; an optional one, when the
    # USE declares it, the same.
    for wanted, required in ([(w, True) for w in card.required]
                             + [(w, False) for w in card.optional]):
        item = declared.get(wanted.id)
        if item is None and not required:
            continue
        if item is None or not taken(wanted, item):
            found.append({"item": "characteristic", "id": wanted.id, "what": wanted.what,
                          "forms": wanted.forms_words(), "declared": item is not None})
    answered = {caveat.id for caveat in use.caveats}
    for caveat in card.caveats:
        if caveat.applies(family) and caveat.id not in answered:
            found.append({"item": "caveat", "id": caveat.id, "what": caveat.what,
                          "forms": "handled_by or accepted"})
    return found


def card_error(use: Any, family: str, requirements: dict) -> str:
    """The model error for what a USE leaves out of its kind's card, or "" when nothing."""
    gaps = missing(use, family, requirements)
    if not gaps:
        return ""
    items = [(f"characteristic {gap['id']} ({gap['what']}) is proven in a way the card does "
              f"not take; prove it by {gap['forms']}" if gap.get("declared") else
              f"characteristic {gap['id']} ({gap['what']}) proven by {gap['forms']}")
             if gap["item"] == "characteristic" else
             f"caveat {gap['id']} ({gap['what']}) answered by handled_by or accepted"
             for gap in gaps]
    head = f"USE of kind {use.kind} leaves out what its card requires: "
    tail = f". Read the card: read_docs \"kind {use.kind}\""
    text, shown = head, 0
    for item in items:
        piece = ("; " if shown else "") + item
        if len(text) + len(piece) + len(tail) + 20 > MAX_CARD_ERROR:
            break
        text += piece
        shown += 1
    if shown < len(items):
        text += f"; and {len(items) - shown} more"
    return text + tail


__all__ = [
    "CardError",
    "KindCard",
    "card_error",
    "card_for",
    "card_text",
    "cards",
    "list_kinds",
    "missing",
    "parse_card",
]
