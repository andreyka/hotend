"""Spur gear train: two or three external gears on parallel Z shafts.

Pass XY centers and tooth counts in drive order. For sizing read_docs
"spur options" (fixed centers and signed speed ratio). For an idler try
[(0, 0), (27, 0), (27, 33)] and [14, 22, 22]. Each mesh reverses rotation.
Output rpm = input rpm times first / last tooth count, with that sign.
Flat is distance from shaft axis to the +X flat. Omit for a round bore.
Choose the radial bore gap for the process. Backlash is total tangential
play per mesh in mm. Check shaft play, printed resolution and tooth loads.
25 degree involutes with simplified radial roots. Retarget MOTION for
changed centers and counts. Put joint origins inside the tooth span.
Travel checks interference and initial mesh. Test fit on the printer.
Tags: spur gear, gearbox, train, idler, involute, shaft, backlash, pinion
"""

import math

from build123d import Box, Cylinder, Edge, Face, Pos, Vector, Wire, extrude

PARAMS = {
    "face": {"default": 6, "min": 4, "max": 10, "unit": "mm", "provenance": "style"},
    "backlash": {"default": 0.2, "min": 0.1, "max": 0.35, "unit": "mm", "provenance": "style"},
}
MOTION = {"paths": [{"id": "mesh", "steps": 6, "mechanism": {
    "joints": {
        "driver": {"kind": "revolute", "origin": [0, 0, 3], "axis": [0, 0, 1],
                   "travel": 25.7142857143},
        "driven": {"kind": "revolute", "origin": [27, 0, 3], "axis": [0, 0, 1]},
    },
    "links": [{"kind": "spur", "driver": "driver", "follower": "driven",
               "teeth": [14, 22], "module_mm": 1.5}],
}}]}


def gear(n, module, phase, face, backlash):
    pressure = math.radians(25)
    pitch = n * module / 2
    base = pitch * math.cos(pressure)
    root, tip = pitch - 1.25 * module, pitch + module
    step = math.tau / n
    # Share backlash evenly between gears, then between both flanks.
    half = step / 4 + math.tan(pressure) - pressure - backlash / (4 * pitch)
    start = math.sqrt(max(0, (root / base)**2 - 1))
    end = math.sqrt((tip / base)**2 - 1)
    flank = []
    for k in range(11):
        t = start + (end - start) * k / 10
        flank.append((base * math.hypot(1, t), half - t + math.atan(t)))
    if flank[-1][1] <= 0:
        raise ValueError("Backlash removes the tooth tip")

    def polar(r, a):
        return Vector(r * math.cos(a), r * math.sin(a), 0)

    edges = []
    for i in range(n):
        a = phase + i * step
        left = [polar(r, a - b) for r, b in flank]
        right = [polar(r, a + b) for r, b in flank]
        foot = flank[0][1]
        if root < base:
            edges.append(Edge.make_line(polar(root, a - foot), left[0]))
        edges.append(Edge.make_spline(left))
        edges.append(Edge.make_three_point_arc(left[-1], polar(tip, a), right[-1]))
        edges.append(Edge.make_spline(right[::-1]))
        if root < base:
            edges.append(Edge.make_line(right[0], polar(root, a + foot)))
        edges.append(Edge.make_three_point_arc(polar(root, a + foot),
                     polar(root, a + step / 2), polar(root, a + step - foot)))
    return extrude(Face(Wire(edges)), amount=face, dir=(0, 0, 1))


def train(centers, teeth, face, shaft, gap, backlash, flat=None):
    if len(teeth) not in (2, 3) or len(centers) != len(teeth):
        raise ValueError("Supply two or three centers and one tooth count per shaft")
    if any(n != int(n) or not 12 <= n <= 160 for n in teeth):
        raise ValueError("Use whole tooth counts from 12 to 160")
    if any(len(c) != 2 for c in centers):
        raise ValueError("Centers must be XY pairs")
    if min(face, shaft, backlash) <= 0 or gap < 0:
        raise ValueError("Need positive face, shaft and backlash and a nonnegative gap")
    phases = [0]
    for i in range(1, len(teeth)):
        x, y = centers[i - 1]
        dx, dy = centers[i][0] - x, centers[i][1] - y
        n, m = teeth[i - 1], teeth[i]
        size = 2 * math.hypot(dx, dy) / (n + m)
        if i == 1:
            module = size
        elif not math.isclose(size, module):
            raise ValueError("All meshes need the same module")
        # Opposing tooth fractions sum to one half at the line of centers.
        angle = math.atan2(dy, dx)
        phases.append(angle + math.pi + (n * (angle - phases[-1]) - math.pi) / m)
    if shaft / 2 + gap >= module * (min(teeth) / 2 - 1.25):
        raise ValueError("Bore reaches the tooth roots")
    if len(teeth) == 3 and math.dist(centers[0], centers[2]) <= module * (
            2 + (teeth[0] + teeth[2]) / 2):
        raise ValueError("Driver and output tip circles must stay separate")
    bore = Cylinder(shaft / 2 + gap, face + 2)
    if flat is not None:
        if not 0 < flat < shaft / 2 - gap:
            raise ValueError("Flat must retain engagement with the shaft")
        bore -= Pos(flat + gap + shaft / 2, 0, 0) * Box(shaft, 2 * shaft, face + 4)
    names = ["driver", "driven"] if len(teeth) == 2 else ["driver", "idler", "driven"]
    parts = {}
    for name, center, count, phase in zip(names, centers, teeth, phases):
        disk = gear(int(count), module, phase, face, backlash)
        parts[name] = Pos(*center) * (disk - Pos(0, 0, face / 2) * bore)
    return parts


def build(p, ctx):
    gap = ctx.fit.clearance("snug", 6, printed_peg=False).hole_delta
    return train([(0, 0), (27, 0)], [14, 22], p.face, 6, gap, p.backlash, 2)
