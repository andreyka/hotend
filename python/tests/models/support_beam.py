"""A long beam with a shelf along its whole length that hangs over the beam's own base:
supports on, for the layout of supported pieces of different lengths (the supports' room;
a piece too long for it is laid out alone)."""

from build123d import *

PARAMS = {
    "length": {"default": 180.0, "min": 60.0, "max": 240.0, "unit": "mm",
               "label": "Length", "provenance": "style"},
}
PRINT = {"beam": {"up": "+z"}}


def build(p, ctx):
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    # A 225 x 30 beam now fits diagonally with its support margin. At 100 mm
    # wide the long beam genuinely requires the reduced margin, even at 45°.
    base = Box(p["length"], 100.0, 3.0, align=bottom)
    wall = Pos(0, -12.0, 0) * Box(p["length"], 6.0, 30.0, align=bottom)
    shelf = Pos(0, -5.0, 20.0) * Box(p["length"], 8.0, 3.0, align=bottom)
    return {"beam": base + wall + shelf}
