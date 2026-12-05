"""The `reference_fit` check: a printed part really fits the real thing it was built around
(docs/PROTOCOL.md sections 3.3 and 4.6).

It reports only when the model made a pocket for a reference, used a bought component or
took a reference fit class by hand; a model without any of these gets no line at all.

Per pocket (`hotend_fit.reference.verify_pocket`, on the solids, with this process's own
copy of the reference):
- no part reaches into the room the thing needs: the clearance holds all round;
- the thing can be put in and taken out along the pocket's direction: nothing but a part
  named `removable` stands in its way (a trapped thing fails);
- a `stretch` fit is in a flexible material, holds at least half of the thing's rim, and
  the lip it is pushed past is not deeper than the material stretches. A stretch fit in a
  rigid material fails with the reason in plain words;
- a `hold` fit is checked as the class it was drawn with, then its lip is read per band of
  the rim (`data.held`); its trapped verdict gives way only to spring cuts at the corners
  whose bend passes at the tightest gap, and a split frame says that what keeps it on is not
  checked unless a fit declares it (`hotend_fit.reference._verify_hold`).

Per component the model used (`hotend_fit.components`), placed where its pocket is:
- no part collides with a feature that stands proud of the body (a button, the camera);
- the maker's keep-out of every feature the model asked for is free of material (fail),
  and a keep-out of a feature it never asked for that is covered is a warning;
- an area of even thickness (a feature's `no_edge`, whether the model asked for the
  feature or not) is covered whole or left whole open by every part: a part that covers
  more than 1 % and less than 99 % of it fails when the area's numbers are proven; when
  they are a guess the feature's question joins the warning below (and the result's
  questions), a question, not a failure;
- when the model relied on a number that is not verified, a warning names it: such a
  model is not fully proven, and the questions in the result say what to check.
"""

from __future__ import annotations

from typing import Any

from ..context import MissingFit
from .base import ERROR, FAIL, PASS, WARN, CheckEnv, CheckResult

ID = "reference_fit"
REFERENCE_CLASSES = ("stretch", "cradle", "hold")
MAX_REACH_MM = 1000.0


def _loose_reference_fits(resolver: Any) -> list[str]:
    """The reference fit classes of clearances the model took without a pocket."""
    if getattr(resolver, "restored", False):
        classes = [str(record.get("fit_class")) for record in resolver.reported_loose]
    else:
        covered = resolver.covered_clearances()
        classes = [record.fit_class for record in resolver.issued if id(record) not in covered]
    return [name for name in classes if name in REFERENCE_CLASSES]


def _crossing(component: Any, feature: Any, name: str, covered: float) -> str:
    percent = max(1, min(99, round(100 * covered)))
    return (f"The edge of an opening crosses the {feature.said_label}, an area of even "
            f"thickness of the {component.said_name}: '{name}' covers {percent} % of it. "
            "Open it whole or cover it whole.")


def _no_edge_results(component: Any, pocket: Any, parts: list,
                     reach: float) -> tuple[list[CheckResult], list[dict]]:
    """The areas of even thickness of the component (a feature's `no_edge`) that the edge
    of an opening crosses: a part covers more than NO_EDGE_OPEN and less than
    NO_EDGE_COVERED of one (design choices; at most or at least passes). Where the area's
    numbers are proven, one failing row per part. Where they are a guess, which proves
    nothing either way, no row: the crossing (returned second) puts the feature's question
    into the component's provenance row and the result's questions."""
    from hotend_fit.components import NO_EDGE_COVERED, NO_EDGE_OPEN

    results: list[CheckResult] = []
    guessed: list[dict] = []
    for feature in component.features.values():
        if feature.no_edge is None:
            continue
        proven = all(datum.proven for datum in feature.no_edge.numbers())
        for name, shape in parts:
            covered = feature.no_edge_cover(pocket.at, shape, reach)
            if covered <= NO_EDGE_OPEN or covered >= NO_EDGE_COVERED:
                continue
            entry = {"feature": feature.id, "pocket": pocket.name, "part": name,
                     "covered": round(covered, 4)}
            if proven:
                results.append(CheckResult(
                    ID, FAIL, ERROR, _crossing(component, feature, name, covered), None,
                    {"kind": "no_edge", "component": component.id, **entry, "proven": True}))
            else:
                guessed.append(entry)
    return results, guessed


