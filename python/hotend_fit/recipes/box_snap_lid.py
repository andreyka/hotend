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


def make_body(p, outer, up):
    return Box(*outer, p.height, align=up) - Pos(0, 0, p.wall) * Box(
        p.width, p.depth, p.height, align=up)


def make_lid(p, outer, up):
    return Pos(0, 0, p.height) * Box(*outer, 2.0, align=up)


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    outer = (p.width + 2 * p.wall, p.depth + 2 * p.wall)
    box = make_body(p, outer, up)
    lid = make_lid(p, outer, up)
    snap = cards.snap_lid(opening=(p.width, p.depth), wall=p.wall, ctx=ctx)
    rim = Pos(0, 0, p.height)
    box, lid = snap.apply_pair(box, lid, at=rim)
    return {"box": box, "lid": lid}
