"""Orient finished solids, lay out print plates and emit the requested files.

Build-time orientation and standalone preparation share the same choices.
Calibration uses the same nozzle, keep-out and plate output routines below.
"""

from __future__ import annotations

import time
from pathlib import Path
from typing import Any

from .errors import BadRequest

PLATES_DIR = "plates"
BED_COLOR = "#e4e4e8"


def nozzle_by_id(printer, nozzle_id: int | None):
    """The nozzle a request names (default: the main one). Raises BadRequest."""
    if printer is None or not printer.nozzles:
        raise BadRequest("context.printer with its nozzles is needed to lay out a plate")
    if nozzle_id is None:
        return printer.main_nozzle
    for nozzle in printer.nozzles:
        if nozzle.id == nozzle_id:
            return nozzle
    raise BadRequest(
        f"the printer has no nozzle with id {nozzle_id}; it has: "
        f"{', '.join(str(n.id) for n in printer.nozzles)}"
    )


def _bed_mesh(low, high):
    """A flat sheet at z = 0 over the reach of the nozzles, drawn under the parts."""
    import numpy as np

    from .tessellate import PartMesh

    corners = np.array([[low[0], low[1], 0.0], [high[0], low[1], 0.0],
                        [high[0], high[1], 0.0], [low[0], high[1], 0.0]])
    outline = np.stack([corners, np.roll(corners, -1, axis=0)], axis=1)
    return PartMesh("bed", BED_COLOR, "/bed", corners, np.tile([0.0, 0.0, 1.0], (4, 1)),
                    np.array([[0, 1, 2], [0, 2, 3]]), np.zeros(2, dtype=np.int64), outline, False)


def keepout_check(placed: list, request):
    """The `keepout` check: no piece, grown by the clearance, touches a keep-out zone. The
    layout keeps pieces out of the zones, so a failure here is a fault of the layout; it
    is checked from the final boxes all the same, and it blocks."""
    from . import prepare
    from .checks.base import ERROR, FAIL, PASS, CheckResult

    collisions = [
        {"piece": p.item.name, "plate": p.plate, "zone": zone}
        for p in placed
        for zone in prepare.touched_zones(p.low[:2], p.high[:2], p.clearance,
                                          request.keepouts)
    ]
    zones = [{"id": zone.id, "min": list(zone.min), "max": list(zone.max)}
             for zone in request.keepouts]
    count = len(request.keepouts)
    return CheckResult(
        "keepout", FAIL if collisions else PASS, ERROR,
        (f"{len(collisions)} piece(s) lie on a part of the bed that must stay free. Lay the "
         "plate out again." if collisions else
         f"Every piece and its brim stay clear of the {count} part(s) of the bed that must "
         "stay free."),
        None, {"clearance": request.clearance, "zones": zones, "collisions": collisions},
    )


def unplaced_entries(unplaced: list[dict], settings: bool) -> list[dict]:
    """The `unplaced` list of a result. The one-word `cause` goes only to a caller of the
    print settings interface; a caller from before it would refuse the unknown key."""
    if settings:
        return unplaced
    return [{key: value for key, value in entry.items() if key != "cause"}
            for entry in unplaced]


