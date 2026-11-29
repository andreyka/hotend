"""Phone or tablet stand: a profile extruded across: a back leaning at `angle`, a
lip above the ledge. The slot is the device in its case and a loose gap (no card:
reported unverified). Printed on its side (+y up), each layer is the whole profile: lip
and back bend along their layers.
Tags: phone stand, tablet stand, holder, desk
"""

import math

from build123d import *

PARAMS = {
    "thick": {"default": 12.0, "min": 6.0, "max": 30.0, "unit": "mm",
              "provenance": "guessed", "label": "Device thickness in its case (measure)"},
    "angle": {"default": 65.0, "min": 50.0, "max": 80.0, "unit": "deg", "provenance": "style"},
    "width": {"default": 70.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "back": {"default": 90.0, "min": 50.0, "max": 160.0, "unit": "mm", "provenance": "style"},
}
PRINT = {"stand": {"up": "+y"}}
# Design choices: ledge 6, lip 12 high and 10 thick, back 4, heel 15 (mm).
LEDGE, LIP, FRONT, BACK, HEEL = 6.0, 12.0, 10.0, 4.0, 15.0


def build(p, ctx):
    a = math.radians(p.angle)
    gap = ctx.fit.clearance("loose", p.thick, printed_peg=False).hole_delta
    x0 = FRONT + p.thick + 2 * gap
    top = (x0 + p.back * math.cos(a), LEDGE + p.back * math.sin(a))
    with BuildSketch(Plane.XZ) as side:
        Polygon((0, 0), (top[0] + HEEL, 0), (top[0] + BACK, top[1]), top, (x0, LEDGE),
                (FRONT, LEDGE), (FRONT, LIP), (0, LIP), align=None)
    return {"stand": extrude(side.sketch, amount=p.width / 2, both=True)}
