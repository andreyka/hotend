"""Split into two printed parts: a bar too long for the bed, printed as two halves that are
joined by two pegs (peg_hole card, slide fit) and glued.

Use when a part does not fit the printer. Each card's `at` puts its frame on the cut face
with +Z (rotated to +X) pointing into the half that carries the peg. Each half prints
standing on its outer end (PRINT), the cut face up, so pegs and holes are upright.
Tags: split, two parts, join, pegs, too big
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "length": {"default": 300.0, "min": 60.0, "max": 480.0, "unit": "mm", "provenance": "style"},
    "width": {"default": 30.0, "min": 20.0, "max": 80.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 15.0, "min": 12.0, "max": 50.0, "unit": "mm", "provenance": "style"},
}
PRINT = {"left": {"up": "+x"}, "right": {"up": "-x"}}


def build(p, ctx):
    half = (p.length / 2, p.width, p.height)
    left = Pos(-p.length / 4, 0, p.height / 2) * Box(*half)
    right = Pos(p.length / 4, 0, p.height / 2) * Box(*half)
    for y in (-p.width / 4, p.width / 4):
        pin = cards.peg_hole(diameter=5.0, length=8.0, fit="slide", ctx=ctx)
        at = Pos(0, y, p.height / 2) * Rot(0, 90, 0)
        left, right = pin.apply_a(left, at=at), pin.apply_b(right, at=at)
    return {"left": left, "right": right}