def _component_results(component: Any, pockets: list, parts: list, reach: float) -> list[CheckResult]:
    from hotend_fit.components import PROOF_TOLERANCE_MM
    from hotend_fit.reference import OVERLAP_TOLERANCE_MM3, _shared

    results: list[CheckResult] = []
    used = sorted(component.used_features)
    placed = [pocket for pocket in pockets
              if pocket.reference is component.reference and pocket.at is not None]
    data: dict = {"kind": "component", "component": component.id, "used_features": used}
    if not placed:
        results.append(CheckResult(
            ID, WARN, ERROR,
            f"The {component.said_name} was used but never placed with a pocket, so nothing "
            "checks the parts against its buttons, ports and camera. Make a pocket for "
            "`component.reference` and cut or place it.",
            None, {**data, "placed": False}))
    crossed: list[dict] = []
    for pocket in placed:
        collisions, covered_used, covered_other = [], [], []
        for feature in component.features.values():
            solid = feature.solid
            if solid is not None:
                # The feature itself, a hair smaller, so a wall that touches it is contact.
                body = pocket.at * feature._build(feature.body, 1.0, 0.0, -PROOF_TOLERANCE_MM)
                for name, shape in parts:
                    volume, _ = _shared(shape, body)
                    if volume > OVERLAP_TOLERANCE_MM3:
                        collisions.append({"feature": feature.id, "part": name, "volume": volume})
            if feature.keep_outs:
                room = None
                for shape_data in feature.keep_outs:
                    piece = pocket.at * feature._build(shape_data, reach, 0.0, -PROOF_TOLERANCE_MM)
                    room = piece if room is None else room + piece
                for name, shape in parts:
                    volume, _ = _shared(shape, room)
                    if volume > OVERLAP_TOLERANCE_MM3:
                        (covered_used if feature.id in used else covered_other).append(
                            {"feature": feature.id, "part": name, "volume": volume})
        entry = {**data, "placed": True, "pocket": pocket.name, "collisions": collisions,
                 "keep_outs_covered": covered_used, "keep_outs_not_handled": covered_other,
                 "keep_outs_examined": sum(1 for f in component.features.values()
                                           if f.keep_outs)}
        problems, cautions = [], []
        if collisions:
            worst = max(collisions, key=lambda c: c["volume"])
            label = component.features[worst["feature"]].said_label
            problems.append(
                f"'{worst['part']}' collides with the {label} ({worst['volume']:.1f} mm3), "
                "which stands out of the body; cut `feature.opening(ctx)` or "
                "`feature.keep_out()` for it"
                + (f" (and {len(collisions) - 1} more collision(s))" if len(collisions) > 1 else ""))
        if covered_used:
            names = sorted({component.features[c["feature"]].said_label for c in covered_used})
            problems.append(
                f"material is left inside the maker's keep-out of: {', '.join(names)}. "
                "Subtract `feature.keep_out()` from the part there")
        if covered_other:
            names = sorted({component.features[c["feature"]].said_label for c in covered_other})
            cautions.append(
                f"the part covers the maker's keep-out of: {', '.join(names)}, which the "
                "model never asked for; open them or decide that they may be covered")
        if problems:
            status, message = FAIL, f"The parts do not clear the {component.said_name}: " + "; ".join(
                problems + cautions) + "."
        elif cautions:
            status, message = WARN, f"Around the {component.said_name} " + "; ".join(cautions) + "."
        else:
            status = PASS
            message = (f"No part collides with a button, port or camera of the "
                       f"{component.said_name}, and the keep-outs of the features the model "
                       "asked for are free.")
        results.append(CheckResult(ID, status, ERROR, message, None, entry))
        rows, guessed = _no_edge_results(component, pocket, parts, reach)
        results += rows
        crossed += guessed
    # A guessed area an opening's edge crosses is asked about like a feature the model
    # relies on: its question joins the others.
    relied = sorted(set(used) | {crossing["feature"] for crossing in crossed})
    unverified = component.unverified(relied)
    if unverified:
        questions = component.questions(relied)
        crossings = "".join(
            " " + _crossing(component, component.features[c["feature"]], c["part"],
                            c["covered"])[:-len("Open it whole or cover it whole.")]
            + "Its place is a guess, so this is a question, not a failure."
            for c in crossed[:4])
        results.append(CheckResult(
            ID, WARN, ERROR,
            f"Not fully proven: the model relies on {len(unverified)} number(s) of the "
            f"{component.said_name} that are not verified ("
            + ", ".join(sorted({datum.path.split('.')[1] for datum in unverified})[:8])
            + f"). {len(questions)} question(s) for the user say what to check.{crossings}",
            None, {**data, "kind": "provenance", "proven": False,
                   "unverified": [datum.to_json() for datum in unverified[:64]],
                   "questions": questions,
                   **({"no_edge": crossed[:16]} if crossed else {})}))
    else:
        results.append(CheckResult(
            ID, PASS, ERROR,
            f"Every number of the {component.said_name} the model relies on is the maker's own "
            "and verified.",
            None, {**data, "kind": "provenance", "proven": True}))
    return results


