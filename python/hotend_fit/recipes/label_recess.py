"""Label recess: a shallow pocket for a sticker or a card in a block sized from the label,
with a rim around it.

The pocket is the label and a loose gap from `ctx.fit.clearance` (reported unverified);
its corners are rounded by no more than the gap, so a square label clears them. Make the
depth whole layers (0.6 mm is three of 0.2 mm).
Tags: label, recess, sticker, engraving
"""

from build123d import *

PARAMS = {
    "label_w": {"default": 50.0, "min": 10.0, "max": 180.0, "unit": "mm",
                "provenance": "guessed", "label": "Label width (measure yours)"},
    "label_h": {"default": 20.0, "min": 5.0, "max": 180.0, "unit": "mm",
                "provenance": "guessed", "label": "Label height (measure yours)"},
    "rim": {"default": 5.0, "min": 1.2, "max": 20.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 10.0, "min": 3.0, "max": 50.0, "unit": "mm", "provenance": "style"},
    "recess": {"default": 0.6, "min": 0.2, "max": 2.0, "unit": "mm", "provenance": "style"},
}


def build(p, ctx):
    gw, gh = (ctx.fit.clearance("loose", n, printed_peg=False).hole_delta
              for n in (p.label_w, p.label_h))
    w, h = p.label_w + 2 * gw, p.label_h + 2 * gh
    block = Box(w + 2 * p.rim, h + 2 * p.rim, p.height,
                align=(Align.CENTER, Align.CENTER, Align.MIN))
    with BuildSketch(Plane.XY.offset(p.height)) as label:
        RectangleRounded(w, h, min(gw, gh))
    return {"block": block - extrude(label.sketch, amount=-p.recess)}
