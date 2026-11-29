"""Teardrop hole: a horizontal hole whose roof prints without support.

The round hole gets a pointed roof at the material's steepest overhang and keeps its
thinnest wall around (`ctx.fit.material`, guessed). For a screw or a pin use a card.
Tags: teardrop, horizontal hole, overhang, support
"""

import math

from build123d import *

PARAMS = {
    "hole": {"default": 8.0, "min": 2.0, "max": 20.0, "unit": "mm", "provenance": "style"},
    "width": {"default": 30.0, "min": 24.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 15.0, "min": 5.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 30.0, "min": 30.0, "max": 100.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    a = math.radians(ctx.fit.material.max_overhang_deg)
    wall, r = ctx.fit.material.wall_mm[0], p.hole / 2
    if p.width / 2 - r < wall or p.height / 2 - r / math.sin(a) < wall:
        raise ValueError(f"a {p.hole:g} mm teardrop leaves less than a {wall:g} mm wall")
    with BuildSketch(Plane.XZ) as drop:
        Circle(r)
        Polygon((r * math.cos(a), r * math.sin(a)), (0, r / math.sin(a)),
                (-r * math.cos(a), r * math.sin(a)), align=None)
    block = Box(p.width, p.depth, p.height, align=(Align.CENTER, Align.CENTER, Align.MIN))
    hole = Pos(0, 0, p.height / 2) * extrude(drop.sketch, amount=p.depth, both=True)
    return {"block": block - hole}
