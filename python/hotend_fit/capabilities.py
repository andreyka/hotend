"""What a model can do with real things, in one place for the agent's docs tool.

The `docs` op indexes the classes and functions of `hotend_fit` by their docstrings; the
functions here exist so that a search for "reference", "phone", "TPU", "stretch" or "gauge"
finds a short, complete recipe. Each also returns the data it describes, so the text and
the code cannot drift apart.
"""

from __future__ import annotations

from typing import Any


def reference_objects() -> dict:
    """How to build a part around a reference object (a real thing given as an STL, 3MF or
    STEP file the user chose: a figure, a scanned part).

    The request lists it in `context.references` (name, path inside the job folder, units,
    scale, kind `rigid` or `soft`, and `plate`/`object` when the file holds several). The
    model gets it as `ctx.references["name"]`, a `hotend_fit.reference.Reference`:

        thing = ctx.references["dumpling"]
        thing.size, thing.bbox, thing.volume     # exact, in mm; provenance "measured"
        thing.hull()                             # convex hull as a Solid
        thing.section(20.0)                      # outline 20 mm above its lowest point
        thing.silhouette()                       # largest horizontal outline (Sketch)
        pocket = thing.pocket("cradle", ctx=ctx, shape="cylinder")
        part = pocket.cut(part, at=Pos(0, 0, floor))
        pocket.radius, pocket.depth, pocket.size, pocket.gap   # to size walls with

    It stands on z = 0 with the centre of its footprint on the Z axis. Never type a
    clearance: the pocket takes it from `ctx.fit` (`cradle` for a soft thing, `loose`,
    `slide`, `snug` for a rigid one, `stretch` for a flexible shell). The `reference_fit`
    check proves the room is free all round and that the thing goes in and out along the
    pocket's `direction`; name a lid in `removable`. The reference is shown as a ghost in
    the viewer and is never exported or printed. State it in CONTRACT as kind
    `reference_fit`. Disclose guessed sizes and offer optional checks without pausing.
    Returns the pocket shapes and fits.
    """
    from .reference import POCKET_FITS, SHAPES

    return {"shapes": list(SHAPES), "fits": list(POCKET_FITS)}


def use_contract() -> dict:
    """How to write USE as the use contract: what the part must do, each tied to a proof,
    and the known ways such a part fails, each answered.

        USE = {"kind": "holder", "purpose": "keeps the block on the desk", "holds": "block",
               "characteristics": [
                   {"id": "room_all_round", "what": "Room all round the block",
                    "feature": "pocket", "proof": {"requirement": "seat", "aspect": "room"}},
                   {"id": "sized", "what": "Cut to the real block", "feature": "pocket",
                    "proof": {"measure": "block_height"}},
                   {"id": "drop", "what": "Takes a knock", "feature": "walls",
                    "proof": {"cannot_check": "no test for a knock"}}],
               "caveats": [{"id": "dust", "what": "Dust gathers in the pocket",
                            "accepted": "it is wiped clean"}]}

    A proof is exactly one of `requirement` (a CONTRACT requirement, not a dimension, with an
    optional `aspect` of the returned ones; a fit's is its joint, as the kind's card says),
    `test_piece` (a TEST_PIECES name), `measure` (a guessed, web or measured PARAMS size the
    maker measures) or `cannot_check` (why, one line). A caveat is answered by `handled_by`
    (a characteristic id) or `accepted` (why it does not matter, read by the maker). At most 12 characteristics and 12 caveats; each text one plain line. Each build
    reports every characteristic's state and next step. A tie that does not resolve is a model error.
    Returns the limits and the aspects.
    """
    from .contract import MAX_USE_CAVEATS, MAX_USE_CHARACTERISTICS, USE_ASPECTS

    return {"characteristics": MAX_USE_CHARACTERISTICS, "caveats": MAX_USE_CAVEATS,
            "aspects": {kind: list(aspects) for kind, aspects in USE_ASPECTS.items()}}


