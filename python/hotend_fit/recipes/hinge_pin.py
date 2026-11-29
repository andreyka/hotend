"""Hinge pin: two leaves whose knuckles turn on a printed pin (peg_hole card, slide fit,
through hole) along X.

Use for a flap that swings. The pin sits on leaf B and turns in leaf A's knuckle; nothing
keeps A on the pin, so use two mirrored hinges or a stop. Each leaf prints standing on the
outer end of its knuckle (PRINT), so the pin and the hole are upright.
Tags: hinge, pin, pivot, swing
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "knuckle": {"default": 12.0, "min": 6.0, "max": 40.0, "unit": "mm", "provenance": "style"},
    "leaf": {"default": 30.0, "min": 15.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "thick": {"default": 3.0, "min": 2.0, "max": 6.0, "unit": "mm", "provenance": "style"},
}
PRINT = {"leaf_a": {"up": "+x"}, "leaf_b": {"up": "-x"}}


def build(p, ctx):
    r, k = 4.0, p.knuckle
    def side(x, y):
        roll = Pos(x * k / 2, 0, r) * Rot(0, 90, 0) * Cylinder(r, k)
        return roll + Pos(x * k / 2, y * p.leaf / 2, 0) * Box(
            k, p.leaf, p.thick, align=(Align.CENTER, Align.CENTER, Align.MIN))
    pin = cards.peg_hole(diameter=4.0, length=k, fit="slide", through=True, ctx=ctx)
    at = Pos(0, 0, r) * Rot(0, 90, 0)
    return {"leaf_a": pin.apply_a(side(-1, -1), at=at), "leaf_b": pin.apply_b(side(1, 1), at=at)}
