"""Assemble and plate fit gauges, then turn submitted readings into calibration data."""

from __future__ import annotations

import json
import time
from pathlib import Path
from typing import Any

from .errors import BadRequest
from .print_jobs import keepout_check, nozzle_by_id, unplaced_entries, write_plates


def _gauge_fit_check(placed: list, unplaced: list[dict], nozzle, request):
    """The `plate_fit` check of a gauge: every piece of every gauge lies on a plate."""
    from .checks.base import ERROR, FAIL, PASS, CheckResult

    where = f"{nozzle.role} nozzle" if nozzle.role else f"nozzle {nozzle.id}"
    data = {"nozzle_id": nozzle.id, "placed": len(placed),
            "unplaced": [entry["name"] for entry in unplaced],
            "plates": sorted({p.plate for p in placed}),
            "reach": {"x": list(nozzle.reach.x), "y": list(nozzle.reach.y),
                      "z": list(nozzle.reach.z)},
            "margin": request.margin, "clearance": request.clearance}
    if unplaced:
        return CheckResult(
            "plate_fit", FAIL, ERROR,
            f"{len(unplaced)} gauge piece(s) cannot be placed: {unplaced[0]['reason']}. A "
            "gauge is only a test with all of its pieces on the plate.",
            None, data)
    return CheckResult(
        "plate_fit", PASS, ERROR,
        f"All {len(placed)} gauge pieces lie inside the {where}'s reach.", None, data)