def declared_things() -> dict:
    """Declare a thing: a device that is not installed (no device file), or any object the
    part holds or fits that has no reference file, is declared from sizes of PARAMS; never
    draw its room by hand.

        PARAMS = {"phone_w": {"default": 70, "provenance": "measured", "label": "Phone width"},
                  ...}
        phone = ctx.thing("phone", width="phone_w", height="phone_h", depth="phone_d",
                          corner_radius="phone_r", edge_radius=None)
        pocket = phone.reference.pocket("hold", ctx=ctx, name="phone")

    Each size is a parameter NAME: its provenance (measured, guessed, web with its note, or
    standard) records the source. Estimate missing sizes and keep them editable. They do not
    count against the few sliders. `edge_radius=None` means unknown rounding, never zero.
    The thing is a component: its pockets are checked by reference_fit, and the check rebuilds
    it from the same parameters. Returns the sizes and their bounds in mm.
    """
    from .components.declared import MAX_SIZE_MM, MIN_SIZE_MM, THING_SIZES

    return {"sizes": list(THING_SIZES), "min_mm": MIN_SIZE_MM, "max_mm": MAX_SIZE_MM}


def bought_components() -> dict:
    """How to build a part around a bought device (a phone) whose shape comes from the
    maker's drawing: `hotend_fit.components`.

        phone = ctx.component("sample_phone")
        pocket = phone.reference.pocket("stretch", ctx=ctx)     # the body, corner profile included
        shell = Pos(0, 0, -back) * pocket.room(offset=pocket.offset + wall, top=back + lip)
        case = pocket.cut(shell, at=Pos(0, 0, 0))
        case -= phone.feature("usb_c").keep_out(reach=wall + 2)        # the maker's keep-out
        case -= phone.feature("side_button").opening(ctx, "loose", reach=wall + 2)
        phone.rule("max_back_thickness")                               # the maker's limit

    Frame of a phone: origin at the centre of the outline on the back, +Z to the screen,
    +Y to the top edge. Features (buttons, ports, camera, magnets) have `center`, `size`,
    `solid`, `keep_out()`, `opening(ctx)` and `value(name)`. Every number carries
    provenance, tolerance and a source. No opening edge may cross a `no_edge` area.
    A feature with a number that is not verified
    has a `question`; using it puts the question in the result and a warning in
    `reference_fit`, so the model is not reported as fully proven. The check also fails a
    part that collides with a proud feature or leaves material in a keep-out the model
    asked for. `sample_phone` is an invented device, only for examples and tests. Returns
    the ids of the components.

    Design choice: an opening around a raised feature clears its surround down to the flat
    surface plus clearance, not only its top face. A feature's `clear_zone` is that
    surround; `opening()` cuts it too.
    """
    from .components import list_components

    return {"components": list_components()}


def test_pieces() -> dict:
    """How to offer a test print of an opening that rests on a guess: declare its region as
    `TEST_PIECES`, a literal dict like `PRINT`. Every opening for a bought thing's feature
    whose numbers include a guess gets an entry; Hotend cuts the region at build and, after a
    slice, offers it before the whole print when it is much cheaper.

        TEST_PIECES = {
            "camera": {"part": "case", "around": "sample_phone.camera_plateau",
                       "label": "Camera opening"},
            "port": {"part": "case", "box": {"center": [0, -65, 5], "size": [30, 12, 14]},
                     "tests": ["port_w"]},
        }

    At most 4 regions, named like parts. `part` is a part `build` returns. Give exactly one
    of `around` (`<component>.<feature>`, a feature the build uses: the region follows its
    opening and clear zone, through the whole part) or `box` (`center` and `size` in mm, in
    the part's model frame, each size 1 to 300). `margin` (2 to 30 mm, default 5) is the wall
    kept round the opening. `tests` names the guessed sizes (PARAMS) or requirements
    (CONTRACT) the piece tries, 1 to 16; it may be left out only with `around`, which then
    tries that feature's question. `label` is one plain line of at most 60 characters.

    A region is offered only as one solid that stands flat (the way the whole part prints,
    else another way up) and holds the whole opening with its margin; otherwise the build
    says why in a `test_piece` note and the model is unaffected. Returns the limits.
    """
    from .contract import DEFAULT_TEST_PIECE_MARGIN_MM, MAX_TEST_PIECES

    return {"max_pieces": MAX_TEST_PIECES, "margin_mm": DEFAULT_TEST_PIECE_MARGIN_MM}


