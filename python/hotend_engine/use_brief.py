"""The brief of a build: the script's `USE` (what the product is for and what it needs) as the
result carries it under `use_brief` (docs/PROTOCOL.md section 3.3).

Guarantees:
- Built from the validated declaration only (`hotend_fit.contract.UseBrief`); a script without
  `USE` has no brief, and its result no `use_brief` key.
- Every text is the declaration's, cut at `MAX_USE_TEXT` characters, with whether it was cut.
- No need is shown as met without a check, and none as plainly met: `grips` is read from the
  contract row of a `hold` requirement for `holds`, `removable` from the pocket row for
  `holds`, each at most `met_on_guess` (the hold's margin is a guess; spring cuts whose bend
  passes only as drawn make `removable` a `question`); a need no check reads,
  or whose check did not run, is `not_checked`, and one whose check ran but found nothing
  to read in the model `no_check`. `by` names the row that decided it.
- `material` is the entry for the family of the build's material (the request's), `None` when
  USE gives none for it; `family` is that family, `None` when the request names no material.
  `built` is how the build holds the thing (`stretch`, `spring_cuts`, `split_frame` or
  `none`) when the build made a pocket for `holds`, else `None`; `frame_fastening` is
  `not_checked` when a split frame's fastening is not declared, else `None`.
"""

from __future__ import annotations

from typing import Any

# The states of a need (the core's `USE_STATES`).
NOT_CHECKED = "not_checked"
MET_ON_GUESS = "met_on_guess"
NOT_MET = "not_met"
QUESTION = "question"
NO_CHECK = "no_check"


def _data(row: dict) -> dict:
    data = row.get("data")
    return data if isinstance(data, dict) else {}


def _hold_row(holds: str | None, checks: list[dict]) -> dict | None:
    """The contract row of a `hold` requirement for `holds`."""
    for row in checks:
        data = _data(row)
        if (row.get("id") == "contract" and data.get("requirement_kind") == "reference_fit"
                and data.get("fit_class") == "hold"
                and (data.get("hold") or {}).get("reference") == holds):
            return row
    return None


def _pocket_rows(holds: str | None, checks: list[dict]) -> list[dict]:
    """The pocket rows of the `reference_fit` check for `holds`, hold pockets first."""
    rows = [row for row in checks if row.get("id") == "reference_fit"
            and _data(row).get("kind") == "pocket" and _data(row).get("reference") == holds]
    return sorted(rows, key=lambda row: _data(row).get("fit_class") != "hold")


def _grips(holds: str | None, checks: list[dict]) -> tuple[str, str | None]:
    row = _hold_row(holds, checks) if holds else None
    if row is None:
        return NO_CHECK, None
    data = _data(row)
    by = f"contract:{data.get('requirement')}"
    met = data.get("met")
    return (MET_ON_GUESS if met is True else NOT_MET if met is False else QUESTION), by


def _removable(holds: str | None, checks: list[dict]) -> tuple[str, str | None]:
    rows = _pocket_rows(holds, checks) if holds else []
    if not rows:
        return NO_CHECK, None
    data = _data(rows[0])
    name = data.get("pocket")
    held = data.get("held")
    if not isinstance(held, dict):
        clear = data.get("path_clear")
        state = MET_ON_GUESS if clear is True else NOT_MET if clear is False else NO_CHECK
        return state, f"pocket:{name}"
    way = held.get("way")
    by = f"pocket:{name}/{way}"
    if way == "split_frame":
        return MET_ON_GUESS, by
    if way in ("stretch", "spring_cuts"):
        bound = held.get("bound") or {}
        ok = bound.get("ok")
        if ok is None and bound.get("state") == "not_decided":
            # The bend passes as drawn but not at the tightest gap: never met on a guess.
            return QUESTION, by
        return (MET_ON_GUESS if ok is True else NOT_MET if ok is False else NO_CHECK), by
    return NOT_MET, by


def _built(holds: str | None, checks: list[dict]) -> tuple[str | None, bool]:
    """How the build holds the thing, and whether a split frame's fastening is unchecked."""
    rows = _pocket_rows(holds, checks) if holds else []
    if not rows:
        return None, False
    data = _data(rows[0])
    held = data.get("held")
    if not isinstance(held, dict):
        return "none", False
    return held.get("way"), data.get("frame_fastening") == "not_checked"


def use_brief(use: Any, material: Any, checks: list[dict] | None = None,
              specs: dict | None = None, contract: Any = None, test_pieces: Any = None) -> dict:
    """The `use_brief` of a result, from a validated USE, the request's material and the
    result's check rows (as JSON). For a USE written as the use contract it carries the
    `characteristics` and `caveats` (`hotend_engine.use_contract`), read with the script's
    PARAMS specs, CONTRACT and TEST_PIECES."""
    from hotend_fit.contract import clip_use_text
    from hotend_fit.materials import material_facts

    rows = checks or []
    family = material_facts(material).family if material is not None else ""
    purpose, purpose_cut = clip_use_text(use.purpose) if use.purpose is not None else (None, False)
    entry = use.material.get(family) if family else None
    chosen = None
    if entry is not None:
        why, why_cut = clip_use_text(entry.why)
        chosen = {"way": entry.way, "why": why, "why_cut": why_cut}
    ran = {row.get("id") for row in rows}
    needs = []
    for need in use.needs:
        state, by = NOT_CHECKED, None
        if need == "grips" and "contract" in ran:
            state, by = _grips(use.holds, rows)
        elif need == "removable" and "reference_fit" in ran:
            state, by = _removable(use.holds, rows)
        needs.append({"need": need, "state": state, "by": by})
    built, frame_unchecked = _built(use.holds, rows)
    characteristics, caveats = [], []
    if use.is_contract:
        from .use_contract import contract_rows

        characteristics, caveats = contract_rows(use, family, rows, specs or {}, contract,
                                                 test_pieces)
    return {
        "kind": use.kind,
        "purpose": purpose,
        "purpose_cut": purpose_cut,
        "holds": use.holds,
        "needs": needs,
        "family": family or None,
        "material": chosen,
        "families": list(use.material),
        "sources": list(use.sources),
        "built": built,
        "frame_fastening": NOT_CHECKED if frame_unchecked else None,
        "characteristics": characteristics,
        "caveats": caveats,
    }
