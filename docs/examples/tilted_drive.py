"""A two-stage winch drive with a diagonal jackshaft. All lengths in mm.

The speed target is unloaded. These four wheels require external shafts,
bearings and positive fastening. Check those and the printed tooth fit
before relying on the drive. The example does not specify a lifting load.
"""

from hotend_fit.gearing import bevel_train

PARAMS = {
    "motor_bore": {"default": 4.0, "min": 3, "max": 5, "unit": "mm", "provenance": "guessed"},
    "shaft_bore": {"default": 5.0, "min": 4, "max": 6, "unit": "mm", "provenance": "guessed"},
    "drum_bore": {"default": 6.0, "min": 5, "max": 7, "unit": "mm", "provenance": "guessed"},
    "backlash": {"default": 0.24, "min": 0.18, "max": 0.3, "unit": "mm", "provenance": "guessed"},
}

USE = {"kind": "other", "purpose": "Drive a drum at 0.6 times motor speed",
       "characteristics": [
           {"id": "coupling", "what": "Two wheels turn on one diagonal shaft",
            "feature": "Common shaft bore on both stages",
            "proof": {"cannot_check": "Supply a shaft and verify the fastening under load."}},
           {"id": "drive", "what": "The unloaded drum follows the motor",
            "feature": "Two right-angle reductions",
            "proof": {"cannot_check": "Check backlash and friction on assembled hardware."}},
       ]}

# Positive rotation follows the right hand rule about each directed axis.
# The jackshaft's two outward axes point in opposite directions.
MOTION = {"paths": [{"id": "turn", "steps": 4, "mechanism": {
    "rpm": 60,
    "joints": {
        "motor": {"kind": "revolute", "axis": [0, 0, -1], "origin": [3, -7, 24], "travel": 30},
        "large": {"kind": "revolute", "axis": [3, 4, 0], "origin": [9.3, 1.4, 10]},
        "small": {"kind": "revolute", "axis": [-3, -4, 0], "origin": [24.6, 21.8, 10]},
        "drum": {"kind": "revolute", "axis": [4, -3, 0], "origin": [41.96, 26.28, 10], "travel": 18},
    },
    "links": [
        {"kind": "bevel", "driver": "motor", "follower": "large", "teeth": [12, 16], "module_mm": 1.75},
        {"kind": "shaft", "driver": "large", "follower": "small"},
        {"kind": "bevel", "driver": "small", "follower": "drum", "teeth": [16, 20], "module_mm": 1.4},
    ],
}}]}


def build(p, ctx):
    holes = {"motor": p.motor_bore, "large": p.shaft_bore,
             "small": p.shaft_bore, "drum": p.drum_bore}
    return bevel_train(MOTION["paths"][0], bore=holes, face_fraction=0.25, backlash=p.backlash)
