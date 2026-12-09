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
from typing import Any, NamedTuple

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


class Answer(NamedTuple):
    """What a reader read for one aspect: `met` is True, False or None (not decided); `rows`
    are the rows it read, empty when there was nothing to read (not_checked); `guesses` are
    what the answer rests on that is a guess, in words; `next` is the step that settles an
    undecided answer, when the reader knows a better one than the requirement's question."""

    met: bool | None
    rows: list[dict]
    guesses: tuple[str, ...] = ()
    next: str | None = None
    # Why the requirement cannot be checked at all (a heat limit for TPU): `cannot_check`.
    cannot: str | None = None
    # A design hint added to an on-a-guess step, never a promise (a lip on a rounded edge).
    hint: str | None = None


NOTHING = Answer(None, [])
Reader = Callable[[list[dict], Any], Answer]


def _own(checks: list[dict], requirement: Any) -> Answer:
    row = _contract_row(checks, requirement.id)
    return NOTHING if row is None else Answer(_data(row).get("met"), [row])


def _hold(checks: list[dict], requirement: Any) -> Answer:
    """The hold row. A lip that ends on the rounded part of a stated edge bears on a slope:
    a guess (how stiff the lip and wall are decides it) with a design hint; openings at
    guessed positions are guesses too."""
    row = _contract_row(checks, requirement.id)
    if row is None or not isinstance(_data(row).get("hold"), dict):
        return NOTHING
    hold = _data(row)["hold"]
    guesses, hint = [], None
    sloped = hold.get("on_rounding") or []
    if sloped:
        bands = ", ".join(str(side.get("band")) for side in sloped)
        guesses.append(f"the lip ends on the rounded edge ({bands}): it bears on a slope, and "
                       "how stiff the lip and the wall are decides whether it holds")
        hint = "a lip that reaches further over the rounding, or a tighter fit, holds better"
        if hold.get("flexible"):
            hint += "; a soft lip that gives way is the usual way a case lets go"
    for band, ids in (hold.get("openings_guessed") or {}).items():
        guesses.append(f"openings at guessed positions on {band}: {', '.join(ids)}")
    return Answer(_data(row).get("met"), [row], tuple(guesses), hint=hint)


def _way_out(checks: list[dict], requirement: Any) -> Answer:
    """How the thing gets out, as the old `removable` reading had it: a held pocket gets out
    by its way (stretch and spring cuts by their bend at the tightest gap, a split frame on
    a guess unless the way out is blocked even with the frame off, any other way not at
    all); a pocket that is not held by its path. An unread path is not checked."""
    rows = _pocket_rows(checks, requirement)
    if not rows:
        return NOTHING
    answers: list[bool | None | str] = []
    guesses: list[str] = []
    for row in rows:
        data = _data(row)
        held = data.get("held")
        if not isinstance(held, dict):
            clear = data.get("path_clear")
            answers.append("unread" if clear is None else clear)
            continue
        way = held.get("way")
        if way in ("stretch", "spring_cuts"):
            bound = held.get("bound") or {}
            if bound.get("ok") is None:
                answers.append(None if bound.get("state") == "not_decided" else "unread")
            else:
                answers.append(bound["ok"])
        elif way == "split_frame":
            clear = data.get("path_clear")
            answers.append(clear is not False)
            fastening = data.get("frame_fastening")
            guesses.append(
                "split frame: the thing goes in once the frame is off"
                + ("" if clear is True else " (its path out is not read)")
                + ("; what keeps the frame on is declared, not checked by Hotend"
                   if fastening == "declared" else "; what keeps the frame on is not checked"))
        else:
            answers.append(False)
    if any(answer is False for answer in answers):
        return Answer(False, rows)
    if all(answer == "unread" for answer in answers):
        return NOTHING
    if any(answer is None or answer == "unread" for answer in answers):
        return Answer(None, rows, tuple(guesses))
    return Answer(True, rows, tuple(guesses))


# The next step of keep-outs that nothing examined while the pocket rows are there: running
# the checks again settles nothing. A card's own proof forms replace the last words.
KEEP_OUTS_UNREAD = "nothing with a keep-out was examined: the thing declares no opening targets"
KEEP_OUTS_UNREAD_STEP = KEEP_OUTS_UNREAD + "; prove it with a test piece or a measurement"


