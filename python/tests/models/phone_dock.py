"""A rigid dock for the bottom end of a bought phone (the invented sample phone), for the card
tests: the phone drops into a loose pocket, and the openings for the USB-C port and the
bottom microphones and ports come from the port_cutout card, placed from the phone's data.

`flare` widens the USB-C opening outside the wall (degrees; 0 is straight). The USB-C keep-out
reaches down to 0.7 mm above the phone's back, and a flared opening grows from it: the floor
must be thick enough for the flare to end inside it (`min_wall` fails the knife edge a
flare leaves where it runs out through the floor's underside).
"""

from build123d import *
from hotend_fit import cards

PARAMS = {
    "wall": {"default": 2.0, "min": 1.2, "max": 4.0, "unit": "mm",
             "label": "Wall", "provenance": "style"},
    "back": {"default": 4.0, "min": 1.2, "max": 6.0, "unit": "mm",
             "label": "Floor", "provenance": "style"},
    "reach": {"default": 20.0, "min": 15.0, "max": 60.0, "unit": "mm",
              "label": "How far up the phone the dock reaches", "provenance": "style"},
    "flare": {"default": 45.0, "min": 0.0, "max": 59.0, "unit": "deg",
              "label": "USB-C flare", "provenance": "style"},
}

BOTTOM_HOLES = ("bottom_mic_1", "bottom_port_1", "bottom_mic_2", "bottom_port_2")


def build(p, ctx):
    phone = ctx.component("sample_phone")
    pocket = phone.reference.pocket("loose", ctx=ctx)
    width, height, depth = phone.size
    shell = Pos(0, 0, -p.back) * pocket.room(offset=pocket.offset + p.wall, top=p.back + depth)
    # Only the bottom end: everything above `reach` from the phone's bottom edge is cut off.
    keep = Pos(0, -height / 2 + p.reach, -p.back - 1) * Box(
        width + 20, height, depth + p.back + 2, align=(Align.CENTER, Align.MAX, Align.MIN))
    dock = pocket.cut(shell & keep, at=Pos(0, 0, 0))
    through = pocket.gap + p.wall
    usb = cards.port_cutout("sample_phone", "usb_c", wall=through, flare=p.flare, ctx=ctx)
    dock = usb.apply_a(dock, at=Pos(0, 0, 0))
    for name in BOTTOM_HOLES:
        dock = cards.port_cutout("sample_phone", name, wall=through, ctx=ctx).apply_a(
            dock, at=Pos(0, 0, 0))
    print("usb_c opening", [round(v, 3) for v in usb.size], round(usb.widening, 3))
    return {"dock": dock}