def pocket_reports(env: CheckEnv) -> list:
    """The verification of every pocket of this build (`hotend_fit.reference.PocketReport`),
    computed once: the `contract` check reads it for its `reference_fit` requirements."""
    if env.pocket_cache is None:
        resolver = env.ctx.fit
        if isinstance(resolver, MissingFit) or not getattr(resolver, "pockets", None):
            env.pocket_cache = []
        else:
            from hotend_fit.reference import verify_pockets

            env.pocket_cache = verify_pockets(
                [(part.name, part.shape) for part in env.parts], resolver)
            for report in env.pocket_cache:
                _frame_fastening(env, report)
                report.data["body_unverified"] = _body_unverified(resolver, report.pocket)
    return env.pocket_cache


def _body_unverified(resolver: Any, pocket: Any) -> list[str]:
    """The sizes of the pocket's reference that are not verified, read from this process's
    own rebuilt copy: for a declared thing the parameters of its guessed or web sizes (and
    `edge_radius` when its rounding is unknown), for a component the names of its body
    numbers that are not verified, for a reference file whose provenance is not firm its
    name. Empty when every size is verified."""
    from hotend_fit.components.declared import DeclaredThing

    reference = pocket.reference
    for component in (getattr(resolver, "components", None) or {}).values():
        if component.reference is not reference and component.id != reference.name:
            continue
        if isinstance(component, DeclaredThing):
            found = [entry[0] for size, entry in component.resolved.items()
                     if entry is not None and entry[2] in ("guessed", "web")]
            return found + ([] if component.edge_known else ["edge_radius"])
        names = []
        for datum in component._body_numbers():
            if not datum.proven:
                name = datum.path.split(".")[-1]
                if name not in names:
                    names.append(name)
        return names
    if reference.provenance in ("measured", "standard", "verified"):
        return []
    return [reference.name]


# What keeps a split frame on is never shown as checked unless declared.
FRAME_NOT_CHECKED = "what keeps the frame on is not checked by Hotend"


def _frame_fastening(env: CheckEnv, report: Any) -> None:
    """A stiff `hold` whose thing goes in once a frame (a part named `removable`) is off
    says that what keeps the frame on is not checked, unless the model declares a fit
    between a frame part and another part: a `fit` requirement of the contract, or a card's
    joint between them."""
    held = report.data.get("held")
    if not held or held.get("way") != "split_frame":
        return
    frames = set(report.pocket.removable)
    fastened = any(
        requirement.kind == "fit" and frames & set(requirement.between)
        and set(requirement.between) - frames
        for requirement in getattr(env.contract, "requirements", ()))
    if not fastened:
        from .fit_pairs import fit_report

        try:
            found = fit_report(env)
            joints = found.joints if found is not None else []
        except Exception:  # noqa: BLE001 - fit_pairs reports its own failure
            joints = []
        for joint in joints:
            hosts = {joint.hosts.get("a"), joint.hosts.get("b")} - {None}
            if hosts & frames and hosts - frames:
                fastened = True
    report.data["frame_fastening"] = "declared" if fastened else "not_checked"
    if not fastened:
        report.cautions.append(FRAME_NOT_CHECKED)


