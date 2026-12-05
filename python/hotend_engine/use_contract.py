"""The state of each characteristic of a use contract (docs/PROTOCOL.md section 3.3, "The use
contract"), read from the proof alone, the same way for every kind of part.

Guarantees:
- A state comes only from the proof's own row: a requirement (or one aspect of it, through the
  one registry `READERS`) reads the check rows; a test piece is `to_test`; a measurement is
  `to_measure` until the size is measured, then `measured`; `cannot_check` is said as it is.
- No reader gives more than its row says, and a row that is missing gives `not_checked`.
- A requirement that reads as met is `checked` only when nothing under it is a guess: not the
  requirement's own tag, not a size it names, not the check's own margin (a hold), not a
  clearance whose calibration is assumed, and no open question on it. Otherwise `on_guess`.
- No state or text says met, holds, fits or passes.
- What a kind's card requires and the USE leaves out is a row of its own, `not_declared`.
"""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

# The states of a characteristic (the core's `CHARACTERISTIC_STATES`; the core adds
# `proven_by_print`).
CHECKED = "checked"
ON_GUESS = "on_guess"
NOT_MET = "not_met"
QUESTION = "question"
NOT_CHECKED = "not_checked"
TO_TEST = "to_test"
TO_MEASURE = "to_measure"
MEASURED = "measured"
CANNOT_CHECK = "cannot_check"
NOT_DECLARED = "not_declared"
STATES = (CHECKED, ON_GUESS, NOT_MET, QUESTION, NOT_CHECKED, TO_TEST, TO_MEASURE, MEASURED,
          CANNOT_CHECK, NOT_DECLARED)
# The states the designer is told about after every build (all but checked and measured).
OPEN_STATES = tuple(state for state in STATES if state not in (CHECKED, MEASURED))
# The states in the words of the designer's tool answer, where they differ from the id.
WORDS = {ON_GUESS: "on a guess"}
# Provenances of a size or a clearance that are no guess.
FIRM = ("measured", "standard", "calibrated")
GUESSED_PARAMS = ("guessed", "web")


def _data(row: dict) -> dict:
    data = row.get("data")
    return data if isinstance(data, dict) else {}


def _contract_row(checks: list[dict], requirement_id: str) -> dict | None:
    for row in checks:
        data = _data(row)
        if (row.get("id") == "contract" and data.get("kind") == "requirement"
                and data.get("requirement") == requirement_id):
            return row
    return None


def _pocket_rows(checks: list[dict], requirement: Any) -> list[dict]:
    """The pocket rows of `reference_fit` for the requirement's reference (and class)."""
    return [row for row in checks if row.get("id") == "reference_fit"
            and _data(row).get("kind") == "pocket"
            and _data(row).get("reference") == requirement.reference
            and (requirement.fit_class is None
                 or _data(row).get("fit_class") == requirement.fit_class)]


# A reader answers (met, rows) for one aspect: met is True, False or None (not decided);
# rows are the rows it read, empty when there was nothing to read (not_checked).
Reader = Callable[[list[dict], Any], tuple[bool | None, list[dict]]]


def _own(checks: list[dict], requirement: Any) -> tuple[bool | None, list[dict]]:
    row = _contract_row(checks, requirement.id)
    return (None, []) if row is None else (_data(row).get("met"), [row])


def _hold(checks: list[dict], requirement: Any) -> tuple[bool | None, list[dict]]:
    row = _contract_row(checks, requirement.id)
    if row is None or not isinstance(_data(row).get("hold"), dict):
        return None, []
    return _data(row).get("met"), [row]


def _way_out(checks: list[dict], requirement: Any) -> tuple[bool | None, list[dict]]:
    rows = _pocket_rows(checks, requirement)
    if not rows:
        return None, []
    answers = []
    for row in rows:
        data = _data(row)
        held = data.get("held")
        if isinstance(held, dict) and held.get("way") in ("stretch", "spring_cuts"):
            bound = held.get("bound") or {}
            answers.append(bound.get("ok") if bound.get("state") != "not_decided" else None)
        elif isinstance(held, dict) and held.get("way") == "split_frame":
            answers.append(data.get("path_clear"))
        else:
            answers.append(data.get("path_clear"))
    if any(answer is False for answer in answers):
        return False, rows
    if any(answer is None for answer in answers):
        return None, rows
    return True, rows


