"""Sample an external gear in the declared working plane on its trusted B-rep.

The profile check measures repetition, material and clearance at the pitch
circle. It does not establish conjugate action, strength or printability.
"""

from __future__ import annotations

import math

_SAMPLES = 12  # per pitch, two radial measurements per line
_MAX_FACES = 4096
_MAX_HITS = 256
_TOL = 1e-7


def _section(shape, origin, axis, pitch, teeth):
    """Return the outer radius at each angle and detect closed slots past pitch."""
    from OCP.Bnd import Bnd_Box
    from OCP.BRepBndLib import BRepBndLib
    from OCP.gp import gp_Ax2, gp_Dir, gp_Lin, gp_Pnt
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.TopAbs import TopAbs_FACE, TopAbs_IN
    from OCP.TopExp import TopExp_Explorer

    solid = shape.wrapped
    faces = TopExp_Explorer(solid, TopAbs_FACE)
    for _ in range(_MAX_FACES):
        if not faces.More():
            break
        faces.Next()
    if faces.More() or len(shape.solids()) != 1:
        raise ValueError("expected one bounded solid")

    bounds = Bnd_Box()
    BRepBndLib.Add_s(solid, bounds, False)
    lo, hi = bounds.CornerMin().Coord(), bounds.CornerMax().Coord()
    span = 1 + math.hypot(*(max(abs(x - a), abs(x - b)) for x, a, b in zip(origin, lo, hi, strict=True)))
    if not math.isfinite(span):
        raise ValueError("invalid profile bounds")

    center = gp_Pnt(*origin)
    frame = gp_Ax2(center, gp_Dir(*axis))
    u, v = frame.XDirection().Coord(), frame.YDirection().Coord()
    probe = IntCurvesFace_ShapeIntersector()
    probe.Load(solid, _TOL)
    n = teeth * _SAMPLES
    radii = [0.0] * n
    enclosed = False
    interior = [False] * n
    # Offset avoids repeatedly hitting seams at exact whole pitch angles.
    offset = math.sqrt(2) - 1
    for i in range(n // 2):
        angle = math.tau * (i + offset) / n
        c, s = math.cos(angle), math.sin(angle)
        direction = gp_Dir(*(c * x + s * y for x, y in zip(u, v, strict=True)))
        probe.Perform(gp_Lin(center, direction), -span, span)
        if not probe.IsDone() or probe.NbPnt() > _MAX_HITS:
            raise ValueError("incomplete profile section")
        for j in range(1, probe.NbPnt() + 1):
            d = probe.WParameter(j)
            if not math.isfinite(d):
                raise ValueError("nonfinite intersection")
            idx, r = (i, d) if d >= 0 else (i + n // 2, -d)
            # A second distinct surface outside pitch indicates a closed
            # opening or overhanging material, not an exposed tooth flank.
            if min(r, radii[idx]) > pitch + _TOL and abs(r - radii[idx]) > 10 * _TOL:
                enclosed = True
            if r > radii[idx]:
                radii[idx] = r
                interior[idx] = probe.State(j) == TopAbs_IN
    return radii, enclosed, sum(interior)


def _spread(values):
    return max(values) - min(values)


def _measure(radii, pitch, teeth, module):
    """Count cyclic transitions. Include the tooth straddling angle zero."""
    n = len(radii)
    # A plain disk tangent to the pitch circle has no measurable teeth.
    threshold = pitch + _TOL
    starts = [i for i, r in enumerate(radii) if radii[i - 1] < threshold <= r]
    actual = len(starts)
    evidence = {"teeth": actual, "samples": n, "pitch_radius_mm": pitch}
    if not starts:
        return evidence, "No exposed teeth cross the pitch circle. Check the module, tooth count and working plane."
    if actual != teeth:
        return evidence, (f"Found {actual} teeth crossing the pitch circle, expected {teeth}. "
                          "Check the tooth count, shaft center and module.")

    widths, tips, roots, phases, ends = [], [], [], [], []
    wrapped = radii + radii
    for k, start in enumerate(starts):
        stop = starts[k + 1] if k + 1 < actual else n + starts[0]
        sector = wrapped[start:stop]
        width = next(j for j, r in enumerate(sector) if r < threshold)
        gap = len(sector) - width
        if min(width, gap) < _SAMPLES // 4:
            return evidence, "A tooth or gap is too narrow at the pitch circle. Check tooth thickness and module."
        widths.append(width)
        tips.append(max(sector))
        roots.append(min(sector))
        phases.append(start - k * _SAMPLES)
        ends.append(phases[-1] + width)
    evidence.update(tooth_fraction=sum(widths) / n, min_tip_mm=min(tips) - pitch,
                    min_gap_mm=pitch - max(roots))
    # Allow one angular sample of quantization over the whole revolution.
    if max(_spread(phases), _spread(ends)) > 1:
        return evidence, "Tooth spacing varies around the declared axis. Recenter the shaft and repeat the tooth profile."
    if max(_spread(tips), _spread(roots)) > 0.15 * module:
        return evidence, "Tip or root radii vary around the shaft. Check the rotation center and equal tooth heights."
    if min(min(tips) - pitch, pitch - max(roots)) < 0.25 * module:
        return evidence, "Teeth need more radial depth on both sides of the pitch circle. Check the module and profile."
    return evidence, ""


def gear_profile(shape, origin, axis, teeth, module_mm) -> dict:
    """Test a single reloaded solid in the initial assembly frame, once per gear."""
    result = {"ok": False, "teeth": None}
    try:
        if (type(teeth) is not int or not 4 <= teeth <= 160
                or type(module_mm) not in (float, int) or not math.isfinite(module_mm) or module_mm <= 0):
            return {**result, "reason": "Specify 4 to 160 teeth and a positive finite module in mm."}
        origin, axis = tuple(origin), tuple(axis)
        if (len(origin) != 3 or len(axis) != 3
                or not all(math.isfinite(v) for v in (*origin, *axis))):
            return {**result, "reason": "Supply finite three-dimensional shaft coordinates."}
        norm = math.hypot(*axis)
        if not 0 < norm < math.inf:
            return {**result, "reason": "Supply a nonzero shaft direction."}
        pitch = module_mm * teeth / 2
        if not math.isfinite(pitch) or module_mm <= 100 * _TOL:
            return {**result, "reason": "Use a finite pitch radius and a module above the CAD resolution."}
        radii, enclosed, hits = _section(shape, origin, tuple(v / norm for v in axis), pitch, teeth)
        # Reject a slice running along the end face or missing part of the rim.
        if hits < len(radii) // 2 or min(radii) <= _TOL:
            return {**result, "reason": "Place the axis origin inside the toothed face at the shaft center."}
        if enclosed:
            return {**result, "reason": "Material encloses a pitch opening. Cut the tooth gaps through the outer rim."}
        evidence, reason = _measure(radii, pitch, teeth, module_mm)
        return {**evidence, "ok": not reason,
                "reason": reason or "Regular teeth and open gaps sampled at the declared pitch circle."}
    except Exception:  # noqa: BLE001 - a failed CAD query cannot certify a gear
        return {**result, "reason": "Could not resolve the gear section. Check the solid and simplify the tooth faces."}
