"""Motion gate: check a quarter turn at 17 positions.

Move the stop to (20, 20, 5) to see a collision during the swing even though
both ends are clear. For a slider replace "rotate" and its object with
"translate": [0, 60, 0]. List other moving parts in the same moves array.
A pass covers sampled poses only. Thin obstacles can fall between samples.
Check fit separately and test the physical assembly.
Tags: motion, travel, movement, swing
"""

from build123d import Box, Pos

PARAMS = {
    "length": {"default": 36.0, "min": 28.0, "max": 40.0, "unit": "mm", "provenance": "style"},
}

USE = {"kind": "other", "purpose": "Check a gate swing past a stop", "characteristics": [
    {"id": "travel", "part": "gate", "what": "The gate clears the stop through a quarter turn",
     "feature": "The stop sits outside the gate's arc",
     "proof": {"cannot_check": "The motion check samples poses. Test travel between them."}},
]}

MOTION = {"paths": [{
    "id": "open",
    "steps": 16,
    "moves": [
        {"part": "gate", "rotate": {
            "origin": [0, 0, 0], "axis": [0, 0, 1], "degrees": 90
        }},
    ],
}]}


def build(p, ctx):
    return {
        "gate": Pos(2 + p.length / 2, 0, 5) * Box(p.length, 4, 10),
        "stop": Pos(36, 36, 5) * Box(4, 4, 10),
    }
