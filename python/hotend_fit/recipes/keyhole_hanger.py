"""Keyhole hanger: a plate that hangs on a wall screw through a keyhole slot.

For a standard ST4.2 pan-head screw; gaps from `ctx.fit.clearance` (no card: reported
unverified). Print it back down.
Tags: keyhole, hanger, wall mount, screw
"""

from build123d import *

from hotend_fit.cards import standards

PARAMS = {
    "width": {"default": 60.0, "min": 30.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 80.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "thick": {"default": 6.0, "min": 5.5, "max": 15.0, "unit": "mm", "provenance": "style"},
}
TOP = 8.0  # design choice: the slot ends this far below the top edge


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    s = standards.screw("ST4.2")
    def gap(fit, size, **o):
        return ctx.fit.clearance(fit, size, printed_peg=False, **o).gap
    head = s.head_diameter + 2 * gap("loose", s.head_diameter)
    shank = s.diameter + 2 * gap("thread_free", s.diameter)
    pocket = s.head_height + gap("loose", s.head_height, axis="z")
    y0 = p.height / 2 - head - TOP
    plate = Box(p.width, p.height, p.thick, align=up)
    plate -= Pos(0, y0, 0) * Cylinder(head / 2, p.thick, align=up)
    for size, depth in ((shank, p.thick), (head, pocket)):
        plate -= Pos(0, y0 + head / 2, 0) * Box(size, head, depth, align=up)
        plate -= Pos(0, y0 + head, 0) * Cylinder(size / 2, depth, align=up)
    return {"hanger": plate}