def _keep_outs(checks: list[dict], requirement: Any) -> tuple[bool | None, list[dict]]:
    pockets = {_data(row).get("pocket") for row in _pocket_rows(checks, requirement)}
    rows = [row for row in checks if row.get("id") == "reference_fit"
            and _data(row).get("kind") == "component"
            and _data(row).get("component") == requirement.reference
            and _data(row).get("placed") is True and _data(row).get("pocket") in pockets]
    if not rows:
        return None, []
    clear = all(not _data(row).get("collisions") and not _data(row).get("keep_outs_covered")
                for row in rows)
    return clear, rows


def _room(checks: list[dict], requirement: Any) -> tuple[bool | None, list[dict]]:
    rows = _pocket_rows(checks, requirement)
    if not rows:
        return None, []
    proven = [_data(row).get("clearance_proven") for row in rows]
    if any(value is False for value in proven):
        return False, rows
    return (True if all(value is True for value in proven) else None), rows


# requirement kind -> aspect -> reader; `None` is the requirement's own `met`.
READERS: dict[str, dict[str | None, Reader]] = {
    "reference_fit": {None: _own, "hold": _hold, "way_out": _way_out,
                      "keep_outs": _keep_outs, "room": _room},
}


def reader(kind: str, aspect: str | None) -> Reader:
    return READERS.get(kind, {}).get(aspect, _own)


def _clearance_guessed(rows: list[dict]) -> bool:
    for row in rows:
        data = _data(row)
        found = [data.get(key) for key in ("provenance", "offsets_provenance",
                                           "target_provenance")]
        for entry in data.get("pockets") or []:
            found.append(entry.get("clearance_provenance"))
        for entry in data.get("cards") or []:
            found += list(entry.get("clearance_provenance") or [])
        if any(value is not None and value not in FIRM for value in found):
            return True
    return False


def _guesses(requirement: Any, rows: list[dict], specs: dict) -> list[str]:
    """What a met requirement rests on that is a guess, in words (empty: nothing)."""
    found = []
    if requirement.provenance == "guessed":
        found.append(f"requirement {requirement.id} is tagged guessed")
    guessed = [name for name in requirement.params
               if specs.get(name, {}).get("provenance") in GUESSED_PARAMS]
    if guessed:
        found.append("guessed sizes " + ", ".join(guessed))
    if getattr(requirement, "fit_class", None) == "hold":
        found.append("the hold margin is a guess")
    if _clearance_guessed(rows):
        found.append("the fit calibration is assumed")
    if any(_data(row).get("question") for row in rows):
        found.append("it has an open question")
    return found


def _piece_for(requirement_id: str, test_pieces: Any) -> str | None:
    if test_pieces is None:
        return None
    for name, piece in test_pieces.pieces.items():
        if requirement_id in (piece.tests or ()):
            return name
    return None


def _requirement_state(item: Any, requirement: Any, checks: list[dict], specs: dict,
                       test_pieces: Any) -> tuple[str, str | None, str | None]:
    proof = item.proof
    by = f"contract:{requirement.id}" + (f"/{proof.aspect}" if proof.aspect else "")
    met, rows = reader(requirement.kind, proof.aspect)(checks, requirement)
    if not rows:
        return NOT_CHECKED, None, "run the checks with the contract"
    if met is False:
        return NOT_MET, by, f"change the model: {requirement.id} is not met"
    if met is None:
        return QUESTION, by, f"settle {requirement.id}: see its question"
    if not _guesses(requirement, rows, specs):
        return CHECKED, by, None
    piece = _piece_for(requirement.id, test_pieces)
    if piece is not None:
        return ON_GUESS, by, f"print test piece {piece}"
    guessed = [specs[name].get("label", name) for name in requirement.params
               if specs.get(name, {}).get("provenance") in GUESSED_PARAMS]
    if guessed:
        return ON_GUESS, by, "measure " + ", ".join(guessed)
    return ON_GUESS, by, "print the fit gauge"


