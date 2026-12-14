"""All prescribed dimensions are in millimetres."""
from build123d import Align, Cylinder, Pos

PARAMS = {
    "base_diameter": {"default": 40.0, "unit": "mm", "label": "base diameter", "provenance": "measured"},
    "base_height": {"default": 8.0, "unit": "mm", "label": "base height", "provenance": "measured"},
    "boss_diameter": {"default": 24.0, "unit": "mm", "label": "boss diameter", "provenance": "measured"},
    "boss_height": {"default": 12.0, "unit": "mm", "label": "boss height", "provenance": "measured"},
    "bore_diameter": {"default": 12.0, "unit": "mm", "label": "bore diameter", "provenance": "measured"},
    "bolt_diameter": {"default": 5.0, "unit": "mm", "label": "bolt diameter", "provenance": "measured"},
    "bolt_circle": {"default": 30.0, "unit": "mm", "label": "bolt circle", "provenance": "measured"},
}

CONTRACT = {
    "name": "Two step flange spacer",
    "parts": ["flange"],
    "requirements": [
        {"id": "envelope", "kind": "outer_max", "part": "flange",
         "size": [40, 40, 20], "provenance": "measured",
         "params": ["base_diameter", "base_height", "boss_height"]}
    ],
}
USE = {
    "kind": "other", "purpose": "Two step flange spacer",
    "characteristics": [
        {"id": "outside", "what": "Fits the specified outside dimensions",
         "part": "flange", "feature": "body", "proof": {"requirement": "envelope"}}
    ],
}


def build(p, ctx):
    base = (Align.CENTER, Align.CENTER, Align.MIN)
    solid = Cylinder(p.base_diameter / 2, p.base_height, align=base)
    boss = Cylinder(p.boss_diameter / 2, p.boss_height, align=base)
    solid += Pos(0, 0, p.base_height) * boss
    height = p.base_height + p.boss_height
    solid -= Cylinder(p.bore_diameter / 2, height, align=base)
    drill = Cylinder(p.bolt_diameter / 2, height, align=base)
    radius = p.bolt_circle / 2
    for x, y in ((radius, 0), (0, radius), (-radius, 0), (0, -radius)):
        solid -= Pos(x, y, 0) * drill
    return {"flange": solid}
