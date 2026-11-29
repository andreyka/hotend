"""Text on a side face: raised letters centred on a block's front (-Y) face.

A sketch on `Plane.XZ` (facing -Y) offset by half the depth lies on the front face. The
text's box is measured and centred; too large is refused. Needs a font; under about 10
mm strokes are thinner than `min_wall` allows; the range starts at 11.
Tags: text, letters, emboss, side face, label
"""

from build123d import *

PARAMS = {
    "width": {"default": 80.0, "min": 70.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 20.0, "min": 5.0, "max": 40.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 20.0, "min": 20.0, "max": 60.0, "unit": "mm", "provenance": "style"},
    "size": {"default": 12.0, "min": 11.0, "max": 14.0, "unit": "mm", "provenance": "style"},
    "relief": {"default": 0.8, "min": 0.4, "max": 2.0, "unit": "mm", "provenance": "style"},
}
MARGIN = 2.0  # design choice: free margin


def build(p, ctx):
    block = Box(p.width, p.depth, p.height, align=(Align.CENTER, Align.CENTER, Align.MIN))
    with BuildSketch(Plane.XZ.offset(p.depth / 2)) as words:
        Text("HOTEND", p.size)
    box = words.sketch.bounding_box()
    for text, face, what in ((box.size.X, p.width, "wide"), (box.size.Z, p.height, "tall")):
        if text > face - 2 * MARGIN:
            raise ValueError(f"the text is {text:.1f} mm {what}; use a smaller size")
    c = box.center()
    return {"block": block + Pos(-c.X, 0, p.height / 2 - c.Z) * extrude(words.sketch, p.relief)}