def write_plates(placed: list, printer, request, job_dir: Path, result: dict,
                  timings: dict, facts: dict | None = None,
                  family: str | None = None) -> list[dict]:
    """Write every plate's 3MF and views; returns the `plates` list of the result. With
    `facts` (piece name -> print facts) every plate also says how it was laid out and
    carries the facts of its pieces, in the order of its items."""
    from . import printfacts
    from .export import write_plate_3mf
    from .plate3mf import PlateFileError, check_names
    from .render import render_thumbnails, render_view

    if request.threemf:
        # Piece names are the one text that reaches a plate file, and the slicer copies
        # them on. A name outside the fixed pattern stops the job before any plate exists.
        try:
            check_names([p.item.name for p in placed])
        except PlateFileError as exc:
            raise BadRequest(str(exc)) from exc
    reaches = [n.reach for n in printer.nozzles if n.reach is not None]
    low = (min(r.x[0] for r in reaches), min(r.y[0] for r in reaches))
    high = (max(r.x[1] for r in reaches), max(r.y[1] for r in reaches))
    count = max((p.plate for p in placed), default=0)
    plates = []
    timings["export_s"] = timings["views_s"] = 0.0
    if request.thumbnail_color is not None:
        timings["thumbnails_s"] = 0.0
    for number in range(1, count + 1):
        members = [p for p in placed if p.plate == number]
        folder = job_dir / PLATES_DIR / str(number)
        folder.mkdir(parents=True, exist_ok=True)
        plate: dict[str, Any] = {
            "index": number, "items": [p.to_json() for p in members],
            "size": [high[0] - low[0], high[1] - low[1]],
        }
        if facts is not None:
            plate["layout"] = {
                # The room this plate kept: smaller than the request's for a supported
                # piece laid out alone with its brim's room only (prepare.lay_out).
                "clearance": members[0].clearance, "margin": request.margin,
                "anchor": request.anchor,
                "offset": [round(v, 6) for v in members[0].offset],
            }
            plate["facts"] = printfacts.plate_facts(
                family, [facts[p.item.name] for p in members])
        if request.threemf:
            started = time.perf_counter()
            # Names and shapes only: a plate file carries no colour (see plate3mf).
            try:
                notes = write_plate_3mf(
                    [(p.item.name, p.shape) for p in members], folder / "plate.3mf")
            except PlateFileError as exc:
                raise BadRequest(f"plate {number}: {exc}") from exc
            result["warnings"] += [f"plate {number}: {note}" for note in notes]
            plate["threemf"] = f"{PLATES_DIR}/{number}/plate.3mf"
            timings["export_s"] += time.perf_counter() - started
        views = list(dict.fromkeys(request.views))
        meshes = [p.mesh for p in members if p.mesh is not None]
        if views and meshes:
            started = time.perf_counter()
            (folder / "views").mkdir(exist_ok=True)
            top = max(max(p.high[2] for p in members), 1.0)
            box = ((low[0], low[1], 0.0), (high[0], high[1], top))
            note = (f"plate {number} of {count}, bed {high[0] - low[0]:g} x "
                    f"{high[1] - low[1]:g} mm")
            for mesh in meshes:
                mesh.manifold()
            plate["views"] = {}
            for view in views:
                shown = meshes if view == "bottom" else [_bed_mesh(low, high), *meshes]
                png = render_view(shown, view, tuple(request.view_size), box, note)
                (folder / "views" / f"{view}.png").write_bytes(png)
                plate["views"][view] = f"{PLATES_DIR}/{number}/views/{view}.png"
            timings["views_s"] += time.perf_counter() - started
        if request.thumbnail_color is not None and meshes:
            started = time.perf_counter()
            (folder / "thumbnails").mkdir(exist_ok=True)
            plate["thumbnails"] = {}
            pictures = render_thumbnails(meshes, request.thumbnail_color)
            for name, png in pictures.items():
                (folder / "thumbnails" / f"{name}.png").write_bytes(png)
                plate["thumbnails"][name] = f"{PLATES_DIR}/{number}/thumbnails/{name}.png"
            timings["thumbnails_s"] += time.perf_counter() - started
        plates.append(plate)
    timings["export_s"] = round(timings["export_s"], 3)
    timings["views_s"] = round(timings["views_s"], 3)
    if "thumbnails_s" in timings:
        timings["thumbnails_s"] = round(timings["thumbnails_s"], 3)
    return plates


def _restore_fits(ctx, notes: dict) -> None:
    from .context import MissingFit

    if notes.get("fits") and not isinstance(ctx.fit, MissingFit):
        ctx.fit.restore({"cards": notes["fits"], "loose": []})


def _asked_orientations(orientations: dict) -> dict[str, tuple]:
    """The `up` of each part a request asks for (`orientations`). Raises BadRequest."""
    if not orientations:
        return {}
    from pydantic import ValidationError

    from hotend_fit.contract import describe_errors, parse_print

    try:
        return {name: hint.vector for name, hint in parse_print(orientations).parts.items()}
    except ValidationError as exc:
        raise BadRequest(f"orientations is not valid: {describe_errors(exc)}") from exc


