"""Vented wall: slots or a honeycomb cut through one wall of a box (vent_grid card).

Webs stay the thinnest wall or more. Y up: roofs are short bridges and hole ceilings the
print rules allow (`overhangs` still lists them); 60 x 40 mm at most: under 400 openings.
Tags: vent, ventilation, air, slots, honeycomb
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "width": {"default": 80.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 60.0, "min": 30.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 40.0, "min": 25.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 2.0, "min": 1.2, "max": 4.0, "unit": "mm", "provenance": "style"},
    "hexagons": {"default": 0, "min": 0, "max": 1, "unit": "count", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    box = Box(p.width + 2 * p.wall, p.depth + 2 * p.wall, p.height, align=up) - Pos(
        0, 0, p.wall) * Box(p.width, p.depth, p.height, align=up)
    size = (min(p.depth - 10, 60.0), min(p.height - 12, 40.0))
    vent = cards.vent_grid(size=size, wall=p.wall, opening=2.5,
                           pattern=("slots", "hex")[p.hexagons], ctx=ctx)
    at = Pos(p.width / 2 + p.wall, 0, (p.height + p.wall) / 2) * Rot(0, 90, 0) * Rot(0, 0, 90)
    print("open area", round(vent.open_area, 1), "mm2")
    return {"box": vent.apply_a(box, at=at)}
