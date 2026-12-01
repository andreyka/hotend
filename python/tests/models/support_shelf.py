"""A base with a back wall and a shelf that hangs over the base itself: for the measurement of
supports that stand on the part (rules SUP-1 and SUP-3)."""

from build123d import *

PARAMS = {
    "reach": {"default": 8.0, "min": 4.0, "max": 10.0, "unit": "mm",
              "label": "Shelf reach", "provenance": "style"},
}
PRINT = {"shelf": {"up": "+z"}}


def build(p, ctx):
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    base = Box(40.0, 30.0, 3.0, align=bottom)
    wall = Pos(-17.0, 0, 0) * Box(6.0, 30.0, 30.0, align=bottom)
    shelf = Pos(-14.0 + p["reach"] / 2, 0, 20.0) * Box(p["reach"], 10.0, 3.0, align=bottom)
    return {"shelf": base + wall + shelf}
