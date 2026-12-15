"""Phone or tablet stand: slide a cased device down the back.
Swap device width and height for landscape. Test printed fit and stability.
The reference is a box. Include protrusions in the sizes. Cable access is untested.
Tags: phone stand, tablet stand, holder, desk
"""

import math

from build123d import *

PARAMS = {
    "thick": {"default": 12.0, "min": 6.0, "max": 30.0, "provenance": "guessed",
              "label": "Cased thickness (measurement optional)"},
    "device_w": {"default": 78.0, "min": 50.0, "max": 310.0, "provenance": "guessed",
                 "label": "Cased width (measurement optional)"},
    "device_h": {"default": 160.0, "min": 50.0, "max": 310.0, "provenance": "guessed",
                 "label": "Cased height (measurement optional)"},
    "mass": {"default": 220.0, "min": 90.0, "max": 1200.0, "unit": "g", "provenance": "guessed",
             "label": "Cased mass (measurement optional)"},
    "angle": {"default": 65.0, "min": 50.0, "max": 80.0, "unit": "deg", "provenance": "style"},
    "width": {"default": 70.0, "min": 40.0, "max": 200.0, "provenance": "style"},
    "back": {"default": 90.0, "min": 50.0, "max": 160.0, "provenance": "style"},
}
PRINT = {"stand": {"up": "+y"}}
CONTRACT = {"name": "stand", "parts": ["stand"], "requirements": [
    {"id": "slot", "kind": "reference_fit", "reference": "device", "fit_class": "loose",
     "params": ["device_w", "device_h", "thick"], "provenance": "guessed"},
    {"id": "load", "kind": "stability", "reference": "device", "mass": "mass",
     "params": ["mass"], "provenance": "guessed"}]}
USE = {"kind": "stand", "holds": "device", "characteristics": [
    {"id": "seat", "what": "Room for the case", "feature": "slot",
     "proof": {"requirement": "slot", "aspect": "room"}},
    {"id": "goes_in", "what": "Slides in from above", "feature": "open top",
     "proof": {"requirement": "slot", "aspect": "insertion"}},
    {"id": "stable", "what": "Resists tipping", "feature": "heel",
     "proof": {"requirement": "load"}}], "caveats": [
    {"id": "narrow_base", "what": "A narrow stand tips", "handled_by": "stable"},
    {"id": "lip_breaks_on_layers", "what": "Lip splits", "accepted": "print on its side"},
    {"id": "heat_softens", "what": "PLA softens", "accepted": "indoor desk away from sun"}]}


def build(p, ctx):
    device = ctx.thing("device", width="device_w", height="device_h", depth="thick")
    slot = device.reference.pocket("loose", ctx=ctx, shape="box", direction="+y", name="slot")
    room = slot.room().bounding_box()
    a = math.radians(p.angle)
    c, s = math.cos(a), math.sin(a)
    up, front = Vector(c, 0, s), Vector(-s, 0, c)
    seat = Vector(10 + s * room.size.Z, 0, 6)
    origin = seat + up * (p.device_h / 2) - front * room.min.Z
    slot.place(Plane(origin, x_dir=(0, -1, 0), z_dir=front))
    lip = seat + front * room.size.Z
    top = seat + up * p.back
    heel = max(top.X + 15, origin.X + 60)
    with BuildSketch(Plane.XZ) as side:
        Polygon((0, 0), (heel, 0), (heel, 6), (seat.X + 8, 6), (top.X + 6, top.Z),
                (top.X, top.Z), (seat.X, 6), (10, lip.Z), (10 + 8 * c, lip.Z + 8 * s),
                (0, lip.Z + 8 * s), align=None)
    return {"stand": extrude(side.sketch, amount=p.width / 2, both=True)}