def _choose_orientations(parts, tessellation, nozzles, asked, preferred_by_model, features,
                         limit, room, pinned, facts, *, preferred_height_mm=None,
                         checked_walls=None):
    """The orient stage of print preparation, shared by `prepare` and a build's `orient`:
    part name -> (mesh, chosen orientation, print facts of one piece or None). `room` is the
    margin plus the clearance; `facts` asks for the print facts."""
    from . import prepare, printfacts

    chosen = {}
    for part in parts:
        mesh = tessellation.meshes[part.name]
        preferred, by = None, None
        if part.name in asked:
            preferred, by = asked[part.name], "the request"
        elif part.name in preferred_by_model:
            preferred, by = preferred_by_model[part.name], "the model"
        geometry = prepare.PartGeometry(part, mesh if len(mesh.triangles) else None)
        # The clearance is room the piece needs too: an orientation that only fits the
        # reach without it is not one that prints with its brim.
        choice = prepare.choose_orientation(
            geometry, limit, features.get(part.name), preferred, by,
            nozzles[part.name].reach.size, room, pinned, preferred_height_mm,
        )
        piece = (printfacts.piece_facts(geometry, mesh, choice.up, limit,
                                        features.get(part.name), choice.measures,
                                        checked_wall=(checked_walls or {}).get(part.name))
                 if facts else None)
        chosen[part.name] = (mesh, choice, piece)
    return chosen


def build_orient(options, context, parts, tessellation, ctx, model, *, checks=()) -> tuple[list, dict]:
    """A build's orient stage (`BuildRequest.orient`): the `orientations` and `facts` a
    `prepare` request of stage `orient`, clearance 0, every part on the main nozzle, would
    answer with."""
    from . import prepare, printfacts

    names = [part.name for part in parts]
    for field_name in ("copies", "orientations"):
        unknown = [name for name in getattr(options, field_name) if name not in names]
        if unknown:
            raise BadRequest(f"orient.{field_name} names unknown part(s) {', '.join(unknown)}")
    if sum(options.copies.get(name, 1) for name in names) > prepare.MAX_INSTANCES:
        raise BadRequest(f"a preparation holds at most {prepare.MAX_INSTANCES} pieces")
    asked = _asked_orientations(options.orientations)
    nozzle = nozzle_by_id(context.printer, None)
    if nozzle.reach is None:
        raise BadRequest("every nozzle that prints a part needs its reach in context.printer")
    material = context.material
    limit = (material.max_overhang_deg if material and material.max_overhang_deg
             else prepare.DEFAULT_MAX_OVERHANG_DEG)
    hints = model.print_hints.parts if model.print_hints else {}
    by_model = {name: tuple(float(c) for c in hint.vector) for name, hint in hints.items()}
    # Only the worker's own checks on these exact meshes. A contract, a saved
    # result or a later prepare request cannot supply a wall measurement.
    checked_walls = {row.part: row.data["thinnest"] for row in checks
                     if row.id == "min_wall" and row.status in ("pass", "warn", "fail")
                     and isinstance(row.data.get("thinnest"), float)}
    chosen = _choose_orientations(parts, tessellation, {name: nozzle for name in names}, asked,
                                  by_model, prepare.fit_features(parts, ctx.fit), limit,
                                  options.margin, False, True, checked_walls=checked_walls,
                                  preferred_height_mm=context.printer.preferred_height_mm)
    orientations, pieces = [], []
    for part in parts:
        _mesh, choice, piece = chosen[part.name]
        copies = options.copies.get(part.name, 1)
        entry = choice.to_json()
        entry.update({"copies": copies, "nozzle_id": nozzle.id, "facts": piece})
        orientations.append(entry)
        pieces += [piece] * copies
    return orientations, printfacts.plate_facts(printfacts.family_token(material), pieces)


