"""Spacer or washer: a ring that a standard M4 screw passes through.

Use to lift a part off a surface or to spread a screw's load. The hole is the screw's size
with the `thread_free` gap from `ctx.fit.clearance` (no card: reported as unverified).
Tags: spacer, washer, ring, standoff ring
"""

from build123d import *

from hotend_fit.cards import standards

PARAMS = {
    "outer": {"default": 12.0, "min": 8.0, "max": 40.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 5.0, "min": 0.8, "max": 50.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    s = standards.screw("M4")
    hole = s.diameter / 2 + ctx.fit.clearance("thread_free", s.diameter, printed_peg=False).gap
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    return {"spacer": Cylinder(p.outer / 2, p.height, align=up) - Cylinder(
        hole, p.height, align=up)}
