"""Magnet pocket: a pocket a disc magnet is pressed into, just below flush, in a block sized from the
magnet with a rim and a floor.

Measure your magnet. No card makes this fit: the gaps are `ctx.fit.clearance` (press
across, loose in depth), reported unverified. Print one pocket first.
Tags: magnet, magnetic, pocket, press fit
"""

from build123d import *

PARAMS = {
    "magnet_d": {"default": 6.0, "min": 2.0, "max": 30.0, "unit": "mm",
                 "provenance": "guessed", "label": "Magnet diameter (measure yours)"},
    "magnet_t": {"default": 3.0, "min": 1.0, "max": 10.0, "unit": "mm",
                 "provenance": "guessed", "label": "Magnet thickness (measure yours)"},
    "rim": {"default": 3.0, "min": 1.2, "max": 10.0, "unit": "mm", "provenance": "style"},
    "floor": {"default": 2.0, "min": 0.8, "max": 10.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MAX)
    side = ctx.fit.clearance("press", p.magnet_d, printed_peg=False)
    depth = ctx.fit.clearance("loose", p.magnet_t, axis="z", printed_peg=False)
    size = p.magnet_d + 2 * p.rim
    height = p.magnet_t + depth.hole_delta + p.floor
    block = Box(size, size, height, align=(Align.CENTER, Align.CENTER, Align.MIN))
    pocket = Pos(0, 0, height) * Cylinder(p.magnet_d / 2 + side.hole_delta,
                                          p.magnet_t + depth.hole_delta, align=up)
    return {"holder": block - pocket}
