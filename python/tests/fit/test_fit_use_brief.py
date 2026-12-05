"""USE, what a product is for (hotend_fit.contract.parse_use): output of untrusted script
code, held like TEST_PIECES. Closed lists, bounded counts, one plain line per text, a long
text cut and marked; loaded from the source as a literal (hotend_engine.model), never run."""

from __future__ import annotations

import json

import pytest
from pydantic import ValidationError

from hotend_engine.errors import ModelError
from hotend_engine.model import load_model
from hotend_engine.use_brief import use_brief
from hotend_fit import contract, materials

USE = {
    "kind": "case", "purpose": "keeps the phone safe in a bag", "holds": "sample_phone",
    "needs": ["grips", "removable"],
    "material": {"TPU": {"way": "stretch", "why": "soft: the shell stretches on"},
                 "PLA": {"way": "spring_cuts", "why": "stiff: the lip springs"}},
    "sources": ["r1"],
}


def test_one_valid_use_gives_the_brief_of_the_protocol():
    """The brief's documented shape, for a TPU build; a key the closed
    shape does not have is refused."""
    parsed = contract.parse_use(USE)
    assert use_brief(parsed, {"id": "tpu-95a", "family": "TPU"}) == {
        "kind": "case", "purpose": "keeps the phone safe in a bag", "purpose_cut": False,
        "holds": "sample_phone",
        "needs": [{"need": "grips", "state": "not_checked", "by": None},
                  {"need": "removable", "state": "not_checked", "by": None}],
        "family": "TPU",
        "material": {"way": "stretch", "why": "soft: the shell stretches on", "why_cut": False},
        "families": ["TPU", "PLA"],
        "sources": ["r1"],
        "built": None, "frame_fastening": None, "characteristics": [], "caveats": [],
    }
    with pytest.raises(ValidationError, match="colour"):
        contract.parse_use({**USE, "colour": "red"})
    with pytest.raises(ValidationError):
        contract.parse_use({**USE, "material": {"TPU": {"way": "stretch", "why": "w", "x": 1}}})
    # Only the kind is required.
    assert use_brief(contract.parse_use({"kind": "stand"}), None) == {
        "kind": "stand", "purpose": None, "purpose_cut": False, "holds": None, "needs": [],
        "family": None, "material": None, "families": [], "sources": [],
        "built": None, "frame_fastening": None, "characteristics": [], "caveats": []}


@pytest.mark.parametrize("change", [
    {"kind": "toy"},
    {"needs": ["waterproof"]},
    {"needs": ["grips", "grips"]},
    {"needs": ["grips", "removable", "moves", "carries", "heat", "grips"]},
    {"sources": [f"r{n}" for n in range(1, 10)]},
    {"sources": ["x1"]},
    {"material": {"PLA-CF": {"way": "spring_cuts", "why": "stiff"}}},
    {"material": {"PLA": {"way": "glue", "why": "stiff"}}},
    {"holds": "Sample Phone"},
    {"kind": None},
])
def test_the_closed_lists_and_the_bounds_refuse_anything_else(change):
    """A kind, need, family or way outside its list, a need twice, six needs, nine
    sources or a source that is no note id are refused."""
    with pytest.raises(ValidationError):
        contract.parse_use({**USE, **change})


def test_a_source_listed_twice_is_refused():
    """A source, like a need, is listed once."""
    with pytest.raises(ValidationError, match="a source is listed twice"):
        contract.parse_use({**USE, "sources": ["r1", "r2", "r1"]})
    contract.parse_use({**USE, "sources": ["r1", "r2"]})


def test_the_lists_are_the_documented_ones():
    assert contract.USE_KINDS == ("case", "holder", "stand", "clip", "enclosure", "bracket",
                                  "articulated", "other")
    assert contract.USE_NEEDS == ("grips", "removable", "moves", "carries", "heat")
    assert contract.USE_WAYS == ("stretch", "spring_cuts", "split_frame", "none")
    assert contract.USE_FAMILIES == tuple(materials._FACTS)
    assert (contract.MAX_USE_NEEDS, contract.MAX_USE_SOURCES, contract.MAX_USE_TEXT) == (5, 8, 120)
    # Five needs and eight sources are the most, and taken.
    contract.parse_use({**USE, "needs": list(contract.USE_NEEDS),
                        "sources": [f"r{n}" for n in range(1, 9)]})


def test_a_text_is_one_plain_line_and_a_long_one_is_cut():
    """A purpose or a reason with a line break or a control character is refused; a
    purpose of 200 characters is kept as 117 characters and "..." and says it was cut."""
    for bad in ("two\nlines", "a\ttab", "zero\u200bwidth", ""):
        with pytest.raises(ValidationError):
            contract.parse_use({**USE, "purpose": bad})
        with pytest.raises(ValidationError):
            contract.parse_use({**USE, "material": {"PLA": {"way": "none", "why": bad}}})
    long = "a" * 199 + "b"
    brief = use_brief(contract.parse_use({**USE, "purpose": long,
                                          "material": {"PLA": {"way": "none", "why": long}}}),
                      {"id": "pla-basic", "family": "PLA"})
    assert brief["purpose"] == "a" * 117 + "..." and brief["purpose_cut"] is True
    assert len(brief["purpose"]) == 120
    assert brief["material"] == {"way": "none", "why": "a" * 117 + "...", "why_cut": True}
    exact = use_brief(contract.parse_use({**USE, "purpose": "c" * 120}), None)
    assert exact["purpose"] == "c" * 120 and exact["purpose_cut"] is False


def test_use_is_read_from_the_source_and_never_run(tmp_path):
    """USE is a literal read before any of the script runs: a bad one is the model error that
    names the field; one that is not a literal is refused as such; a missing one is nothing."""
    def load(declaration: str):
        path = tmp_path / "model.py"
        path.write_text(f"PARAMS = {{}}\n{declaration}\n\ndef build(p, ctx):\n    return {{}}\n",
                        encoding="utf-8")
        return load_model(path)

    assert load("").use is None
    assert load(f"USE = {json.dumps(USE)}").use.needs == ("grips", "removable")
    with pytest.raises(ModelError) as caught:
        load('USE = {"kind": "toy"}')
    assert caught.value.type == "UseError" and caught.value.line == 2
    assert caught.value.message.startswith("USE is not valid: kind")
    with pytest.raises(ModelError) as caught:
        load('USE = {"kind": "case", "purpose": str(1)}')
    assert caught.value.message.startswith("USE must be a literal dict")