def _keep_outs(checks: list[dict], requirement: Any) -> Answer:
    """The keep-outs and proud features of the component around its pockets: not met for a
    collision of the thing with a part (read whether or not any keep-out exists) or a covered
    keep-out the model asked for; then not checked when no feature with a keep-out was
    examined, with the step that would settle it; not decided while a covered keep-out of a
    feature the model never asked for waits for a decision."""
    pockets = {_data(row).get("pocket") for row in _pocket_rows(checks, requirement)}
    rows = [row for row in checks if row.get("id") == "reference_fit"
            and _data(row).get("kind") == "component"
            and _data(row).get("component") == requirement.reference
            and _data(row).get("placed") is True and _data(row).get("pocket") in pockets]
    if not rows:
        return NOTHING
    if any(_data(row).get("collisions") or _data(row).get("keep_outs_covered")
           for row in rows):
        return Answer(False, rows)
    if not all(_data(row).get("keep_outs_examined") for row in rows):
        return Answer(None, [], (), KEEP_OUTS_UNREAD_STEP)
    waiting = sorted({str(entry.get("feature")) for row in rows
                      for entry in _data(row).get("keep_outs_not_handled") or []})
    if waiting:
        return Answer(None, rows, (), "open the keep-outs of " + ", ".join(waiting)
                      + " or decide that they may be covered")
    return Answer(True, rows)


# A joint and a feature card in the words a maker reads: never a card id or an aspect word.
JOINT_WORDS = {"lid": "the lid", "mount": "the mounting", "seat": "the seat",
               "hinge": "the hinge"}
CARD_WORDS = {"snap_lid": "a snap lid", "screw_boss": "a screw in its boss",
              "snap_hook": "a snap hook", "standoff": "a screw on a post",
              "peg_hole": "a peg in its hole"}


def _joint(aspect: str) -> Reader:
    """A fit read as one joint: the fit's own `met`, but only when its card makes that joint
    (FIT_JOINTS). A fit is always between two printed parts (the contract refuses one part
    twice). Another joint proves nothing about this one: not checked, with the step."""
    from hotend_fit.contract import FIT_JOINTS

    def read(checks: list[dict], requirement: Any) -> Answer:
        if requirement.card not in FIT_JOINTS[aspect]:
            return Answer(None, [], (), (
                f"this is the fit of {CARD_WORDS.get(requirement.card, 'another joint')}, not "
                f"of {JOINT_WORDS[aspect]}: prove {JOINT_WORDS[aspect]} by its own joint or a "
                "test piece"))
        return _own(checks, requirement)

    return read


def _room(checks: list[dict], requirement: Any) -> Answer:
    rows = _pocket_rows(checks, requirement)
    if not rows:
        return NOTHING
    proven = [_data(row).get("clearance_proven") for row in rows]
    if any(value is False for value in proven):
        return Answer(False, rows)
    return Answer(True if all(value is True for value in proven) else None, rows)


def _heat(checks: list[dict], requirement: Any) -> Answer:
    """A heat limit: cannot be checked without a number for the material; else its `met`,
    resting on the guessed limit, the guessed peak of the place and, when the request did
    not say it, the assumed place."""
    row = _contract_row(checks, requirement.id)
    heat = _data(row).get("heat") if row is not None else None
    if not isinstance(heat, dict):
        return NOTHING
    if heat.get("cannot"):
        return Answer(None, [row], cannot=str(heat["cannot"]))
    guesses = []
    if heat.get("limit_source") is None:
        guesses.append(f"the heat limit of {heat.get('family')} is a guess")
    guesses.append(f"the heat {heat.get('place_words')} is a guess")
    assumed = heat.get("place_from") == "assumed"
    if assumed:
        guesses.append(f"the place of use is assumed: {heat.get('place_words')}")
    met = _data(row).get("met")
    if met is False:
        step = (f"choose a material that takes the heat {heat.get('place_words')}, or say "
                "where it is really used")
    elif assumed:
        step = (f"tell the maker that {heat.get('place_words')} is assumed; they can name "
                "another place")
    else:
        step = "a print used there settles it"
    return Answer(met, [row], tuple(guesses), step)


