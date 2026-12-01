"""A plain solid block: for the height the printer's start routine treats as tall."""

from build123d import *

PARAMS = {
    "side": {"default": 80.0, "min": 20.0, "max": 140.0, "unit": "mm",
             "label": "Side", "provenance": "style"},
    "height": {"default": 40.0, "min": 5.0, "max": 250.0, "unit": "mm",
               "label": "Height", "provenance": "style"},
}
PRINT = {"block": {"up": "+z"}}


def build(p, ctx):
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    return {"block": Box(p["side"], p["side"], p["height"], align=bottom)}
