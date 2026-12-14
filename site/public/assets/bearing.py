"""Hotend example • Bearing block, dimensions in mm. Check fit before use."""
from build123d import *

PARAMS = {
    "width": {"default": 112.0, "min": 108.0, "max": 140.0, "unit": "mm", "label": "Base width", "provenance": "style"},
    "depth": {"default": 70.0, "min": 66.0, "max": 80.0, "unit": "mm", "label": "Base depth", "provenance": "style"},
    "bore": {"default": 32.0, "min": 26.0, "max": 36.0, "unit": "mm", "label": "Through bore", "provenance": "style"},
}

def build(p, ctx):
    w, d = p["width"], p["depth"]
    z, r = 53, 31
    # Foot with four recessed mounting holes.
    base = Box(w, d, 11, align=(Align.CENTER, Align.CENTER, Align.MIN))
    base = fillet(base.edges().filter_by(Axis.Z), 10)
    base = fillet(base.edges().group_by(Axis.Z)[-1], 1.5)
    base = chamfer(base.edges().group_by(Axis.Z)[0], 0.8)
    for x in (-1, 1):
        for y in (-1, 1):
            hole = Pos(x*(w/2-13),y*(d/2-13),0)
            base -= hole * Cylinder(4.5, 32)
            base -= hole * Pos(0,0,11) * Cylinder(8, 8)
    # Upright web. A circular cutout leaves two legs.
    outline = Plane.XZ * Polygon((-38,9), (38,9),(28,55),(-28,55),align=None)
    web = extrude(outline, amount=11, both=True)
    web = fillet(web.edges().filter_by(Axis.Z, reverse=True).filter_by(Axis.Y,reverse=True),1.25)
    def boss(radius,length,offset=0):
        return Pos(0,offset,z) * Rot(90,0,0) * Cylinder(radius,length)
    body = boss(r,36)
    body = fillet(body.edges().filter_by(GeomType.CIRCLE),1.8)
    rim = boss(25,43)
    rim = fillet(rim.edges().filter_by(GeomType.CIRCLE),1)
    block = base + web + body + rim
    # Stiffening ribs.
    for x in (-21,21):
        cross = Plane.YZ * Polygon((-30,10), (30,10), (30,13), (15,44), (-15,44), (-30,13),align=None)
        rib = Pos(x,0,0) * extrude(cross, amount=4, both=True)
        rib = fillet(rib.edges(),1.15)
        block += rib
    arch = Pos(0,0,7) * Rot(90,0,0) * Cylinder(13,34)
    block -= (arch & Pos(0,0,31)*Box(32,40,40))
    block -= boss(p["bore"]/2,65)
    for side in (-1,1):
        block -= boss(20.5,10,side*23.5)
    return block