def run_gauge(request, job_dir: Path, timings: dict, result: dict) -> dict:
    from types import SimpleNamespace

    import numpy as np

    from . import prepare, printfacts
    from .context import MissingFit, make_context
    from .parts import PALETTE, NamedPart, load_print_notes
    from .tessellate import tessellate

    settings = request.print_settings
    printer = request.context.printer
    nozzle = nozzle_by_id(printer, request.nozzle_id)
    if nozzle.reach is None:
        raise BadRequest("the nozzle that prints the gauges needs its reach in context.printer")
    ctx = make_context(request.context, job_dir,
                       max_reference_triangles=request.limits.max_reference_triangles)
    if isinstance(ctx.fit, MissingFit):
        raise BadRequest("gauges need the hotend_fit package, which is not installed")
    from hotend_fit.cards import CARDS, restore_cards
    from hotend_fit.cards.base import ABOVE_THE_BED
    from hotend_fit.components import ComponentError, list_components, use_component
    from hotend_fit.reference import ReferenceProblem, parse_direction, restore_pockets

    problems: list[str] = []
    if request.cards is None:
        notes = load_print_notes(job_dir)
        declared = notes.get("fits") or []
        pockets = notes.get("pockets") or []
        if not declared and not pockets:
            raise BadRequest(
                "no feature cards to make gauges of, and no pockets: name them in `cards`, "
                "or put the model.parts.json of a build that used them in the job folder"
            )
        for component_id in notes.get("components", []):
            try:
                use_component(ctx.fit, component_id)
            except ComponentError as exc:
                problems.append(str(exc))
        if notes.get("things"):
            from hotend_fit.components.declared import restore_things

            given = notes.get("thing_params") or {}
            problems += restore_things(ctx.fit, notes["things"], given.get("values") or {},
                                       given.get("specs") or {})
    else:
        unknown = [str(index + 1) for index, ref in enumerate(request.cards)
                   if ref.card not in CARDS and ref.card != "pocket"]
        if unknown:
            # Named by its place in `cards`: the text of the request is not repeated.
            raise BadRequest(
                (f"card {unknown[0]} is not a known card" if len(unknown) == 1 else
                 f"cards {', '.join(unknown)} are not known cards")
                + f"; known: {', '.join(CARDS)}, pocket")
        declared = [
            {"card": ref.card, "name": ref.name or f"{ref.card}_{index + 1}",
             "args": ref.args, "frames": {"a": None, "b": None}}
            for index, ref in enumerate(request.cards) if ref.card != "pocket"
        ]
        pockets = []
        for index, ref in enumerate(request.cards):
            if ref.card != "pocket":
                continue
            args = ref.args
            if not set(args) <= {"reference", "fit", "shape", "direction"} or not isinstance(
                    args.get("reference"), str):
                raise BadRequest("a pocket gauge takes the args reference (a name of "
                                 "context.references or a component id), fit, shape, direction")
            name = args["reference"]
            if name not in ctx.fit.references and name in list_components():
                use_component(ctx.fit, name)
            try:
                direction = list(parse_direction(args.get("direction", "+z")))
            except ReferenceProblem as exc:
                raise BadRequest(str(exc)) from exc
            pockets.append({
                "pocket": ref.name or f"pocket_{index + 1}", "reference": name,
                "fit": args.get("fit", "cradle"), "shape": args.get("shape", "silhouette"),
                "direction": direction, "removable": [], "frame": None, "through": False,
                "spring_lip": None})
    problems += restore_cards(ctx.fit, declared)
    if pockets:
        problems += restore_pockets(ctx.fit, pockets)
    if problems and request.cards is not None:
        raise BadRequest("; ".join(problems))
    result.update({"gauges": [], "plates": [], "unplaced": [], "warnings": list(problems)})

    # One gauge per distinct card: two equal joints are tested by one print.
    started = time.perf_counter()
    seen: set[str] = set()
    pieces: list[NamedPart] = []
    owners: list[tuple[dict, str]] = []
    # Per gauge: its pieces and what says which of their faces are mating faces (the
    # card's fit pairs, or the name of the pocket whose ring it is).
    mating: list[tuple[list[NamedPart], Any]] = []
    for card in ctx.fit.cards:
        key = json.dumps([card.kind, card._args()], sort_keys=True)
        if key in seen:
            continue
        seen.add(key)
        gauge = card.gauge_set()
        entry = {
            "card": card.kind, "name": card.name, "args": card._args(), "parts": [],
            "size": [round(v, 3) for v in gauge.size],
            "dimensions": gauge.dimensions,
            "clearances": [
                {"pair": pair.name, "fit_class": pair.clearance.fit_class,
                 "gap": round(pair.clearance.gap, 6), "provenance": pair.clearance.provenance}
                for pair in gauge.fits
            ],
        }
        for half, shape in zip((card.half_a, card.half_b), gauge.parts.values(), strict=True):
            name = f"{card.name}.{half}"
            entry["parts"].append(name)
            for dimension in entry["dimensions"]:
                if dimension["half"] == half:
                    dimension["object"] = name
            pieces.append(NamedPart(f"g{len(pieces)}", shape, PALETTE[len(result["gauges"])
                                                                      % len(PALETTE)]))
            owners.append((entry, name))
        mating.append((pieces[-2:], gauge.fits))
        result["gauges"].append(entry)
    # One gauge per distinct pocket: a ring the thing must drop through (a clearance fit)
    # or a band of the pocket's rim that must stretch over it (a stretch fit).
    for pocket in ctx.fit.pockets:
        key = json.dumps(["pocket", pocket._args()], sort_keys=True)
        if key in seen:
            continue
        seen.add(key)
        gauge = pocket.gauge_set()
        name = f"{pocket.name}.ring"
        entry = {
            "card": "pocket", "name": pocket.name, "args": pocket._args(), "parts": [name],
            "size": [round(v, 3) for v in gauge.size],
            "dimensions": gauge.dimensions,
            "clearances": [{"pair": pocket.name, "fit_class": pocket.fit,
                            "gap": round(pocket.clearance.gap, 6),
                            "provenance": pocket.clearance.provenance}],
        }
        for dimension in entry["dimensions"]:
            dimension["object"] = name
            # The ring's inside is its mating face and rises from the bed, where the
            # first layers print wide: the caliper belongs above them.
            if not dimension["what"].endswith(ABOVE_THE_BED):
                dimension["what"] += ABOVE_THE_BED
        pieces.append(NamedPart(f"g{len(pieces)}", gauge.parts["gauge_ring"],
                                PALETTE[len(result["gauges"]) % len(PALETTE)]))
        owners.append((entry, name))
        mating.append((pieces[-1:], pocket.name))
        result["gauges"].append(entry)
    timings["gauges_s"] = round(time.perf_counter() - started, 3)

    started = time.perf_counter()
    tessellation = tessellate(pieces, request.limits.max_triangles)
    timings["tessellate_s"] = round(time.perf_counter() - started, 3)
    facts: dict[str, dict] = {}
    family = printfacts.family_token(request.context.material)
    if settings:
        material = request.context.material
        limit = (material.max_overhang_deg if material and material.max_overhang_deg
                 else prepare.DEFAULT_MAX_OVERHANG_DEG)
        fits: dict[str, prepare.PartFit] = {}
        for members, source in mating:
            if isinstance(source, str):
                # A pocket's ring: its inside, the wall around the hole in its foot, is
                # what the thing must pass or stretch.
                ring = members[0]
                fits[ring.name] = prepare.PartFit(faces=dict.fromkeys(
                    printfacts.faces_on_inner_loops(ring.shape), source))
            else:
                fits.update(prepare.fit_features(
                    members, SimpleNamespace(declared_fits=source, cards=[])))
        for piece, (entry, name) in zip(pieces, owners, strict=True):
            mesh = tessellation.meshes[piece.name]
            geometry = prepare.PartGeometry(piece, mesh if len(mesh.triangles) else None)
            # A gauge half is drawn the way it is printed: +Z away from the bed.
            facts[name] = printfacts.piece_facts(
                geometry, mesh, (0.0, 0.0, 1.0), limit, fits.get(piece.name))
            entry.setdefault("facts", {})[name] = facts[name]
            if facts[name]["fit_at_bed"]:
                # Whatever the card's own text says: a piece measured as having a mating
                # face that rises from the bed is never to be measured at the bed.
                for dimension in entry["dimensions"]:
                    if (dimension.get("object") == name
                            and not dimension["what"].endswith(ABOVE_THE_BED)):
                        dimension["what"] += ABOVE_THE_BED
        result["stage"] = request.stage
        result["facts"] = printfacts.plate_facts(family, [facts[name] for _, name in owners])
    if request.stage == "orient":
        return result  # the facts only: nothing is laid out and no file is written
    items = []
    for piece, (_entry, name) in zip(pieces, owners, strict=True):
        # A gauge half is drawn lying on the bed already; it is only set at the origin.
        moved, mesh, translation = prepare.turned_part(
            piece, tessellation.meshes[piece.name], np.eye(3))
        size = tuple(float(v) for v in tuple(moved.shape.bounding_box().size))
        items.append(prepare.Item(
            name=name, part=name, copy=1, shape=moved.shape, mesh=mesh, color=piece.color,
            rotation=np.eye(3), translation=translation, size=size, nozzle=nozzle,
        ))
    placed, unplaced = prepare.lay_out(items, request.gap, request.margin, request.clearance,
                                       request.keepouts, request.anchor)
    result["unplaced"] = unplaced_entries(unplaced, settings)
    if unplaced:
        result["warnings"].append(
            f"{len(unplaced)} gauge piece(s) fit no plate: "
            + "; ".join(f"{u['name']}: {u['reason']}" for u in unplaced[:3])
        )
    if settings:
        # A gauge tests a fit with all of its pieces: one that found no place fails the
        # job, so that a plate without it is never taken for the gauge.
        checks = [_gauge_fit_check(placed, unplaced, nozzle, request)]
        if request.keepouts:
            checks.append(keepout_check(placed, request))
        result["checks"] = [check.to_json() for check in checks]
        if any(check.status != "pass" for check in checks):
            result["status"] = "check_error"
    result["plates"] = write_plates(placed, printer, request, job_dir, result, timings,
                                     facts if settings else None, family)
    return result


def run_calibrate(request, job_dir: Path, timings: dict, result: dict) -> dict:
    from .context import resolve_inside

    try:
        from hotend_fit.calibration import (
            CalibrationError,
            calibrate_from_gauge,
            table_json,
        )
    except ImportError as exc:
        raise BadRequest("calibration needs the hotend_fit package") from exc
    printer, material = request.context.printer, request.context.material
    if printer is None or material is None:
        raise BadRequest("context.printer (with its nozzles) and context.material say "
                         "which calibration entry the readings belong to")
    nozzle = nozzle_by_id(printer, request.nozzle_id)
    path = (resolve_inside(job_dir, request.context.calibration_path,
                           "context.calibration_path")
            if request.context.calibration_path else None)
    try:
        table, changes = calibrate_from_gauge(
            path, [reading.model_dump() for reading in request.readings],
            measured_at=request.measured_at, printer_id=printer.id, material=material.id,
            nozzle_id=nozzle.id, nozzle_diameter=nozzle.diameter,
        )
    except CalibrationError as exc:
        raise BadRequest(str(exc)) from exc
    result["table"] = table_json(table)
    result["changes"] = changes
    entry = table.find(material.id, nozzle.id)
    result["entry_provenance"] = entry.provenance
    return result
