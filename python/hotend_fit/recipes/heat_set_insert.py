"""Heat-set insert hole: a boss with the hole a brass insert's maker asks for, and the cover
the screw holds (screw_boss card, kind heat_set).

Use when a part is opened often: a thread in brass outlasts one cut in plastic. The insert is
chosen from bd_warehouse's table for the screw and the boss height; never type its hole.
Tags: heat-set insert, brass insert, threaded, screw
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "size": {"default": 30.0, "min": 20.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "boss": {"default": 8.0, "min": 6.1, "max": 30.0, "unit": "mm", "provenance": "style"},
    "plate": {"default": 2.4, "min": 1.6, "max": 6.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    top = Pos(0, 0, 2.0 + p.boss)
    base = Box(p.size, p.size, 2.0, align=up)
    cover = top * Box(p.size, p.size, p.plate, align=up)
    card = cards.screw_boss("M3", "heat_set", height=p.boss, plate=p.plate, ctx=ctx)
    print("insert", card.insert.size, card.insert.source)
    return {"base": card.apply_a(base, at=top), "cover": card.apply_b(cover, at=top)}