def run_prepare(request, job_dir: Path, timings: dict, result: dict) -> dict:
    from . import prepare, printfacts
    from .checks import has_blocking_failure
    from .checks.base import ERROR, FAIL, PASS, WARN, WARNING, CheckResult
    from .checks.orientation import judge_bed_contact, judge_overhangs
    from .context import make_context
    from .parts import load_parts, load_print_notes, select_parts
    from .tessellate import tessellate

    parts = select_parts(load_parts(job_dir), request.parts)
    names = [part.name for part in parts]
    # The print settings interface: the facts the rules read, and a layout in two passes.
    settings = request.print_settings
    pinned = request.stage == "plate"
    lays_out = request.stage != "orient"
    if pinned:
        loose = [name for name in names if name not in request.orientations]
        if loose:
            raise BadRequest(
                f"stage \"plate\" lays out orientations that were chosen before, but "
                f"orientations gives none for {', '.join(loose)}; pass the `up` of every "
                "part from the \"orient\" result")
    for field_name in ("copies", "nozzles", "orientations"):
        unknown = [name for name in getattr(request, field_name) if name not in names]
        if unknown:
            raise BadRequest(f"{field_name} names unknown part(s) {', '.join(unknown)}; "
                             f"the plate has: {', '.join(names)}")
    if sum(request.copies.get(name, 1) for name in names) > prepare.MAX_INSTANCES:
        raise BadRequest(f"a preparation holds at most {prepare.MAX_INSTANCES} pieces")
    asked = _asked_orientations(request.orientations)
    printer, material = request.context.printer, request.context.material
    nozzles = {name: nozzle_by_id(printer, request.nozzles.get(name)) for name in names}
    if any(nozzle.reach is None for nozzle in nozzles.values()):
        raise BadRequest("every nozzle that prints a part needs its reach in context.printer")
    ctx = make_context(request.context, job_dir, references=False)
    notes = load_print_notes(job_dir)
    _restore_fits(ctx, notes)

    started = time.perf_counter()
    tessellation = tessellate(parts, request.limits.max_triangles)
    timings["tessellate_s"] = round(time.perf_counter() - started, 3)

    started = time.perf_counter()
    limit = (material.max_overhang_deg if material and material.max_overhang_deg
             else prepare.DEFAULT_MAX_OVERHANG_DEG)
    features = prepare.fit_features(parts, ctx.fit)
    result.update({"orientations": [], "plates": [], "unplaced": [], "checks": [],
                   "warnings": []})
    family = printfacts.family_token(material)
    part_facts: dict[str, dict] = {}
    if notes.get("fits_left_out"):
        result["warnings"].append(
            "The build left its feature cards out of model.parts.json, so the fit faces "
            "were not weighed when the orientations were chosen."
        )
    items, checks, turned = [], [], {}
    flexible = None
    if material is not None:
        from hotend_fit.materials import material_facts

        facts = material_facts(material)
        flexible = facts if facts.nozzle == "direct_drive" else None
    chosen = _choose_orientations(parts, tessellation, nozzles, asked,
                                  notes.get("orientations", {}), features, limit,
                                  request.margin + request.clearance, pinned, settings,
                                  preferred_height_mm=printer.preferred_height_mm)
    for part in parts:
        mesh, choice, piece = chosen[part.name]
        nozzle = nozzles[part.name]
        moved, moved_mesh, translation = prepare.turned_part(part, mesh, choice.rotation)
        turned[part.name] = (moved, moved_mesh, choice)
        copies = request.copies.get(part.name, 1)
        size = tuple(float(v) for v in tuple(moved.shape.bounding_box().size))
        for copy in range(1, copies + 1):
            items.append(prepare.Item(
                name=part.name if copies == 1 else f"{part.name}.{copy}", part=part.name,
                copy=copy, shape=moved.shape, mesh=moved_mesh, color=part.color,
                rotation=choice.rotation, translation=translation, size=size, nozzle=nozzle,
            ))
        entry = choice.to_json()
        entry.update({"copies": copies, "nozzle_id": nozzle.id})
        if settings:
            part_facts[part.name] = entry["facts"] = piece
        result["orientations"].append(entry)
    placed, unplaced = [], []
    if lays_out:
        placed, unplaced = prepare.lay_out(items, request.gap, request.margin,
                                           request.clearance, request.keepouts, request.anchor,
                                           supports_room=request.supports_room)
    result["unplaced"] = unplaced_entries(unplaced, settings)
    if settings:
        result["stage"] = request.stage
        # Every piece of the preparation, copies included, in the order of `orientations`.
        result["facts"] = printfacts.plate_facts(
            family, [part_facts[item.part] for item in items])
    timings["prepare_s"] = round(time.perf_counter() - started, 3)

    # The checks of the plate: every part judged the way it will be printed.
    for part in parts:
        moved, moved_mesh, choice = turned[part.name]
        how = prepare.how_printed(choice.up)
        usable = moved_mesh if len(moved_mesh.triangles) else None
        checks.append(judge_overhangs(material, moved, usable, how))
        checks.append(judge_bed_contact(material, moved, usable, how))
        measures = choice.measures
        if part.name in features:
            troubled = measures["fit_overhang"] >= prepare.SUPPORT_NOTE_MM2
            weak = bool(measures["weak_snaps"])
            said = []
            if troubled:
                said.append(f"about {measures['fit_overhang']:.0f} mm2 of its mating faces "
                            "would print on support and may not keep their fit")
            if weak:
                said.append("its snap rails stand upright, across the layers, which is "
                            "their weaker direction; push the parts together gently")
            checks.append(CheckResult(
                "fit_orientation", WARN if said else PASS, WARNING,
                (f"Printed {how}, " + " and ".join(said) + "." if said else
                 f"Printed {how}, no mating face needs support and no snap is printed "
                 "across its layers."),
                part.name,
                {"fit_overhang": measures["fit_overhang"], "fit_faces": measures["fit_faces"],
                 "weak_snaps": measures["weak_snaps"]},
            ))
        mine = [p for p in placed if p.item.part == part.name]
        missing = [u for u in unplaced if u["part"] == part.name]
        nozzle = nozzles[part.name]
        where = f"{nozzle.role} nozzle" if nozzle.role else f"nozzle {nozzle.id}"
        if flexible is not None:
            # A flexible filament is fed only by the direct-drive main nozzle.
            main = printer.main_nozzle
            on_main = main is not None and nozzle.id == main.id
            checks.append(CheckResult(
                "material_nozzle", PASS if on_main else FAIL, ERROR,
                (f"'{part.name}' is printed in {flexible.family} on the {where}, the "
                 "direct-drive nozzle that feeds flexible filament."
                 if on_main else
                 f"'{part.name}' is given to the {where}, but {flexible.family} is flexible "
                 "and prints only on the main, direct-drive nozzle. Give the part to the "
                 "main nozzle."),
                part.name,
                {"nozzle_id": nozzle.id, "main_nozzle_id": None if main is None else main.id,
                 "material_family": flexible.family, "rule": flexible.nozzle,
                 "provenance": flexible.provenance},
            ))
        if not lays_out:
            continue  # where a piece lies is the business of the "plate" pass
        data = {"nozzle_id": nozzle.id, "placed": len(mine), "unplaced": len(missing),
                "plates": sorted({p.plate for p in mine}),
                "reach": {"x": list(nozzle.reach.x), "y": list(nozzle.reach.y),
                          "z": list(nozzle.reach.z)}, "margin": request.margin}
        # With a clearance the piece must keep it, and the margin, to the edge of the reach.
        keep = 0.0
        if settings:
            data["clearance"] = request.clearance
            keep = request.clearance + request.margin
        if missing:
            checks.append(CheckResult(
                "plate_fit", FAIL, ERROR,
                f"'{part.name}' cannot be placed: {missing[0]['reason']}. "
                "Check the orientation or choose a nozzle with more reach.",
                part.name, data,
            ))
        else:
            inside = all(
                p.low[0] >= nozzle.reach.x[0] + keep - 1e-6
                and p.high[0] <= nozzle.reach.x[1] - keep + 1e-6
                and p.low[1] >= nozzle.reach.y[0] + keep - 1e-6
                and p.high[1] <= nozzle.reach.y[1] - keep + 1e-6
                for p in mine
            )
            pieces = "It lies" if len(mine) == 1 else f"All {len(mine)} copies lie"
            checks.append(CheckResult(
                "plate_fit", PASS if inside else FAIL, ERROR,
                f"{pieces} inside the {where}'s reach"
                + (f", on plates {', '.join(str(n) for n in data['plates'])}."
                   if len(data["plates"]) > 1 else "."),
                part.name, data,
            ))
    plate_count = max((p.plate for p in placed), default=0)
    if plate_count > 1:
        result["warnings"].append(
            f"The pieces do not fit on one plate: they are split over {plate_count} plates "
            f"(with {request.gap:g} mm between pieces)."
        )
    if unplaced:
        result["warnings"].append(
            f"{len(unplaced)} piece(s) fit no plate and were left out: "
            + "; ".join(f"{u['name']}: {u['reason']}" for u in unplaced[:3])
            + ("; ..." if len(unplaced) > 3 else "")
        )
    if lays_out:
        if settings and request.keepouts:
            checks.append(keepout_check(placed, request))
        result["plates"] = write_plates(
            placed, printer, request, job_dir, result, timings,
            {p.item.name: part_facts[p.item.part] for p in placed} if settings else None,
            family)
    result["checks"] = [check.to_json() for check in checks]
    if has_blocking_failure(checks):
        result["status"] = "check_error"
    return result