def use_brief() -> dict:
    """The older form of USE, with needs, which scripts written before the use contract keep;
    write a new USE as the use contract (read_docs "use contract"). As data: a literal dict
    like `TEST_PIECES`, so that Hotend shows it to the maker and checks the needs it can check.

        USE = {"kind": "case", "purpose": "keeps the phone safe in a bag",
               "holds": "sample_phone", "needs": ["grips", "removable"],
               "material": {"TPU": {"way": "stretch", "why": "soft: the shell stretches on"},
                            "PLA": {"way": "spring_cuts", "why": "stiff: the lip springs"}},
               "sources": ["r1"]}

    `kind`: case, holder, stand, clip, enclosure, bracket, articulated or other. `purpose`: one
    plain line in the maker's words, cut at 120 characters. `holds`: the reference or component
    the part fits around. `needs`, each once: grips, removable, moves, carries, heat. Hotend
    checks grips and removable on a pocket with fit "hold" for `holds` (recipe "device case");
    it shows the others as not checked yet, so name a need only when the maker has it.
    `material`: for each family the build branches on (PLA, PETG, ABS, ASA, TPU), the way the
    part holds (stretch, spring_cuts, split_frame or none) and why, one plain line cut at 120.
    `sources`: ids of this project's research notes the brief rests on, at most 8. Write it from
    the request and ask at most one real choice. Without `USE` the build only notes it. Returns
    the closed lists.
    """
    from .contract import (
        MAX_USE_NEEDS,
        MAX_USE_SOURCES,
        MAX_USE_TEXT,
        USE_FAMILIES,
        USE_KINDS,
        USE_NEEDS,
        USE_WAYS,
    )

    return {"kinds": list(USE_KINDS), "needs": list(USE_NEEDS), "ways": list(USE_WAYS),
            "families": list(USE_FAMILIES), "max_text": MAX_USE_TEXT,
            "max_needs": MAX_USE_NEEDS, "max_sources": MAX_USE_SOURCES}


def leaning_lips_and_stand_off() -> dict:
    """How to make a rim that leans over a rounded edge and prove what it gives: a phone
    case's rim above the screen glass, a back of uniform thickness.

    Where the maker states the section of the body's edge (`phone.edge_section()`: points
    (distance inwards, height above the back)), the body has rounded edges and
    `reference_fit` proves the room that follows them (`pocket.fitted`), so a lip can lean
    into the corner the rounded edge leaves:

        case -= pocket.taper(0.0, seat, 0.0)                    # the room up to the slope
        case -= pocket.taper(seat, seat + slope * run, run)     # the leaning underside
        pocket.place(at=Pos(0, 0, 0))

    `pocket.taper(low, high, inset)` is the outline between two heights with its upper end
    moved in corner for corner: flat faces, at an angle that prints without support (slope
    1.05 is 43.6 degrees from upright). Build bevels of the outline the same way: a
    chamfer over its many short edges makes the kernel compute the solid's volume wrongly
    (`valid_solid` warns). State what must stand beyond the thing in CONTRACT as kind
    `standoff` (`part`, `reference`, `side`, `value`, optional `at_most`, `feature`,
    `region`): the rim above the glass is `side: "+z"`, a back of uniform thickness is
    `side: "-z"` with `at_most` and a `region`. The check pushes the thing towards that
    side as far as the parts let it go before it measures, so a rim the phone slides under
    counts for no more than it gives. Returns the contract kind and the pocket methods.
    """
    return {"contract_kind": "standoff", "pocket": ["taper", "room", "fitted"]}


def flexible_materials() -> dict:
    """What Hotend assumes about flexible filament (TPU, Shore 95A and firmer) and how to
    design for it: `hotend_fit.materials`.

    `ctx.fit.material` gives the facts of the request's material: `flexible`,
    `wall_mm` (1.2 to 2.5 mm for TPU: thinner is floppy), `max_overhang_deg` (45),
    `stretch_strain` (how far a rim may be stretched to put the part on, 8 % of its
    width, a guess) and `nozzle`. TPU prints only on a direct-drive nozzle: on the Bambu
    Lab X2D that is the main nozzle, and the `prepare` op fails a TPU part given to the
    other one (`material_nozzle`). Only a flexible material may use the `stretch` fit;
    a stretch fit in PLA or PETG fails `reference_fit` with the reason. All of it is
    tagged `guessed` until the fit's gauge has been printed. Returns the material table.
    """
    from .materials import list_materials

    return {"materials": list_materials()}


