"""All prescribed dimensions are in millimetres."""
from build123d import Align, Cylinder, Pos
from math import cos, radians, sin

PARAMS = {
    "outer_diameter": {"default": 50.0, "unit": "mm", "label": "outer diameter", "provenance": "measured"},
    "bore_diameter": {"default": 30.0, "unit": "mm", "label": "bore diameter", "provenance": "measured"},
    "height": {"default": 12.0, "unit": "mm", "label": "height", "provenance": "measured"},
    "bolt_diameter": {"default": 4.0, "unit": "mm", "label": "bolt diameter", "provenance": "measured"},
    "bolt_circle": {"default": 40.0, "unit": "mm", "label": "bolt circle", "provenance": "measured"},
}

CONTRACT = {
    "name": "Six bolt ring",
    "parts": ["ring"],
    "requirements": [
        {"id": "envelope", "kind": "outer_max", "part": "ring",
         "size": [50, 50, 12], "provenance": "measured",
         "params": ["outer_diameter", "height"]}
    ],
}
USE = {
    "kind": "other", "purpose": "Six bolt ring",
    "characteristics": [
        {"id": "outside", "what": "Fits the specified outside dimensions",
         "part": "ring", "feature": "body", "proof": {"requirement": "envelope"}}
    ],
}


def build(p, ctx):
    base = (Align.CENTER, Align.CENTER, Align.MIN)
    solid = Cylinder(p.outer_diameter / 2, p.height, align=base)
    solid -= Cylinder(p.bore_diameter / 2, p.height, align=base)
    drill = Cylinder(p.bolt_diameter / 2, p.height, align=base)
    radius = p.bolt_circle / 2
    for degrees in range(0, 360, 60):
        angle = radians(degrees)
        solid -= Pos(radius * cos(angle), radius * sin(angle), 0) * drill
    return {"ring": solid}