def reference_questions(ctx: Any, contract: Any = None) -> list[dict]:
    """What a build that was fitted to a reference object must ask its user, whatever the
    contract says (result `questions`):

    - per reference file a pocket was made for: is this the thing, at the size it has in
      the file? A file says what was drawn, not what was printed or bought;
    - per reference whose pockets take a fit class nobody has tried on this printer (a
      guessed clearance): print the ring gauge. Left out when the contract has a
      `reference_fit` requirement for that reference, which asks the same.
    """
    resolver = ctx.fit
    if isinstance(resolver, MissingFit):
        return []
    pockets = list(getattr(resolver, "pockets", None) or [])
    stated = {requirement.reference for requirement in getattr(contract, "requirements", ())
              if getattr(requirement, "kind", "") == "reference_fit"}
    questions: list[dict] = []
    asked: set[str] = set()
    for pocket in pockets:
        reference = pocket.reference
        if reference.name in asked:
            continue
        asked.add(reference.name)
        source = reference.source if isinstance(reference.source, dict) else {}
        if source.get("file"):
            size = " x ".join(f"{value:.1f}" for value in reference.size)
            where = f"the file '{str(source['file']).rsplit('/', 1)[-1]}'"
            if source.get("object"):
                where += f", object '{source['object']}'"
            if source.get("plate") is not None:
                where += f" on plate {source['plate']}"
            scale = source.get("scale")
            scaled = (f" at {100 * float(scale):g} % of the file's size"
                      if isinstance(scale, (int, float)) else "")
            others = int(source.get("objects_in_file") or 1) - 1
            left_out = (f" The file holds {others} more object(s) that are not part of it."
                        if others > 0 else "")
            questions.append({
                "requirement": f"reference_{reference.name}"[:64],
                "text": (f"'{reference.name}' was measured from {where}{scaled}: {size} mm."
                         f"{left_out} Is that the thing you have, at the size you print or "
                         "bought it? Measure its widest width and its height with a caliper "
                         "to confirm."),
                "guessed_params": [],
            })
        guessed = [p for p in pockets if p.reference is reference
                   and "guessed" in (p.clearance.provenance, p.clearance.target_provenance)]
        if guessed and reference.name not in stated:
            first = guessed[0]
            how = ("a gap of" if first.clearance.target >= 0 else "an interference of")
            questions.append({
                "requirement": first.name,
                "text": (f"The {first.fit} fit around '{reference.name}' aims for {how} "
                         f"{abs(first.clearance.target):.2f} mm per side once printed. That "
                         "figure is a guess until it is tried: print the ring gauge and say "
                         "whether the thing goes in the way you want, is too tight or too "
                         "loose."),
                "guessed_params": [],
            })
    return questions


def reference_fit(env: CheckEnv) -> list[CheckResult]:
    resolver = env.ctx.fit
    if isinstance(resolver, MissingFit):
        return []
    pockets = list(getattr(resolver, "pockets", None) or [])
    components = dict(getattr(resolver, "components", None) or {})
    loose = _loose_reference_fits(resolver)
    # When fit_pairs runs it already reports what could not be rebuilt.
    only = env.options.only
    lost = [problem for problem in getattr(resolver, "restore_problems", [])
            if "pocket" in problem or "component" in problem]
    if only is None or "fit_pairs" in only:
        lost = []
    if not (pockets or components or loose or lost):
        return []
    results: list[CheckResult] = []
    parts = [(part.name, part.shape) for part in env.parts]
    for report in pocket_reports(env):
        results.append(CheckResult(ID, report.status, ERROR, report.message, None,
                                   report.to_json()))
    reach = 1.0
    for _, shape in parts:
        reach = max(reach, 2.0 * float(shape.bounding_box().diagonal))
    for component in components.values():
        results += _component_results(component, pockets, parts, min(reach, MAX_REACH_MM))
    for problem in lost:
        results.append(CheckResult(ID, FAIL, ERROR, problem[:1].upper() + problem[1:] + ".",
                                   None, {"kind": "not_rebuilt"}))
    if loose:
        facts = resolver.material
        flexible_needed = "stretch" in loose and not facts.flexible
        named = resolver.material_family or resolver.material_id or "this material"
        results.append(CheckResult(
            ID, FAIL if flexible_needed else WARN, ERROR,
            (f"A stretch fit was taken for a part printed in {named}, which is rigid: it "
             "would crack or never go over the thing. Print it in TPU or use a clearance "
             "class." if flexible_needed else
             f"{len(loose)} reference fit clearance(s) ({', '.join(sorted(set(loose)))}) "
             "were taken from the fit resolver without a pocket, so nothing proves the "
             "thing fits. Use `reference.pocket(...)`."),
            None, {"kind": "unverified", "fit_classes": loose,
                   "material_flexible": facts.flexible}))
    return results