def characteristic_state(item: Any, requirements: dict, checks: list[dict], specs: dict,
                         test_pieces: Any) -> tuple[str, str | None, str | None]:
    """(state, by, next step in words) of one characteristic."""
    proof = item.proof
    if proof.requirement is not None:
        requirement = requirements.get(proof.requirement)
        if requirement is None:  # the ties are checked before; never more than not checked
            return NOT_CHECKED, None, None
        return _requirement_state(item, requirement, checks, specs, test_pieces)
    if proof.test_piece is not None:
        return TO_TEST, f"test_piece:{proof.test_piece}", f"print test piece {proof.test_piece}"
    if proof.measure is not None:
        spec = specs.get(proof.measure, {})
        if spec.get("provenance") == "measured":
            return MEASURED, f"measure:{proof.measure}", None
        return TO_MEASURE, f"measure:{proof.measure}", f"measure {spec.get('label', proof.measure)}"
    return CANNOT_CHECK, None, "nothing checks it: say so to the maker"


def contract_rows(use: Any, family: str, checks: list[dict], specs: dict, contract: Any,
                  test_pieces: Any) -> tuple[list[dict], list[dict]]:
    """(characteristics, caveats) of a use brief written as the use contract."""
    from hotend_fit.contract import clip_use_text
    from hotend_fit.kinds import missing

    requirements = {r.id: r for r in contract.requirements} if contract is not None else {}
    rows = []
    for item in use.characteristics:
        state, by, step = characteristic_state(item, requirements, checks, specs, test_pieces)
        what, what_cut = clip_use_text(item.what)
        feature, feature_cut = clip_use_text(item.feature)
        proof = item.proof
        rows.append({
            "id": item.id, "what": what, "what_cut": what_cut, "feature": feature,
            "feature_cut": feature_cut, "part": item.part,
            "proof": {"kind": proof.kind,
                      "ref": None if proof.cannot_check is not None else getattr(proof, proof.kind),
                      "aspect": proof.aspect},
            "state": state, "by": by, "next": step})
    caveats = []
    for caveat in use.caveats:
        what, what_cut = clip_use_text(caveat.what)
        why, why_cut = clip_use_text(caveat.accepted) if caveat.accepted else (None, False)
        caveats.append({"id": caveat.id, "what": what, "what_cut": what_cut,
                        "answer": "handled_by" if caveat.handled_by else "accepted",
                        "ref": caveat.handled_by, "why": why, "why_cut": why_cut})
    for gap in missing(use, family, requirements):
        what, what_cut = clip_use_text(gap["what"])
        if gap["item"] == "characteristic":
            rows.append({"id": gap["id"], "what": what, "what_cut": what_cut, "feature": None,
                         "feature_cut": False, "part": None, "proof": None,
                         "state": NOT_DECLARED, "by": f"card:{use.kind}",
                         "next": f"declare it, proven by {gap['forms']}"})
        else:
            caveats.append({"id": gap["id"], "what": what, "what_cut": what_cut,
                            "answer": NOT_DECLARED, "ref": None, "why": None, "why_cut": False})
    return rows, caveats


def open_lines(brief: dict) -> list[str]:
    """One line per characteristic of a use brief that is not checked or measured, for the
    designer's tool answer after every build: `holds_thing on a guess (grip)`."""
    lines = []
    for row in brief.get("characteristics") or []:
        if row["state"] in OPEN_STATES:
            words = WORDS.get(row["state"], row["state"].replace("_", " "))
            ref = (row.get("proof") or {}).get("ref") or row.get("by")
            lines.append(f"{row['id']} {words}" + (f" ({ref})" if ref else ""))
    return lines
