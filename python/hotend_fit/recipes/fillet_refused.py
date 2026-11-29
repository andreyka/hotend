"""When a fillet is refused: round the rim of a hollow tray, and when the kernel refuses the
radius (a 2 mm wall takes less than 1 mm), retry under half the wall, then chamfer.

Use whenever `fillet` raises "Failed creating a fillet". A rounding must fit inside the
faces next to the edge: keep it under half the wall. Fillet before applying cards.
Tags: fillet refused, fillet fails, round edges, chamfer
"""

from build123d import *

PARAMS = {
    "width": {"default": 60.0, "min": 20.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 40.0, "min": 20.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 20.0, "min": 8.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 2.0, "min": 1.2, "max": 5.0, "unit": "mm", "provenance": "style"},
    "radius": {"default": 1.5, "min": 0.2, "max": 10.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    tray = Box(p.width, p.depth, p.height, align=up) - Pos(0, 0, p.wall) * Box(
        p.width - 2 * p.wall, p.depth - 2 * p.wall, p.height, align=up)
    rim = tray.edges().group_by(Axis.Z)[-1]
    for radius in (p.radius, p.wall / 2 - 0.05):
        try:
            return {"tray": fillet(rim, radius)}
        except ValueError as refused:
            print("refused:", refused)
    print("no fillet fits; chamfer instead")
    return {"tray": chamfer(rim, p.wall / 3)}
