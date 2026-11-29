"""Wall bracket: an L shelf bracket, mounted arm on top, wall leg down, a rib under the arm
on the face it prints on (+y up): nothing hangs. ST4.2 holes by the rib and the foot; gap
`ctx.fit.clearance` (no card: reported unverified).
Tags: bracket, shelf, wall mount, gusset, screw holes
"""

from build123d import *

from hotend_fit.cards import standards

PARAMS = {
    "arm": {"default": 60.0, "min": 40.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "width": {"default": 25.0, "min": 24.0, "max": 60.0, "unit": "mm", "provenance": "style"},
    "thick": {"default": 5.0, "min": 3.0, "max": 10.0, "unit": "mm", "provenance": "style"},
}
PRINT = {"bracket": {"up": "+y"}}
G = 0.4  # design choice: rib legs per arm; screw heads stay 0.5 mm clear


def build(p, ctx):
    s = standards.screw("ST4.2")
    d = s.diameter + 2 * ctx.fit.clearance("thread_free", s.diameter, printed_peg=False).gap
    t, top, h = p.thick, p.arm - p.thick, s.head_diameter / 2 + 0.5
    with BuildSketch(Plane.XZ) as side:
        Polygon((0, 0), (t, 0), (t, top), (p.arm, top), (p.arm, p.arm), (0, p.arm), align=None)
    with BuildSketch(Plane.XZ.offset(p.width / 2)) as rib:
        Polygon((t, top), (G * p.arm, top), (t, top - G * p.arm), align=None)
    body = extrude(side.sketch, p.width / 2, both=True) + extrude(rib.sketch, -t)
    for y, z in ((t - p.width / 2 + h, top - h), (0, 1.5 * d)):
        body -= Pos(0, y, z) * Rot(0, 90, 0) * Cylinder(d / 2, 3 * t)
    return {"bracket": body}
