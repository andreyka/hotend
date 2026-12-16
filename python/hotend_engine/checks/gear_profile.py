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


def _bounded_solid(shape):
    from OCP.TopAbs import TopAbs_FACE
    from OCP.TopExp import TopExp_Explorer

    solid = shape.wrapped
    faces = TopExp_Explorer(solid, TopAbs_FACE)
    for _ in range(_MAX_FACES):
        if not faces.More():
            break
        faces.Next()
    if faces.More() or len(shape.solids()) != 1:
        raise ValueError("expected one bounded solid")

    return solid


def _section(shape, origin, axis, pitch, teeth):
    """Return the outer radius at each angle and detect closed slots past pitch."""
    return _radial_section(shape, origin, axis, pitch, teeth * _SAMPLES)[:3]


def _radial_section(shape, origin, axis, pitch, n):
    """Uniform paired rays. The last two results span the frame of the first sample."""
    from OCP.Bnd import Bnd_Box
    from OCP.BRepBndLib import BRepBndLib
    from OCP.gp import gp_Ax2, gp_Dir, gp_Lin, gp_Pnt
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.TopAbs import TopAbs_IN

    if not 2 <= n <= 160 * 64 or n % 2:
        raise ValueError("expected a bounded, even sample count")
    solid = _bounded_solid(shape)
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
    # Include the seam offset in the reported phase so a driven gear starts
    # at the exact angle of the saved solid, even for unequal tooth counts.
    phase = math.tau * offset / n
    c, s = math.cos(phase), math.sin(phase)
    first = tuple(c * x + s * y for x, y in zip(u, v, strict=True))
    second = tuple(-s * x + c * y for x, y in zip(u, v, strict=True))
    return radii, enclosed, sum(interior), first, second


