"""Cable slot: a U-shaped notch from the rim of a box wall for a cable to leave by.

The cable diameter is adjustable. The gap uses `ctx.fit.clearance` "loose" (the cable not printed;
reported unverified).
Tags: cable, slot, notch, wire
"""

from build123d import *

PARAMS = {
    "width": {"default": 80.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 60.0, "min": 30.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 35.0, "min": 20.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 2.0, "min": 1.2, "max": 4.0, "unit": "mm", "provenance": "style"},
    "cable": {"default": 6.0, "min": 2.0, "max": 15.0, "unit": "mm",
              "provenance": "guessed", "label": "Cable diameter (measurement optional)"},
}

FLOOR = 2.0  # design choice: the slot stays this far above the floor


def cut_slot(p, ctx, box, up):
    gap = ctx.fit.clearance("loose", p.cable, printed_peg=False).hole_delta
    r, x = p.cable / 2 + gap, -(p.width / 2 + p.wall / 2)
    bottom = max(p.wall + r + FLOOR, p.height - 2 * p.cable)
    slot = Pos(x, 0, bottom) * Rot(0, 90, 0) * Cylinder(r, 3 * p.wall)
    slot += Pos(x, 0, bottom) * Box(3 * p.wall, 2 * r, p.height - bottom + 1, align=up)
    return box - slot


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    box = Box(p.width + 2 * p.wall, p.depth + 2 * p.wall, p.height, align=up) - Pos(
        0, 0, p.wall) * Box(p.width, p.depth, p.height, align=up)
    return {"box": cut_slot(p, ctx, box, up)}
