"""Box with a snap-on lid: an open box with walls and a lid that snaps on (snap_lid card).

Use for an enclosure opened by hand. The card cuts the grooves and adds the rails with gaps
from this printer's calibration; never type a gap.
Tags: box, lid, enclosure, snap
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "width": {"default": 80.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 60.0, "min": 30.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 30.0, "min": 15.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 2.0, "min": 1.6, "max": 3.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    outer = (p.width + 2 * p.wall, p.depth + 2 * p.wall)
    box = Box(*outer, p.height, align=up) - Pos(0, 0, p.wall) * Box(
        p.width, p.depth, p.height, align=up)
    lid = Pos(0, 0, p.height) * Box(*outer, 2.0, align=up)
    snap = cards.snap_lid(opening=(p.width, p.depth), wall=p.wall, ctx=ctx)
    rim = Pos(0, 0, p.height)
    return {"box": snap.apply_a(box, at=rim), "lid": snap.apply_b(lid, at=rim)}
