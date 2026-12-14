"""All prescribed dimensions are in millimetres."""
from build123d import Align, Box, Cylinder, Pos

PARAMS = {
    "base_x": {"default": 60.0, "unit": "mm", "label": "base x", "provenance": "measured"},
    "base_y": {"default": 40.0, "unit": "mm", "label": "base y", "provenance": "measured"},
    "base_z": {"default": 10.0, "unit": "mm", "label": "base z", "provenance": "measured"},
    "middle_x": {"default": 40.0, "unit": "mm", "label": "middle x", "provenance": "measured"},
    "middle_y": {"default": 30.0, "unit": "mm", "label": "middle y", "provenance": "measured"},
    "middle_z": {"default": 10.0, "unit": "mm", "label": "middle z", "provenance": "measured"},
    "top_x": {"default": 20.0, "unit": "mm", "label": "top x", "provenance": "measured"},
    "top_y": {"default": 20.0, "unit": "mm", "label": "top y", "provenance": "measured"},
    "top_z": {"default": 10.0, "unit": "mm", "label": "top z", "provenance": "measured"},
    "hole_diameter": {"default": 6.0, "unit": "mm", "label": "hole diameter", "provenance": "measured"},
    "hole_x": {"default": 15.0, "unit": "mm", "label": "hole x", "provenance": "measured"},
    "hole_y": {"default": 10.0, "unit": "mm", "label": "hole y", "provenance": "measured"},
}

CONTRACT = {
    "name": "Three level stepped block",
    "parts": ["block"],
    "requirements": [
        {"id": "envelope", "kind": "outer_max", "part": "block",
         "size": [60, 40, 30], "provenance": "measured",
         "params": ["base_x", "base_y", "base_z", "middle_z", "top_z"]}
    ],
}
USE = {
    "kind": "other", "purpose": "Three level stepped block",
    "characteristics": [
        {"id": "outside", "what": "Fits the specified outside dimensions",
         "part": "block", "feature": "body", "proof": {"requirement": "envelope"}}
    ],
}


def build(p, ctx):
    base = (Align.CENTER, Align.CENTER, Align.MIN)
    solid = Box(p.base_x, p.base_y, p.base_z, align=base)
    solid += Pos(0, 0, p.base_z) * Box(p.middle_x, p.middle_y, p.middle_z, align=base)
    top_start = p.base_z + p.middle_z
    solid += Pos(0, 0, top_start) * Box(p.top_x, p.top_y, p.top_z, align=base)
    drill = Cylinder(p.hole_diameter / 2, top_start + p.top_z, align=base)
    for x in (-p.hole_x, p.hole_x):
        for y in (-p.hole_y, p.hole_y):
            solid -= Pos(x, y, 0) * drill
    return {"block": solid}
