"""Port opening: a dock for a bought device's bottom with openings for its USB-C port and
the holes beside it, from its data (port_cutout card; `sample_phone` is invented).
The USB-C keep-out reaches the front face, so above it the wall is an open notch.
Tags: port, usb, opening, cutout, phone, dock
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "wall": {"default": 2.0, "min": 1.2, "max": 4.0, "unit": "mm", "provenance": "style"},
    "reach": {"default": 20.0, "min": 15.0, "max": 35.0, "unit": "mm", "provenance": "style"},
}
HOLES = ("usb_c", "bottom_mic_1", "bottom_mic_2", "bottom_port_1", "bottom_port_2")


def build(p, ctx):
    phone = ctx.component("sample_phone")
    pocket = phone.reference.pocket("loose", ctx=ctx)
    w, h, d = phone.size
    wall = pocket.gap + p.wall
    shell = Pos(0, 0, -2) * pocket.room(offset=pocket.offset + p.wall, top=2 + d)
    keep = Pos(0, p.reach - h / 2, -3) * Box(w + 20, h, d + 4,
                                             align=(Align.CENTER, Align.MAX, Align.MIN))
    dock = pocket.cut(shell & keep, at=Pos(0, 0, 0))
    for name in HOLES:
        dock = cards.port_cutout("sample_phone", name, wall=wall, ctx=ctx).apply_a(dock)
    # design choice: 1 mm into air
    room = phone.feature("usb_c").keep_out(reach=wall + 1).bounding_box()
    c = room.center()
    return {"dock": dock - Pos(c.X, c.Y, c.Z) * Box(
        room.size.X, room.size.Y, d, align=(Align.CENTER, Align.CENTER, Align.MIN))}