def _spur_face(shape, origin, axis, pitch, radii, u, v):
    """Sample the axial interval of teeth and open gaps containing this section.

    Probe the middle of each selected run at pitch radius. A tooth must
    exit material in both directions. An adjacent gap entering material
    sooner (e.g. a flange) truncates that side of the common interval.
    """
    from OCP.gp import gp_Dir, gp_Lin, gp_Pnt
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.IntCurveSurface import IntCurveSurface_In, IntCurveSurface_Out
    from OCP.Precision import Precision
    from OCP.TopAbs import TopAbs_IN

    try:
        probe = IntCurvesFace_ShapeIntersector()
        probe.Load(shape.wrapped, _TOL)
        # The radial section already established alternating tooth/gap runs.
        material = [r >= pitch + _TOL for r in radii]
        starts = [i for i, inside in enumerate(material) if inside != material[i - 1]]
        teeth = len(starts) // 2
        starts.append(starts[0] + len(radii))
        samples = min(teeth, 8)
        spans = [math.inf, math.inf]
        direction = gp_Dir(*axis)
        for k in range(samples):
            first = 2 * (k * teeth // samples)
            for j in (first, first + 1):
                i = ((starts[j] + starts[j + 1] - 1) // 2) % len(radii)
                angle = math.tau * i / len(radii)
                x, y = pitch * math.cos(angle), pitch * math.sin(angle)
                point = gp_Pnt(*(p + x * a + y * b for p, a, b in zip(origin, u, v, strict=True)))
                expected = IntCurveSurface_Out if material[i] else IntCurveSurface_In
                for side, ray in enumerate((direction.Reversed(), direction)):
                    probe.PerformNearest(gp_Lin(point, ray), 0, Precision.Infinite_s())
                    if not probe.IsDone() or probe.NbPnt() > _MAX_HITS:
                        return None
                    if not probe.NbPnt() and not material[i]:
                        continue
                    if (not probe.NbPnt() or probe.State(1) != TopAbs_IN
                            or probe.Transition(1) != expected):
                        return None
                    distance = probe.WParameter(1)
                    if not _TOL < distance < math.inf:
                        return None
                    spans[side] = min(spans[side], distance)
        return {"interval_mm": [-spans[0], spans[1]], "tooth_gap_pairs": samples}
    except Exception:  # noqa: BLE001 - an optional measurement cannot establish face width
        return None


def section_bore(shape, origin, axis, pitch):
    """Identify a round bore at a gear's working plane, without inferring a through fit."""
    from build123d import Face
    from OCP.gp import gp_Ax2, gp_Dir, gp_Lin, gp_Pnt
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.IntCurveSurface import IntCurveSurface_In
    from OCP.TopAbs import TopAbs_IN

    from ..bores import inward_cylinder

    try:
        center = gp_Pnt(*origin)
        frame = gp_Ax2(center, gp_Dir(*axis))
        u, v = frame.XDirection().Coord(), frame.YDirection().Coord()
        probe = IntCurvesFace_ShapeIntersector()
        probe.Load(_bounded_solid(shape), _TOL)
        # A cylindrical face alone could be a slot end or the back of a
        # D socket. Require the same inward wall first all around the axis.
        wall = None
        for i in range(16):
            angle = math.tau * (i + math.sqrt(2) - 1) / 16
            c, s = math.cos(angle), math.sin(angle)
            ray = gp_Dir(*(c * x + s * y for x, y in zip(u, v, strict=True)))
            probe.PerformNearest(gp_Lin(center, ray), 0, pitch)
            if (not probe.IsDone() or not probe.NbPnt() or probe.State(1) != TopAbs_IN
                    or probe.Transition(1) != IntCurveSurface_In):
                return None
            if wall is None:
                wall = probe.Face(1)
            elif not wall.IsSame(probe.Face(1)):
                return None
        pair = inward_cylinder(Face(wall))
        if pair is None:
            return None
        surface, cylinder = pair
        line = cylinder.Axis()
        if (surface.LastUParameter() - surface.FirstUParameter() < math.tau - _TOL
                or not line.Direction().IsParallel(frame.Direction(), _TOL)):
            return None
        offset = gp_Lin(line).Distance(center)
        if 0 <= offset < cylinder.Radius() < pitch:
            return {"diameter_mm": 2 * cylinder.Radius(), "offset_mm": offset}
    except Exception:  # noqa: BLE001 - an optional measurement cannot establish a coupling
        return None
    return None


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


def gear_profile(shape, origin, axis, teeth, module_mm, *, spur_face=False) -> dict:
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
        axis = tuple(v / norm for v in axis)
        radii, enclosed, hits, u, v = _radial_section(shape, origin, axis, pitch, teeth * _SAMPLES)
        # Reject a slice running along the end face or missing part of the rim.
        if hits < len(radii) // 2 or min(radii) <= _TOL:
            return {**result, "reason": "Place the axis origin inside the toothed face at the shaft center."}
        if enclosed:
            return {**result, "reason": "Material encloses a pitch opening. Cut the tooth gaps through the outer rim."}
        evidence, reason = _measure(radii, pitch, teeth, module_mm)
        if spur_face and not reason:
            evidence["spur_face"] = _spur_face(shape, origin, axis, pitch, radii, u, v)
        return {**evidence, "ok": not reason,
                "reason": reason or "Regular teeth and open gaps sampled at the declared pitch circle."}
    except Exception:  # noqa: BLE001 - a failed CAD query cannot certify a gear
        return {**result, "reason": "Could not resolve the gear section. Check the solid and simplify the tooth faces."}


def bevel_taper(shape, origin, outward, teeth, other_count, module_mm) -> dict:
    """Compare two sections close to the working plane, in the direction away from the apex.

    The shared apex predicts dr/dz = teeth / other_count. Average over a full
    turn so that tooth phase has less influence. This is a local taper check,
    complementary to gear_profile, not a test of conjugate flank geometry.
    """
    result = {"ok": False, "measured": False}
    try:
        if (any(type(n) is not int or not 4 <= n <= 160 for n in (teeth, other_count))
                or type(module_mm) not in (float, int) or not 100 * _TOL < module_mm <= 1000):
            return {**result, "reason": "Check both tooth counts and the working module in mm."}
        origin, outward = tuple(origin), tuple(outward)
        if (len(origin) != 3 or len(outward) != 3
                or not all(math.isfinite(v) for v in origin)
                or not 0 < (norm := math.hypot(*outward)) < math.inf):
            return {**result, "reason": "Supply a finite pitch centre and axis pointing away from the apex."}
        axis = tuple(v / norm for v in outward)
        expected = teeth / other_count
        half = 0.1 * module_mm
        if 2 * half * expected < 20 * _TOL:
            return {**result, "reason": "The predicted taper is below CAD resolution. Check units."}

        means = []
        for offset in (-half, half):
            center = tuple(x + offset * v for x, v in zip(origin, axis, strict=True))
            pitch = teeth * module_mm / 2 + offset * expected
            radii, enclosed, hits = _section(shape, center, axis, pitch, teeth)
            if hits < len(radii) // 2 or min(radii) <= _TOL or enclosed:
                return {**result, "reason": "Could not measure taper on both sides. Place the pitch "
                        f"centre inside the toothed face with over {half:g} mm on each side."}
            if _spread(radii) < 0.5 * module_mm:
                return {**result, "reason": "Could not resolve the teeth at both taper sections. "
                        "Check face width, hubs and tooth depth."}
            means.append(math.fsum(radii) / len(radii))

        slope = (means[1] - means[0]) / (2 * half)
        ratio = slope / expected
        if not math.isfinite(ratio):
            raise ValueError("nonfinite taper")
        result.update(measured=True, inner_mean_radius_mm=means[0], outer_mean_radius_mm=means[1],
                      section_spacing_mm=2 * half, expected_slope=expected, observed_slope=slope,
                      slope_ratio=ratio)
        # The tooth envelope differs from a pitch cone. Allow profile variation
        # while rejecting flat, reversed or grossly mismatched teeth.
        if abs(ratio) < 0.05:
            reason = "No appreciable taper. Use a bevel profile that widens away from the apex."
        elif ratio < 0:
            reason = "Reversed taper. Place the smaller end toward the shared pitch apex."
        elif not 0.5 <= ratio <= 1.5:
            reason = (f"The measured radial slope {slope:.4g} differs from the pitch cone "
                      f"({expected:.4g}). Check the taper and mate tooth count.")
        else:
            result["ok"] = True
            reason = "Two sections show outward taper consistent with the nominal pitch cone."
        return {**result, "reason": reason}
    except Exception:  # noqa: BLE001 - incomplete sections give no reliable taper evidence
        return {"ok": False, "measured": False,
                "reason": "Could not measure bevel taper. Check the solid and simplify tooth faces."}
