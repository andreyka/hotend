"""Line occupancy on the assembled B-rep. Distances are along a finite segment.

Intersect each solid separately. Crossings partition the segment into regions of
constant occupancy, including a region entirely inside a solid with no crossings.
Classify the regions independently and require agreement with the crossings.
"""

from __future__ import annotations

import json
import math
from itertools import pairwise

from .parts import NamedPart

_TOL = 1e-7  # OCCT intersection tolerance in mm
_EPS = 1e-6  # do not collapse an unresolved wall or gap into a rounded endpoint
_MAX_FACES = 4096
_MAX_HITS = 256
_TOO_COMPLEX = "segment profile too complex; select one part or a shorter segment"


def _runs(solid, line, edge, length, budget):
    """Strictly interior intervals for one solid, excluding ambiguous boundaries."""
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.BRepExtrema import BRepExtrema_DistShapeShape
    from OCP.ElCLib import ElCLib
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.IntCurveSurface import IntCurveSurface_In, IntCurveSurface_Out
    from OCP.TopAbs import TopAbs_IN, TopAbs_ON, TopAbs_OUT

    probe = IntCurvesFace_ShapeIntersector()
    probe.Load(solid.wrapped, _TOL)
    probe.Perform(line, -_EPS, length + _EPS)
    if not probe.IsDone():
        raise ValueError("incomplete segment intersection")
    if probe.NbPnt() > budget:
        raise ValueError(_TOO_COMPLEX)

    hits = []
    for i in range(1, probe.NbPnt() + 1):
        distance = probe.WParameter(i)
        if not math.isfinite(distance):
            raise ValueError("non-finite segment intersection")
        if not _EPS < distance < length - _EPS:
            raise ValueError("segment endpoint near a surface; move or extend the endpoint")
        # A seam on a cylinder can be ON its trimmed face. Accept a single
        # crossing there only when the solid classifier confirms the transition.
        transition = probe.Transition(i)
        if (probe.State(i) not in (TopAbs_IN, TopAbs_ON)
                or transition not in (IntCurveSurface_In, IntCurveSurface_Out)):
            raise ValueError("segment touches a surface ambiguously; offset it slightly")
        hits.append((distance, transition == IntCurveSurface_In))
    hits.sort()

    if not hits:
        # A line lying along a face can have no isolated intersections. Verify
        # separation from every shell (including the walls of enclosed cavities).
        for shell in solid.shells():
            gap = BRepExtrema_DistShapeShape(edge.wrapped, shell.wrapped)
            if not gap.IsDone() or not _EPS < gap.Value() < math.inf:
                raise ValueError("segment may touch a surface; offset it slightly")

    classifier = BRepClass3d_SolidClassifier(solid.wrapped)

    def inside(distance):
        classifier.Perform(ElCLib.Value_s(distance, line), _TOL)
        state = classifier.State()
        if state not in (TopAbs_IN, TopAbs_OUT):
            raise ValueError("ambiguous segment occupancy; offset it slightly")
        return state == TopAbs_IN

    bounds = [0.0, *(d for d, _ in hits), length]
    runs, states = [], []
    for a, b in pairwise(bounds):
        if b - a <= _EPS:
            raise ValueError("segment crossings too close to resolve; offset it slightly")
        occupied = inside((a + b) / 2)
        states.append(occupied)
        if occupied:
            runs.append((a, b))
    if inside(0) != states[0] or inside(length) != states[-1]:
        raise ValueError("inconsistent segment endpoint")
    for i, (_, entering) in enumerate(hits):
        if states[i] == entering or states[i + 1] != entering:
            raise ValueError("inconsistent segment crossing; offset it slightly")
    return runs, len(hits)


def profile(parts: list[NamedPart], start, end, expect: str | None) -> dict:
    from build123d import Edge
    from OCP.gp import gp_Dir, gp_Lin, gp_Pnt
    from OCP.TopAbs import TopAbs_FACE
    from OCP.TopExp import TopExp_Explorer

    length = math.dist(start, end)
    if length <= _EPS or not parts:
        raise ValueError("segment requires distinct endpoints and at least one part")
    line = gp_Lin(gp_Pnt(*start), gp_Dir(*(b - a for a, b in zip(start, end, strict=True))))
    edge = Edge.make_line(tuple(start), tuple(end))
    spans = []
    cuts = {0.0, length}
    faces_left, hits_left = _MAX_FACES, _MAX_HITS
    for part in parts:
        faces = TopExp_Explorer(part.shape.wrapped, TopAbs_FACE)
        while faces.More():
            if not faces_left:
                raise ValueError(_TOO_COMPLEX)
            faces_left -= 1
            faces.Next()
        solids = part.solids
        if not solids or not part.shape.is_valid:
            raise ValueError(f"expected valid solids in '{part.name}'")
        for solid in solids:
            try:
                runs, hits = _runs(solid, line, edge, length, hits_left)
            except ValueError as exc:
                raise ValueError(f"part '{part.name}': {exc}") from exc
            hits_left -= hits
            for a, b in runs:
                spans.append((a, b, part.name))
                cuts.update((a, b))

    # Count the union once, preserving all owners when parts overlap.
    intervals, material = [], []
    for a, b in pairwise(sorted(cuts)):
        if b - a <= _EPS:
            raise ValueError("assembly boundaries too close to resolve; select one part")
        owners = sorted({name for lo, hi, name in spans if lo <= a and b <= hi})
        if owners:
            material.append(b - a)
        if intervals and owners == intervals[-1]["parts"]:
            intervals[-1]["end_mm"] = round(b, 6)
        else:
            intervals.append({"start_mm": round(a, 6), "end_mm": round(b, 6), "parts": owners})

    filled = math.fsum(material)
    result = {"length_mm": round(length, 6), "material_mm": round(filled, 6),
              "void_mm": round(length - filled, 6), "intervals": intervals}
    if expect is not None:
        if expect == "material":
            matches = all(row["parts"] for row in intervals)
            # Merely touching solids have no strictly interior point at their join.
            if matches and any(not any(a < t < b for a, b, _ in spans)
                               for t in cuts if 0 < t < length):
                raise ValueError("material meets only at a boundary; inspect each solid separately")
        else:
            matches = not spans
        result.update(expect=expect, matches=matches)
    # Leave room for the envelope in the gateway's 1500-byte result line.
    if len(json.dumps(result)) > 1400:
        raise ValueError(_TOO_COMPLEX)
    return result