# requirement kind -> aspect -> reader; `None` is the requirement's own `met`.
def _stability(checks: list[dict], requirement: Any) -> Answer:
    """The stability row: met at a sparse and a solid print; at one only, on a guess (the
    fill decides it); a weight that is not verified is a guess too."""
    row = _contract_row(checks, requirement.id)
    if row is None:
        return NOTHING
    found = _data(row).get("stability") or {}
    if found.get("cannot"):
        return Answer(None, [row], cannot=str(found["cannot"]))
    met, guesses, step = _data(row).get("met"), [], None
    if found.get("one_fill"):
        held = ", ".join(str(fill) for fill in found.get("holds_at") or [])
        guesses.append(f"it stays up at {held} of solid only: the print's fill decides it")
        step = "print it solid, or widen or weight the base"
    if found.get("mass_provenance") not in ("measured", "standard", "verified", "calibrated"):
        guesses.append(f"the weight of {requirement.reference} is a guess")
        step = step or f"weigh the {requirement.reference} and give its weight"
    if met is False:
        step = "widen the base, or bring the thing's weight over it"
    return Answer(met, [row], tuple(guesses), step)


# The way in is the way out read the other way: the same path of the thing's room through
# the parts (the reference path check), or a held pocket's way past its lip.
READERS: dict[str, dict[str | None, Reader]] = {
    "reference_fit": {None: _own, "hold": _hold, "way_out": _way_out, "insertion": _way_out,
                      "keep_outs": _keep_outs, "room": _room},
    "fit": {None: _own, **{aspect: _joint(aspect) for aspect in ("lid", "mount", "seat",
                                                                  "hinge")}},
    "heat_limit": {None: _heat},
    "stability": {None: _stability},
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


# The aspects that read the rounding of the thing's edges: a lip reaches over it and the
# thing passes the lip on its way out. Room and keep-outs do not: a rounder edge only
# leaves more room in a pocket cut for a square one.
EDGE_ASPECTS = ("hold", "way_out", "insertion")
# The aspects each general guess counts for; `None` is a proof without aspect. The hold
# margin is what a hold reads; the fit calibration decides every gap but a keep-out's.
GUESS_ASPECTS: dict[str, tuple[str | None, ...]] = {
    "edge_rounding": (*EDGE_ASPECTS, None),
    "hold_margin": ("hold", None),
    "fit_calibration": ("hold", "way_out", "insertion", "room", "lid", "mount", "seat",
                        "hinge", None),
}


def _body_unverified(requirement: Any, checks: list[dict], aspect: str | None = None
                     ) -> list[str]:
    """The sizes of the requirement's reference that are not verified, as the check process
    wrote them into its pocket rows from its own rebuilt copy (`body_unverified`); an
    unknown edge rounding only for an aspect that reads it (or none named)."""
    if getattr(requirement, "kind", None) != "reference_fit":
        return []
    found: list[str] = []
    for row in _pocket_rows(checks, requirement):
        for name in _data(row).get("body_unverified") or []:
            if name == "edge_radius" and aspect not in GUESS_ASPECTS["edge_rounding"]:
                continue
            if name not in found:
                found.append(str(name))
    return found


def _guesses(requirement: Any, answer: Answer, specs: dict, body: list[str],
             aspect: str | None = None) -> list[str]:
    """What a met requirement rests on that is a guess, in words (empty: nothing); the
    general guesses only for the aspects they count for (GUESS_ASPECTS)."""
    found = list(answer.guesses)
    if requirement.provenance == "guessed":
        found.append(f"requirement {requirement.id} is tagged guessed")
    guessed = [name for name in requirement.params
               if specs.get(name, {}).get("provenance") in GUESSED_PARAMS]
    if guessed:
        found.append("guessed sizes " + ", ".join(guessed))
    if body:
        found.append(f"sizes of {requirement.reference} that are not verified: "
                     + ", ".join(body))
    if (getattr(requirement, "fit_class", None) == "hold"
            and aspect in GUESS_ASPECTS["hold_margin"]):
        found.append("the hold margin is a guess")
    if aspect in GUESS_ASPECTS["fit_calibration"] and _clearance_guessed(answer.rows):
        found.append("the fit calibration is assumed")
    if any(_data(row).get("question") for row in answer.rows):
        found.append("it has an open question")
    return found


# Sizes of a declared thing with no parameter, in words; a size name from a component file
# stays as it is.
SIZE_WORDS = {"edge_radius": "edge rounding"}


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
    answer = reader(requirement.kind, proof.aspect)(checks, requirement)
    if not answer.rows:
        return NOT_CHECKED, None, answer.next or "run the checks with the contract"
    if answer.cannot is not None:
        return CANNOT_CHECK, by, answer.cannot
    if answer.met is False:
        return NOT_MET, by, answer.next or f"change the model: {requirement.id} is not met"
    if answer.met is None:
        return QUESTION, by, answer.next or f"settle {requirement.id}: see its question"
    body = _body_unverified(requirement, checks, proof.aspect)
    if not _guesses(requirement, answer, specs, body, proof.aspect):
        return CHECKED, by, None
    if requirement.kind == "heat_limit" or (requirement.kind == "stability" and answer.next):
        return ON_GUESS, by, answer.next
    state, by, step = _on_guess(requirement, answer, body, by, specs, test_pieces)
    return state, by, (f"{step}; {answer.hint}" if answer.hint else step)


def _on_guess(requirement: Any, answer: Answer, body: list[str], by: str, specs: dict,
              test_pieces: Any) -> tuple[str, str, str]:
    """The step of a met requirement that rests on a guess: its test piece, its guessed
    sizes, or the fit gauge."""
    piece = _piece_for(requirement.id, test_pieces)
    if piece is not None:
        return ON_GUESS, by, f"print test piece {piece}"
    names = list(requirement.params) + [name for name in body if name not in requirement.params]
    guessed = [specs[name].get("label", name) for name in names
               if specs.get(name, {}).get("provenance") in GUESSED_PARAMS]
    others = [name for name in body if name not in specs]
    if guessed or others:
        words = guessed + [f"the {SIZE_WORDS.get(name, name)} of {requirement.reference}"
                           for name in others]
        return ON_GUESS, by, "measure " + ", ".join(words)
    if requirement.kind == "stability":
        return ON_GUESS, by, "stand the print with the thing on it and tap its face"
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


def read_joints(use: Any, card: Any, requirements: dict) -> Any:
    """A version written before fits named their joint: where a claim's only fit form names a
    joint and the proof is a fit with none named, the proof is read as that joint, so a lid's
    own snap keeps its tick and pegs offered as the lid get the plain sentence. Never on a
    write by the assistant (`check_use_required`), which must name the joint."""
    if card is None:
        return use
    wanted = {c.id: c for c in card.required + card.optional}
    changed = []
    for item in use.characteristics:
        claim = wanted.get(item.id)
        requirement = requirements.get(item.proof.requirement) if item.proof.requirement else None
        joints = [form.aspect for form in (claim.proof_forms if claim else ())
                  if form.requirement == "fit"]
        if (requirement is not None and requirement.kind == "fit" and item.proof.aspect is None
                and len(joints) == 1 and joints[0] is not None):
            proof = item.proof.model_copy(update={"aspect": joints[0]})
            item = item.model_copy(update={"proof": proof})
        changed.append(item)
    return use.model_copy(update={"characteristics": tuple(changed)})


def contract_rows(use: Any, family: str, checks: list[dict], specs: dict, contract: Any,
                  test_pieces: Any) -> tuple[list[dict], list[dict]]:
    """(characteristics, caveats) of a use brief written as the use contract."""
    from hotend_fit.contract import clip_use_text
    from hotend_fit.kinds import card_for, missing, retired_ids

    requirements = {r.id: r for r in contract.requirements} if contract is not None else {}
    card = card_for(use.kind)
    use = read_joints(use, card, requirements)
    rows = []
    retired = retired_ids(use.kind)
    for item in use.characteristics:
        state, by, step = characteristic_state(item, requirements, checks, specs, test_pieces)
        if item.id in retired:
            # A claim the card now splits: whatever its old proof reads, it is not checked;
            # the card's own claims say what is.
            state, by, step = NOT_CHECKED, f"card:{use.kind}", retired[item.id]
        if step == KEEP_OUTS_UNREAD_STEP and card is not None:
            step = _unread_step(card, item.id) or step
        what, what_cut = clip_use_text(item.what)
        feature, feature_cut = clip_use_text(item.feature)
        proof = item.proof
        why, why_cut = (clip_use_text(proof.cannot_check) if proof.cannot_check is not None
                        else (None, False))
        rows.append({
            "id": item.id, "what": what, "what_cut": what_cut, "feature": feature,
            "feature_cut": feature_cut, "part": item.part,
            "proof": {"kind": proof.kind,
                      "ref": None if proof.cannot_check is not None else getattr(proof, proof.kind),
                      "aspect": proof.aspect, "why": why, "why_cut": why_cut},
            "state": state, "by": by, "next": step})
    caveats = []
    for caveat in use.caveats:
        what, what_cut = clip_use_text(caveat.what)
        why, why_cut = clip_use_text(caveat.accepted) if caveat.accepted else (None, False)
        caveats.append({"id": caveat.id, "what": what, "what_cut": what_cut,
                        "answer": "handled_by" if caveat.handled_by else "accepted",
                        "ref": caveat.handled_by, "why": why, "why_cut": why_cut})
    proven = {item.proof.requirement for item in use.characteristics}
    for requirement in requirements.values():
        if (requirement.kind == "heat_limit" and requirement.place_from == "assumed"
                and requirement.id in proven):
            from hotend_fit.materials import PLACES

            caveats.append({
                "id": f"place_{requirement.id}"[:32], "answer": "accepted", "ref": None,
                "what": f"Where it is used: {PLACES[requirement.place].words}",
                "what_cut": False, "why_cut": False,
                "why": "assumed: the request did not say where it is used"})
    old_shape = any(item.id in retired for item in use.characteristics)
    for gap in missing(use, family, requirements):
        what, what_cut = clip_use_text(gap["what"])
        if gap["item"] == "characteristic" and gap.get("declared"):
            # Declared with a proof the card does not take: its own row says so.
            row = next(row for row in rows if row["id"] == gap["id"])
            row.update({"state": NOT_DECLARED, "by": f"card:{use.kind}",
                        "next": f"prove it by {gap['forms']}: the card does not take this proof"})
        elif gap["item"] == "characteristic" and old_shape:
            # A version written before the card split its claim: what replaced it is not
            # checked yet, with the question a print answers.
            wanted = next(c for c in card.required + card.optional if c.id == gap["id"])
            rows.append({"id": gap["id"], "what": what, "what_cut": what_cut, "feature": None,
                         "feature_cut": False, "part": None, "proof": None,
                         "state": NOT_CHECKED, "by": f"card:{use.kind}",
                         "next": wanted.report})
        elif gap["item"] == "characteristic":
            rows.append({"id": gap["id"], "what": what, "what_cut": what_cut, "feature": None,
                         "feature_cut": False, "part": None, "proof": None,
                         "state": NOT_DECLARED, "by": f"card:{use.kind}",
                         "next": f"declare it, proven by {gap['forms']}"})
        else:
            caveats.append({"id": gap["id"], "what": what, "what_cut": what_cut,
                            "answer": NOT_DECLARED, "ref": None, "why": None, "why_cut": False})
    return rows, caveats


def _unread_step(card: Any, characteristic: str) -> str | None:
    """Unread keep-outs settled by the card's other proof forms for the characteristic."""
    wanted = next((c for c in card.required + card.optional if c.id == characteristic), None)
    if wanted is None:
        return None
    forms = [form.words() for form in wanted.proof_forms if form.aspect != "keep_outs"]
    if wanted.cannot_check_allowed:
        forms.append("cannot_check with why")
    return f"{KEEP_OUTS_UNREAD}; prove it by {' or '.join(forms)}" if forms else None


def open_lines(brief: dict) -> list[str]:
    """One line per characteristic of a use brief that is not checked or measured, for the
    designer's tool answer after every build: `holds_thing on a guess (grip)`."""
    lines = []
    for row in brief.get("characteristics") or []:
        if row["state"] in OPEN_STATES:
            words = WORDS.get(row["state"], row["state"].replace("_", " "))
            # Not declared: what asks for it (the card), not the proof it was given.
            ref = (row.get("by") if row["state"] == NOT_DECLARED
                   else (row.get("proof") or {}).get("ref") or row.get("by"))
            lines.append(f"{row['id']} {words}" + (f" ({ref})" if ref else ""))
    return lines
