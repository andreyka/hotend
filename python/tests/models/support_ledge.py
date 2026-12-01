"""A post with a short ledge at its top that hangs over the bed, nothing of the part below it:
for the measurement of supports that stand on the bed only (rules SUP-1 and SUP-3)."""

from build123d import *

PARAMS = {
    "reach": {"default": 6.0, "min": 3.0, "max": 10.0, "unit": "mm",
              "label": "Ledge reach", "provenance": "style"},
}
PRINT = {"ledge": {"up": "+z"}}


def build(p, ctx):
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    post = Box(20.0, 20.0, 30.0, align=bottom)
    ledge = Pos(10.0 + p["reach"] / 2, 0, 27.0) * Box(p["reach"], 8.0, 3.0, align=bottom)
    return {"ledge": post + ledge}
