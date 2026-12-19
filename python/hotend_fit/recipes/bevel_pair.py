"""Bevel gears: a matched right-angle drive between intersecting shafts.

The signed axes point from the shared pitch apex to each gear. Keep one tooth
opposite a gap. Rotation about these outward axes has ratio -driver/driven.
Two wheels on one shaft share the same world rotation, even on opposite ends.
Backlash is the total tangential gap at the outer pitch circle in mm. This
approximate, faceted involute is for a prototype. Check the bore fit, print a
test pair and check free rotation under load. Round seats need a separate way
to lock the gears. No fit card verifies the tooth contact or torque.
For several stages in Hotend, read_docs "bevel train".
Tags: bevel gears, right angle, gearbox, pitch cone, shaft, transmission
"""

import math

from build123d import Cylinder, Plane, Solid, Wire

PARAMS = {
    "bore": {"default": 6.0, "unit": "mm", "label": "Bore diameter (measure)", "provenance": "guessed"},
    "gap": {"default": 0.28, "unit": "mm", "label": "Backlash (measure)", "provenance": "guessed"},
}
USE = {"kind": "other", "purpose": "Turn drive through 90 degrees", "characteristics": [
    {"id": "mesh", "what": "Teeth turn together", "feature": "Matched tapered flanks",
     "proof": {"cannot_check": "Sampled clearance cannot verify torque transfer."}},
]}
# At mid-face the module is 2 * (1 - 0.28 / 2) = 1.72 mm.
MOTION = {"paths": [{"id": "mesh", "steps": 4, "mechanism": {
    "joints": {
        "pinion": {"kind": "revolute", "origin": [0, 0, 13.76], "axis": [0, 0, 1], "travel": 30},
        "wheel": {"kind": "revolute", "origin": [10.32, 0, 0], "axis": [1, 0, 0], "travel": -22.5},
    },
    "links": [{"kind": "bevel", "driver": "pinion", "follower": "wheel",
               "teeth": [12, 16], "module_mm": 1.72}],
}}]}


def bevel_pair(apex, driver_axis, driven_axis, teeth, module, bore, *,
               face_fraction=0.28, backlash=0.1, driven_bore=None):
    """Return two gears. The driven bore defaults to the driver bore, both diameters in mm."""
    axes = {"+x": (1, 0, 0), "-x": (-1, 0, 0), "+y": (0, 1, 0),
            "-y": (0, -1, 0), "+z": (0, 0, 1), "-z": (0, 0, -1)}
    if driver_axis not in axes or driven_axis not in axes or driver_axis[1] == driven_axis[1]:
        raise ValueError("Use two perpendicular signed axes")
    a, b = teeth
    if not (12 <= min(a, b) <= max(a, b) <= min(120, 2 * min(a, b)) and
            a == int(a) and b == int(b)):
        raise ValueError("Use integer tooth counts from 12 to 120 and ratios up to 2:1")
    if driven_bore is None:
        driven_bore = bore
    if not (0 < bore and 0 < driven_bore and 0 < module and 0 < backlash < 0.4 * module
            and 0 < face_fraction <= 1 / 3):
        raise ValueError("Check bore, module, backlash and face fraction")

    def gear(n, other, axis, toward, phase, diameter):
        # Equivalent spur gear on the back cone, projected onto a plane normal to the shaft.
        radius, reach = module * n / 2, module * other / 2
        cosine = math.cos(math.atan(n / other))
        virtual = radius / cosine
        alpha = math.radians(20)
        # Split the backlash between gears, then equally between the two flanks.
        pitch_half = (math.pi / 2 - backlash / (2 * module)) / n
        flank = []
        for level in (-1.15, -0.55, 0, 0.4, 0.8):
            h = level * module
            t = math.acos(min(1, virtual * math.cos(alpha) / (virtual + h)))
            half = pitch_half + (math.tan(alpha) - alpha - math.tan(t) + t) / cosine
            flank.append((radius + h / cosine, half))
        # At the toe even the chords between adjacent root points must clear the bore.
        if (1 - face_fraction) * flank[0][0] * math.cos(math.pi / n) <= diameter / 2:
            raise ValueError("Bore reaches the root of the small end")
        points = []
        for i in range(int(n)):
            center = (2 * i + phase) * math.pi / n
            for side, edge in ((-1, flank), (1, flank[::-1])):
                for r, half in edge:
                    angle = center + side * half
                    points.append((r * math.cos(angle), r * math.sin(angle)))
        sections = [Wire.make_polygon([(x * k, y * k, reach * k) for x, y in points], close=True)
                    for k in (1 - face_fraction, 1)]
        blank = Solid.make_loft(sections, ruled=True)
        part = blank - Cylinder(diameter / 2, 3 * reach)
        return Plane(origin=apex, x_dir=axes[toward], z_dir=axes[axis]).location * part

    return (gear(a, b, driver_axis, driven_axis, 0, bore),
            gear(b, a, driven_axis, driver_axis, 1, driven_bore))


def build(p, ctx):
    a, b = bevel_pair((0, 0, 0), "+z", "+x", (12, 16), 2.0, p.bore, backlash=p.gap)
    return {"pinion": a, "wheel": b}
