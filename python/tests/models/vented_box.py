"""An electronics box for the card tests: a vent grid in one end wall, a lid held by two snap
hooks, and a standoff that carries the lid in the middle and takes its screw. Every feature
comes from a card, so every gap is resolved from the printer's calibration.

The `pattern` and `base` counts choose the vent's pattern (0 slots, 1 hexagons) and the
standoff's foot (0 fillet, 1 gussets, 2 plain); `web` 0 takes the card's default web.
"""

from build123d import *
from hotend_fit import cards

PARAMS = {
    "width": {"default": 70.0, "min": 40.0, "max": 150.0, "unit": "mm",
              "label": "Inside width", "provenance": "style"},
    "depth": {"default": 50.0, "min": 30.0, "max": 100.0, "unit": "mm",
              "label": "Inside depth", "provenance": "style"},
    "height": {"default": 30.0, "min": 20.0, "max": 60.0, "unit": "mm",
               "label": "Inside height", "provenance": "style"},
    "wall": {"default": 2.0, "min": 1.2, "max": 4.0, "unit": "mm",
             "label": "Wall", "provenance": "style"},
    "hook_length": {"default": 10.0, "min": 1.0, "max": 25.0, "unit": "mm",
                    "label": "Hook arm", "provenance": "style"},
    "hook_width": {"default": 8.0, "min": 0.1, "max": 20.0, "unit": "mm",
                   "label": "Hook width", "provenance": "style"},
    "opening": {"default": 2.5, "min": 0.1, "max": 8.0, "unit": "mm",
                "label": "Vent opening", "provenance": "style"},
    "web": {"default": 0.0, "min": 0.0, "max": 4.0, "unit": "mm",
            "label": "Vent web (0: the card's)", "provenance": "style"},
    "pattern": {"default": 0, "min": 0, "max": 1, "unit": "count",
                "label": "Vent pattern", "provenance": "style"},
    "base": {"default": 0, "min": 0, "max": 2, "unit": "count",
             "label": "Standoff foot", "provenance": "style"},
}

CONTRACT = {
    "protocol": 0,
    "name": "Vented box",
    "parts": ["box", "lid"],
    "requirements": [
        {"id": "lid_hooks", "kind": "fit", "card": "snap_hook", "between": ["box", "lid"],
         "fit_class": "snap", "provenance": "guessed"},
        {"id": "lid_screwed", "kind": "fit", "card": "standoff", "between": ["box", "lid"],
         "fit_class": "thread_tap", "provenance": "standard"},
    ],
}

FLOOR = 2.0
LID = 2.4
# The vent stays this far inside the end wall's inner edges (the side walls and the floor).
VENT_MARGIN = 5.0


def build(p, ctx):
    top = FLOOR + p.height
    outer = (p.width + 2 * p.wall, p.depth + 2 * p.wall)
    box = Box(*outer, top, align=(Align.CENTER, Align.CENTER, Align.MIN)) - Pos(0, 0, FLOOR) * Box(
        p.width, p.depth, top, align=(Align.CENTER, Align.CENTER, Align.MIN))
    lid = Pos(0, 0, top) * Box(*outer, LID, align=(Align.CENTER, Align.CENTER, Align.MIN))

    # The vent on the outside of the +X end wall, its Y pointing up.
    vent = cards.vent_grid(
        size=(p.depth - 2 * VENT_MARGIN, p.height - 2 * VENT_MARGIN), wall=p.wall,
        opening=p.opening, pattern=("slots", "hex")[p.pattern], web=p.web or None, ctx=ctx)
    box = vent.apply_a(box, at=Pos(p.width / 2 + p.wall, 0, FLOOR + p.height / 2)
                       * Rot(0, 90, 0) * Rot(0, 0, 90))
    print("vent", vent.count, round(vent.open_area, 1), round(vent.open_ratio, 3))

    # Two hooks on the long walls; the card's +Y points into the wall.
    for side in (1, -1):
        hook = cards.snap_hook(length=p.hook_length, width=p.hook_width, wall=p.wall, ctx=ctx)
        at = Pos(0, side * p.depth / 2, top) * Rot(0, 0, 0 if side > 0 else 180)
        box = hook.apply_a(box, at=at)
        lid = hook.apply_b(lid, at=at)

    foot = ("fillet", "gussets", "plain")[p.base]
    post = cards.standoff(screw="M3", kind="self_tap", height=p.height, plate=LID,
                          base=foot, ctx=ctx)
    at = Pos(p.width / 4, 0, top)
    box = post.apply_a(box, at=at)
    lid = post.apply_b(lid, at=at)

    return {"box": box, "lid": lid}
