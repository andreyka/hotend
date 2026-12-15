"""One pitch of a two-gear reduction. Model units are millimetres.

The 5 mm bores, axes and 0.2 mm extra center distance are design assumptions.
Check the mesh on the intended printer before relying on the pair.
"""

from bd_warehouse.gear import SpurGear
from build123d import Cylinder, Pos, Rot

PARAMS = {
    "width": {"default": 6, "min": 5, "max": 9, "unit": "mm", "provenance": "style"},
}

CONTRACT = {"name": "Spur pair", "parts": ["pinion", "wheel"], "requirements": [
    {"id": "input", "kind": "through_bore", "part": "pinion", "axis": "z",
     "center": [0, 0, 0], "diameter": 5, "length": 5, "min_wall": 2, "provenance": "guessed"},
    {"id": "output", "kind": "through_bore", "part": "wheel", "axis": "z",
     "center": [36.2, 0, 0], "diameter": 5, "length": 5, "min_wall": 2, "provenance": "guessed"},
]}

USE = {"kind": "other", "purpose": "Transmit a turn at half speed", "characteristics": [
    {"id": "drive", "part": "pinion", "what": "Input bore on the driving axis",
     "feature": "Straight bore", "proof": {"requirement": "input"}},
    {"id": "driven", "part": "wheel", "what": "Output bore on the driven axis",
     "feature": "Straight bore", "proof": {"requirement": "output"}},
    {"id": "reduction", "part": "wheel", "what": "Opposite rotation at half speed",
     "feature": "12 teeth drive 24, with independent bores",
     "proof": {"cannot_check": "Verify loaded motion and printed backlash on the shafts."}},
]}

ASSEMBLY = {"pinion": {"mate": "wheel.teeth", "note": "Parallel axes 36.2 mm apart"}}

MOTION = {"paths": [{
    "id": "mesh", "steps": 8,
    "mechanism": {
        "joints": {
            "pinion": {"kind": "revolute", "axis": [0, 0, 1], "origin": [0, 0, 0], "travel": 30},
            "wheel": {"kind": "revolute", "axis": [0, 0, 1], "origin": [36.2, 0, 0], "travel": -15},
        },
        "links": [{"kind": "spur", "driver": "pinion", "follower": "wheel",
                   "teeth": [12, 24], "module_mm": 2, "offset_mm": 0.2}],
    },
}]}


def build(p, ctx):
    def gear(teeth):
        return SpurGear(2, teeth, 20, p.width) - Cylinder(2.5, p.width + 2)

    return {"pinion": gear(12), "wheel": Pos(36.2, 0, 0) * Rot(Z=7.5) * gear(24)}