def reference_fit_classes() -> dict:
    """The fit classes for a printed part that holds a real thing, used through
    `reference.pocket(fit, ctx=ctx)`; see `hotend_fit.fit` for the numbers.

    - `stretch`: a flexible shell (a TPU phone case) drawn so that it prints slightly
      smaller than the thing and grips it. Flexible materials only. The check wants at
      least half of the thing's rim held and a lip no deeper than the material stretches.
    - `cradle`: a soft thing (a squishy figure) dropped into a rigid holder with visible
      room, about 1.5 mm plus 1 % of its size per side.
    - `hold`: a part around a real thing whose lip reaches over it; a flexible family grips
      by stretch (as `stretch`), a stiff one needs `spring_lip` cuts or a frame named in
      `removable`; guessed until a print reports it. On a printer that is not calibrated a
      stiff hold reads not decided: do not enlarge the lip to chase it, offer the lip test
      piece or the fit gauges.

    The printed-pair classes `loose`, `slide` and `snug` also work for a rigid thing in a
    rigid part. The reference classes are guesses until their gauge is printed. Returns
    each class with its target and window, and what `hold` is drawn as by family.
    """
    from .fit import HOLD, HOLD_RESOLVES, REFERENCE_FIT_CLASSES

    classes = {name: {"base": spec.base, "per_mm": spec.per_mm, "meaning": spec.meaning,
                      "window": [spec.low, spec.high], "flexible_only": spec.flexible_only,
                      "provenance": spec.provenance}
               for name, spec in REFERENCE_FIT_CLASSES.items()}
    classes[HOLD] = {"resolves": dict(HOLD_RESOLVES), "provenance": "guessed"}
    return classes


def reference_fit_gauges(pocket: Any = None) -> dict:
    """The test print of a reference fit: `pocket.gauge()` in a model, or the `gauge` op
    with `{"card": "pocket", "args": {"reference": name, "fit": ..., "shape": ...}}`.

    It is a ring 5 mm tall with a 2 mm wall whose inside is the pocket's outline. For a
    `cradle` (or another clearance fit) the thing must drop through it without being
    squeezed. For a `stretch` fit it is a thin band of the case's rim: it must stretch
    over the thing and stay on when shaken. Print it before the product; its two inside
    widths are the dimensions to measure for the `calibrate` op. With a pocket given,
    returns that pocket's gauge dimensions.
    """
    if pocket is None:
        from .reference import GAUGE_HEIGHT_MM, GAUGE_WALL_MM

        return {"height": GAUGE_HEIGHT_MM, "wall": GAUGE_WALL_MM}
    return {"dimensions": pocket.gauge_set().dimensions}


def joint_motion() -> dict:
    """Joint motion. Estimate axes and sizes. Disclose estimates. Use mechanism
    instead of moves. For gear contact simulation set mechanism.rpm to input
    speed (1 to 10000, default 60). Travel sets direction.

        MOTION = {"paths": [{"id": "mesh", "steps": 8, "mechanism": {
            "joints": {
                "pinion": {"kind": "revolute", "axis": [0,0,1],
                           "origin": [0,0,0], "travel": 30},
                "wheel": {"kind": "revolute", "axis": [0,0,1],
                          "origin": [36.2,0,0]}},
            "links": [{"kind": "spur", "driver": "pinion", "follower": "wheel",
                       "teeth": [12,24], "module_mm": 2, "offset_mm": 0.2}]
        }}]}

    Wheel turns -15 degrees. Set travel to assert this. Place
    origins in one plane through both tooth faces. Check at least 4 intervals
    per tooth pitch. Phase teeth against gaps. A shaft link needs just kind,
    driver and follower with coaxial joints. Attachment and torque are unproven.

    For perpendicular shafts use "bevel" without offset. Give the module at
    mid-face and origins at those pitch centres. See recipe "bevel pair".
    Slide with sampled gap (mm).

        {"joints": {"tray": {"kind": "prismatic", "axis": [0,1,0],
                             "travel": 40, "limits": [0,45]}},
         "interfaces": [{"parts": ["tray","rail"], "min_mm": 0.2}]}

    For removal replace interfaces with "removal": 1. Number successive
    removal paths from 1. Slide each part fully outside. Reverse to install.
    """
    from .mechanism import Mechanism

    return Mechanism.model_json_schema()
