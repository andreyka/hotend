"""Clip for a tube: a C-shaped clip on a foot that snaps over a tube or pipe.

Use to hold a tube or rod on a surface. Measure the tube. The bore's gap comes from
`ctx.fit.clearance` ("snug"; no card, so unverified). The mouth is narrower than the tube,
so the arms bend: try one print first.
Tags: tube clip, pipe clip, rod holder, c clip
"""

import math

from build123d import *

PARAMS = {
    "tube": {"default": 16.0, "min": 6.0, "max": 50.0, "unit": "mm",
             "provenance": "guessed", "label": "Tube diameter (measure yours)"},
    "wall": {"default": 2.4, "min": 1.6, "max": 5.0, "unit": "mm", "provenance": "style"},
    "length": {"default": 12.0, "min": 6.0, "max": 40.0, "unit": "mm", "provenance": "style"},
    "mouth": {"default": 100.0, "min": 80.0, "max": 130.0, "unit": "deg", "provenance": "style"},
}


def build(p, ctx):
    r = p.tube / 2 + ctx.fit.clearance("snug", p.tube, printed_peg=False).hole_delta
    outer = z = r + p.wall
    ring = Pos(0, 0, z) * Rot(90, 0, 0) * (Cylinder(outer, p.length) - Cylinder(r, p.length))
    foot = Box(2 * outer, p.length, p.wall, align=(Align.CENTER, Align.CENTER, Align.MIN))
    h, far = math.radians(p.mouth / 2), 3 * outer
    with BuildSketch(Plane.XZ) as gap:
        Polygon((0, z), (far * math.sin(h), z + far * math.cos(h)),
                (-far * math.sin(h), z + far * math.cos(h)), align=None)
    mouth = extrude(gap.sketch, amount=p.length, both=True)
    return {"clip": (ring + foot) - mouth}
