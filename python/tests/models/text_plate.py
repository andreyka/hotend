"""A name plate with raised text: the one sample whose build looks up a font."""

from build123d import *

PARAMS = {
    "width": {"default": 70.0, "min": 40.0, "max": 120.0, "unit": "mm",
              "label": "Width", "provenance": "style"},
    "text_size": {"default": 9.0, "min": 6.0, "max": 14.0, "unit": "mm",
                  "label": "Text size", "provenance": "style"},
}


def build(p, ctx):
    with BuildPart() as plate:
        Box(p["width"], 22, 3, align=(Align.CENTER, Align.CENTER, Align.MIN))
        with BuildSketch(Plane.XY.offset(3)):
            Text("HOTEND", p["text_size"])
        extrude(amount=1.2)
    return {"plate": plate.part}
