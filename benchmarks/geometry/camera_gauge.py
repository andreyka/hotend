"""Fit gauge for a synthetic square-corner 80 x 130 x 10 mm body.
The 25 x 80 x 4 mm camera bar reaches the top edge. Insertion is from +Z.
This open cradle tests clearance and support. It has no retaining lip.
"""

from build123d import *

PARAMS = {
    "width": {"default": 80.0, "label": "Body width", "provenance": "measured"},
    "length": {"default": 130.0, "label": "Body length", "provenance": "measured"},
    "thick": {"default": 10.0, "label": "Body thickness", "provenance": "measured"},
    "bar": {"default": 25.0, "label": "Bar length from top edge", "provenance": "measured"},
    "rise": {"default": 4.0, "label": "Bar protrusion", "provenance": "measured"},
    "wall": {"default": 2.2, "min": 1.8, "max": 3.0, "label": "Side wall", "provenance": "style"},
    "scoop": {"default": 11.0, "min": 8.0, "max": 15.0, "label": "Finger scoop radius", "provenance": "style"},
}
CONTRACT = {"name": "Camera clearance gauge", "parts": ["cradle"], "requirements": [
    {"id": "body_room", "kind": "cavity_min", "part": "cradle", "size": [80, 130, 10],
     "params": ["width", "length", "thick"], "provenance": "measured"},
    {"id": "insertion", "kind": "keepout_box", "part": "cradle",
     "center": [0, 0, 8.6], "size": [80, 130, 14], "provenance": "measured",
     "params": ["width", "length", "thick"]},
    {"id": "camera", "kind": "keepout_box", "part": "cradle",
     "center": [0, 52.5, -0.4], "size": [80, 25, 4],
     "params": ["width", "length", "bar", "rise"], "provenance": "measured"},
    {"id": "shell", "kind": "wall_min", "part": "cradle", "value": 1.2,
     "params": ["wall", "scoop"], "provenance": "style"},
]}
USE = {"kind": "other", "purpose": "Test a square phone envelope and a flush full-width camera bar",
       "characteristics": [
           {"id": "seats", "what": "Body lowers in from above", "feature": "inner walls",
            "proof": {"requirement": "insertion"}},
           {"id": "bar_free", "what": "Bar clears the back", "feature": "end window",
            "proof": {"requirement": "camera"}}]}


def build(p, ctx):
    gap = ctx.fit.clearance("loose", p.width, printed_peg=False).hole_delta
    floor = 1.6
    top = floor + p.thick + 1.0
    w, h = p.width + 2 * gap, p.length + 2 * gap
    outer = extrude(RectangleRounded(w + 2 * p.wall, h + 2 * p.wall, p.wall + gap), amount=top)
    outer = chamfer(outer.edges().group_by(Axis.Z)[0], length=0.4)
    outer = fillet(outer.edges().group_by(Axis.Z)[-1], radius=0.6)
    pocket = Pos(0, 0, floor) * extrude(RectangleRounded(w, h, gap), amount=top)
    gauge = outer - pocket
    cy = (p.length - p.bar) / 2
    window = RectangleRounded(w, p.bar + 2 * gap, gap)
    gauge -= Pos(0, cy, floor - p.rise - 1) * extrude(window, amount=p.rise + 2)
    grip = Rot(0, 90, 0) * Cylinder(p.scoop, w + 2 * p.wall + 4)
    gauge -= Pos(0, -10, top + p.scoop - 5) * grip
    return {"cradle": gauge}
