"""Snap-hook closure: a lid held on a box by two hooks that click into windows in the walls
(snap_hook card); press the hooks in to open. Too short an arm for the material (PLA 2 %,
PETG 4 %, guessed) is refused with the length that is enough; ABS, ASA, TPU are refused.
Tags: snap hook, clip, latch, lid, closure
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "width": {"default": 60.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 40.0, "min": 30.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 25.0, "min": 18.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "arm": {"default": 10.0, "min": 6.0, "max": 12.0, "unit": "mm", "provenance": "style"},
}
WALL = 2.0


def build(p, ctx):
    if p.arm > p.height - 2 * WALL:
        raise ValueError("the box is too low for the arm")
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    outer = (p.width + 2 * WALL, p.depth + 2 * WALL)
    box = Box(*outer, p.height, align=up) - Pos(0, 0, WALL) * Box(
        p.width, p.depth, p.height, align=up)
    lid = Pos(0, 0, p.height) * Box(*outer, 2.0, align=up)
    for side in (1, -1):
        hook = cards.snap_hook(length=p.arm, width=8.0, wall=WALL, ctx=ctx)
        at = Pos(0, side * p.depth / 2, p.height) * Rot(0, 0, 90 - 90 * side)
        box, lid = hook.apply_a(box, at=at), hook.apply_b(lid, at=at)
    return {"box": box, "lid": lid}
