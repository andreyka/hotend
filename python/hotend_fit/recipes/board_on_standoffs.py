"""Board on standoffs: four posts with filleted feet on a base, and the printed carrier plate
they hold (standoff card, self-tapping M3), on a hole pattern.

Use to mount a board on a printed carrier plate. The held part must be printed: a bought
board is not drawn. The default 50 x 40 mm pattern is an example of no product: measure.
Tags: standoff, board, circuit board, pcb, posts, mount
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "pitch_x": {"default": 50.0, "min": 20.0, "max": 150.0, "unit": "mm",
                "provenance": "guessed", "label": "Hole pattern X (measure yours)"},
    "pitch_y": {"default": 40.0, "min": 20.0, "max": 150.0, "unit": "mm",
                "provenance": "guessed", "label": "Hole pattern Y (measure yours)"},
    "height": {"default": 6.0, "min": 5.0, "max": 30.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    size = (p.pitch_x + 16, p.pitch_y + 16)
    top = 2.0 + p.height
    base, plate = Box(*size, 2.0, align=up), Pos(0, 0, top) * Box(*size, 1.6, align=up)
    for sx in (-1, 1):
        for sy in (-1, 1):
            post = cards.standoff("M3", height=p.height, plate=1.6, base="fillet", ctx=ctx)
            at = Pos(sx * p.pitch_x / 2, sy * p.pitch_y / 2, top)
            base, plate = post.apply_a(base, at=at), post.apply_b(plate, at=at)
    return {"base": base, "plate": plate}
