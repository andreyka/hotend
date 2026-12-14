"""All prescribed dimensions are in millimetres."""
from build123d import Align, Box, Cylinder, Pos, SlotOverall, extrude

PARAMS = {
    "length": {"default": 100.0, "unit": "mm", "label": "length", "provenance": "measured"},
    "width": {"default": 60.0, "unit": "mm", "label": "width", "provenance": "measured"},
    "thickness": {"default": 12.0, "unit": "mm", "label": "thickness", "provenance": "measured"},
    "slot_length": {"default": 50.0, "unit": "mm", "label": "slot length", "provenance": "measured"},
    "slot_width": {"default": 12.0, "unit": "mm", "label": "slot width", "provenance": "measured"},
    "hole_diameter": {"default": 6.0, "unit": "mm", "label": "hole diameter", "provenance": "measured"},
    "outer_x": {"default": 40.0, "unit": "mm", "label": "outer x", "provenance": "measured"},
    "inner_x": {"default": 20.0, "unit": "mm", "label": "inner x", "provenance": "measured"},
    "row_y": {"default": 20.0, "unit": "mm", "label": "row y", "provenance": "measured"},
}

CONTRACT = {
    "name": "Slotted mounting plate",
    "parts": ["plate"],
    "requirements": [
        {"id": "envelope", "kind": "outer_max", "part": "plate",
         "size": [100, 60, 12], "provenance": "measured",
         "params": ["length", "width", "thickness"]}
    ],
}
USE = {
    "kind": "other", "purpose": "Slotted mounting plate",
    "characteristics": [
        {"id": "outside", "what": "Fits the specified outside dimensions",
         "part": "plate", "feature": "body", "proof": {"requirement": "envelope"}}
    ],
}


def build(p, ctx):
    base = (Align.CENTER, Align.CENTER, Align.MIN)
    solid = Box(p.length, p.width, p.thickness, align=base)
    # Slot length is end to end, including the two semicircular ends.
    slot = SlotOverall(p.slot_length, p.slot_width)
    solid -= extrude(slot, amount=p.thickness)
    drill = Cylinder(p.hole_diameter / 2, p.thickness, align=base)
    for x in (-p.outer_x, -p.inner_x, p.inner_x, p.outer_x):
        for y in (-p.row_y, p.row_y):
            solid -= Pos(x, y, 0) * drill
    return {"plate": solid}
