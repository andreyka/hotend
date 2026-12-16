"""Knob on a D-shaft: a ribbed knob pushed onto a shaft with a flat (a potentiometer).

The snug bore transmits rotation. A set screw or glue can retain the knob axially.
Use read_docs "d_shaft" to check play and clearance on the finished design.
Here p.flat is the depth removed, so the requirement's flat is p.shaft / 2 - p.flat.
Use the midpoint of the open span at z = (p.height - 2) / 2.
Tags: knob, d shaft, potentiometer, dial
"""

import math

from build123d import *

PARAMS = {
    "shaft": {"default": 6.0, "min": 3.0, "max": 12.0, "unit": "mm",
              "provenance": "guessed", "label": "Shaft diameter (measure)"},
    "flat": {"default": 1.5, "min": 0.3, "max": 2.0, "unit": "mm",
             "provenance": "guessed", "label": "Depth of the flat (measure)"},
    "diameter": {"default": 25.0, "min": 17.0, "max": 60.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 15.0, "min": 8.0, "max": 40.0, "unit": "mm", "provenance": "style"},
}
R = 1.0  # design choice: groove radius; a groove per 4 R of rim


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    gap = ctx.fit.clearance("snug", p.shaft, printed_peg=False).hole_delta
    knob = Cylinder(p.diameter / 2, p.height, align=up)
    n = math.floor(math.pi * p.diameter / (4 * R))
    for i in range(n):
        knob -= Rot(0, 0, i * 360 / n) * Pos(p.diameter / 2, 0, 2) * Cylinder(R, p.height, align=up)
    flat = Box(p.shaft, 2 * p.shaft, p.height, align=(Align.MIN, Align.CENTER, Align.MIN))
    bore = Cylinder(p.shaft / 2 + gap, p.height - 2, align=up)
    return {"knob": knob - (bore - Pos(p.shaft / 2 - p.flat + gap, 0, 0) * flat)}
