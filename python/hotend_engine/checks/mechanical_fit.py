"""Independent radial measurements of rigid, coaxial interfaces on the built solids.

Sampling can miss small defects between rays or sections. A nominal D plug also
gets a full-span Boolean interference check. Neither check models compliance.
"""

from __future__ import annotations

import math
from itertools import pairwise

from .intersect import boolean_solids

_EPS = 1e-5  # mm, numerical noise on tangent and coincident surfaces


class _Unsupported(ValueError):
    """The bounded sampler cannot resolve this request."""


class _Mismatch(ValueError):
    """Geometry that cannot form the requested interface."""


def _frame(axis, angle=0.0):
    c, s = math.cos(angle), math.sin(angle)
    if axis == "x":
        return (0, c, s), (0, -s, c), (1, 0, 0)
    if axis == "y":
        return (c, 0, -s), (-s, 0, -c), (0, 1, 0)
    return (c, s, 0), (-s, c, 0), (0, 0, 1)


class _Section:
    """Reuse the face index across all sections of one part."""

    def __init__(self, env, name, axis, center, *, external=False):
        from OCP.BRepClass3d import BRepClass3d_SolidClassifier
        from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
        from OCP.TopAbs import TopAbs_FACE
        from OCP.TopExp import TopExp_Explorer

        self.name, self.center, self.axis, self.external = name, center, axis, external
        self.shape = next(p.shape for p in env.parts if p.name == name)
        solid = self.shape.wrapped
        faces = TopExp_Explorer(solid, TopAbs_FACE)
        for _ in range(4096):
            if not faces.More():
                break
            faces.Next()
        if faces.More() or len(self.shape.solids()) != 1:
            raise _Unsupported(f"{name} needs one solid with at most 4096 faces")
        self.span = 1 + self.shape.bounding_box().size.length
        if not math.isfinite(self.span):
            raise ValueError("unbounded solid")
        self.classifier = BRepClass3d_SolidClassifier(solid)
        self.probe = IntCurvesFace_ShapeIntersector()
        self.probe.Load(solid, 1e-7)

    def at(self, z):
        from OCP.gp import gp_Pnt
        from OCP.TopAbs import TopAbs_IN, TopAbs_OUT

        w = _frame(self.axis)[2]
        self.origin = gp_Pnt(*(p + z * d for p, d in zip(self.center, w, strict=True)))
        self.classifier.Perform(self.origin, 1e-7)
        if self.classifier.State() != (TopAbs_IN if self.external else TopAbs_OUT):
            problem = "missing core" if self.external else "blocked bore"
            raise _Mismatch(f"{self.name} has a {problem} at axial offset {z:.4g} mm")
        return self

    def radius(self, angle):
        from OCP.gp import gp_Dir, gp_Lin

        direction = gp_Dir(*_frame(self.axis, angle)[0])
        hit = self.probe
        hit.Perform(gp_Lin(self.origin, direction), 0.0, self.span)
        if not hit.IsDone() or hit.NbPnt() > 256:
            raise ValueError("incomplete radial measurement")
        if not hit.NbPnt():
            raise _Mismatch(f"{self.name} has no enclosing surface at {math.degrees(angle):.2f}°")
        radii = [hit.WParameter(i + 1) for i in range(hit.NbPnt())]
        if not all(math.isfinite(d) and d > 0 for d in radii):
            raise ValueError("invalid radial intersection")
        if self.external and max(radii) - min(radii) > _EPS:
            raise _Mismatch(f"{self.name} has an overhang beyond its first radial surface")
        return min(radii)


def _plug_overlap(shape, req, angle, extension=0.0):
    from build123d import Plane, Solid

    r = req.diameter / 2
    u, v, w = _frame(req.axis, angle)
    length = req.length + abs(extension)
    start = min(0.0, extension) - req.length / 2
    base = tuple(p + start * d for p, d in zip(req.center, w, strict=True))
    corner = tuple(p - r * (x + y) for p, x, y in zip(base, u, v, strict=True))
    plug = Solid.make_cylinder(r, length, Plane(base, x_dir=u, z_dir=w))
    clip = Solid.make_box(r + req.flat, 2 * r, length, Plane(corner, x_dir=u, z_dir=w))
    shaft, = boolean_solids(plug, clip, common=True)
    volumes = [s.volume for s in boolean_solids(shaft, shape, common=True)]
    if any(not math.isfinite(v) or v < 0 for v in volumes):
        raise ValueError("invalid D plug overlap")
    return math.fsum(volumes)


def _entry(section, req, angle, data):
    """The swept volume for straight entry is the same D plug extended to the outside."""
    # The bounding-box diagonal plus 1 mm reaches beyond either end of the host.
    # Keep the flat fixed. A captive insert can fit without an axial entry path.
    try:
        positive = _plug_overlap(section.shape, req, angle, section.span) <= 1e-6
        negative = _plug_overlap(section.shape, req, angle, -section.span) <= 1e-6
    except Exception:  # noqa: BLE001 - optional CAD evidence cannot change the seated fit
        return ""
    data.update(entry_positive_clear=positive, entry_negative_clear=negative)
    if not positive and not negative:
        return f". {req.part} blocks straight D-shaft entry from both ends"
    if positive != negative:
        side = "+" if positive else "-"
        return f". Straight D-shaft entry into {req.part} clears only from the {side}{req.axis.upper()} side"
    return ""


def _drive_points(section, angle, radius, flat):
    # Include nominal shoulders and refine wherever the socket wall crosses
    # the shaft circle. On a true D the latter points set the free rotation.
    shoulder = math.acos(flat / radius)
    angles = sorted({-shoulder, shoulder, *(math.tau * i / 96 for i in range(-48, 49))})
    points = [(a, section.radius(a + angle)) for a in angles]
    yield from points
    for (a, ra), (b, rb) in pairwise(points):
        if (ra < radius - _EPS) == (rb < radius - _EPS):
            continue
        for _ in range(12):
            mid = (a + b) / 2
            r = section.radius(mid + angle)
            yield mid, r
            if (r < radius - _EPS) == (ra < radius - _EPS):
                a = mid
            else:
                b = mid


def d_shaft(env, req):
    """Measure offset from the intersection of a disk and a half-plane."""
    data = req.model_dump(mode="json", include={
        "axis", "length", "min_gap", "max_gap", "center", "diameter", "flat",
        "flat_angle_deg", "max_play_deg",
    })
    data["sections"] = 5
    angle, radius = math.radians(req.flat_angle_deg), req.diameter / 2
    try:
        section = _Section(env, req.part, req.axis, req.center)
        half = req.length / 2 - min(0.001, req.length / 100)
        points = [p for i in range(-2, 3) for p in
                  _drive_points(section.at(half * i / 2), angle, radius, req.flat)]
    except _Unsupported as exc:
        return None, str(exc), data
    except _Mismatch as exc:
        return False, str(exc), data
    offsets = [max(r - radius, r * math.cos(a) - req.flat) for a, r in points]
    low, high = min(offsets), max(offsets)
    overlap = _plug_overlap(section.shape, req, angle)
    data.update(samples=len(points), min_gap_mm=low, max_gap_mm=high, plug_overlap_mm3=overlap)
    # Wall points inside the shaft circle must stay beyond its flat.
    # For each, solve r*cos(a - rotation) >= flat for the allowed rotation.
    contacts = [(a, math.acos(min(1, req.flat / r))) for a, r in points if r < radius - _EPS]
    if overlap > 1e-6 or low < -_EPS:
        return False, f"nominal D shaft interferes with {req.part} ({overlap:.5g} mm³)", data
    if not contacts:
        return False, f"no sampled flat in {req.part} stops a centered shaft from spinning", data
    play = [max(0, math.degrees(min(b + sign * a for a, b in contacts))) for sign in (-1, 1)]
    data.update(play_negative_deg=play[0], play_positive_deg=play[1])
    ok = (low >= req.min_gap - _EPS and high <= req.max_gap + _EPS
          and max(play) <= req.max_play_deg + 0.002)
    entry = _entry(section, req, angle, data)
    return ok, (f"sampled D profile gaps {low:.4g}–{high:.4g} mm "
                f"(target {req.min_gap:g}–{req.max_gap:g}), centered play "
                f"−{play[0]:.3f}°/+{play[1]:.3f}° (limit {req.max_play_deg:g}° each way){entry}"), data


def _thread_error(rows, starts, step):
    """Count crests, compare identical starts, and follow each flank along the helix."""
    n = len(rows[0])
    depths = [max(row) - min(row) for row in rows]
    if min(depths) < 0.001:
        raise _Mismatch("no measurable thread depth across the working span")
    error = 0.0
    for i, row in enumerate(rows):
        mid = (max(row) + min(row)) / 2
        count = sum(row[j - 1] < mid <= r for j, r in enumerate(row))
        if count != starts:
            raise _Mismatch(f"measured {count} thread starts, expected {starts}")
        for j, r in enumerate(row):
            error = max(error, abs(row[(j + n // starts) % n] - r),
                        abs(rows[0][(j - i * step) % n] - r))
    return error, min(depths)


def _windows(length, pitch, starts):
    # Poses reuse measured sections with exactly matching angular offsets.
    # Bound the work on long screws while still probing both ends and the middle.
    dz = pitch / 8
    if dz < _EPS:
        raise _Unsupported("pitch below measurement resolution")
    count = math.ceil(length / dz)
    # Probe both ends and reserve a full turn for the middle when it fits.
    # For shorter spans retain every available overlapping pose.
    limit = 8 * starts + 1
    if count <= limit + 16:
        yield [dz * (i - (count - 1) / 2) for i in range(count)]
    else:
        yield [-length / 2 + dz * (i + 0.5) for i in range(8)]
        yield [dz * (i - limit // 2) for i in range(limit)]
        yield [length / 2 - dz * (i + 0.5) for i in reversed(range(8))]


def thread_pair(env, req):
    """Trace positive axial travel with signed rotation. Compare only overlapping sections."""
    lead = req.pitch * req.starts
    n = max(48, 24 * req.starts)
    step = (1 if req.hand == "right" else -1) * (n // (8 * req.starts))
    phase = math.radians(req.phase_deg)
    angles = [math.tau * (i + 0.13) / n for i in range(n)]
    data = req.model_dump(mode="json", include={
        "axis", "length", "min_gap", "max_gap", "centers", "pitch", "starts", "hand", "phase_deg",
    })
    data.update(lead_mm=lead, angles_per_section=n)
    minima, errors, engagements = {}, [], []
    pairs = sections = 0
    references = {}
    try:
        parts = [_Section(env, name, req.axis, center, external=i == 0)
                 for i, (name, center) in enumerate(zip(req.between, req.centers, strict=True))]
        for offsets in _windows(req.length, req.pitch, req.starts):
            sections += len(offsets) + 1
            profiles = []
            for part, rotation in zip(parts, (phase, 0), strict=True):
                rows = []
                for z in offsets:
                    part.at(z)
                    rows.append([part.radius(a - rotation) for a in angles])
                error, depth = _thread_error(rows, req.starts, step)
                # Compare windows to the original crest phase. One off-grid
                # section also breaks aliases such as a helix winding nine
                # times faster and repeating at each eighth-pitch step.
                z0, reference = references.setdefault(part.name, (offsets[0], rows[0]))
                z = offsets[0] + req.pitch * math.sqrt(2) / 8
                turn = math.copysign(math.tau, step) * (z - z0) / lead
                part.at(z)
                error = max(error, max(abs(part.radius(a + turn - rotation) - r)
                                       for a, r in zip(angles, reference, strict=True)))
                errors.append(error)
                if error > max(0.0002, depth * 0.03):
                    data.update(helix_error_mm=error, thread_depth_mm=depth)
                    return False, (f"{part.name} departs from a {req.hand}-hand {lead:g} mm "
                                   f"lead by {error:.4g} mm radially"), data
                profiles.append(rows)
            male, female = profiles
            for h in range(min(8 * req.starts + 1, len(offsets))):
                for i in range(h, len(offsets)):
                    rod, hole = male[i - h], female[i]
                    engagements.append(max(rod) - min(hole))
                    gap = min(r - rod[(j - h * step) % n] for j, r in enumerate(hole))
                    minima[h] = min(minima.get(h, math.inf), gap)
                    pairs += n
    except _Unsupported as exc:
        return None, str(exc), data
    except _Mismatch as exc:
        return False, str(exc), data
    tight, loose = min(minima.values()), max(minima.values())
    travel = max(minima) * req.pitch / 8
    data.update(poses=len(minima), travel_mm=travel, rotation_deg=360 * max(minima) * step / n,
                sections_per_part=sections, gap_samples=pairs, helix_error_mm=max(errors),
                min_engagement_mm=min(engagements), min_gap_mm=tight, max_pose_min_gap_mm=loose)
    if min(engagements) <= _EPS:
        return False, "the male crest clears the female minor diameter without engaging", data
    ok = tight >= req.min_gap - _EPS and loose <= req.max_gap + _EPS
    return ok, (f"{req.hand}-hand {lead:g} mm lead, {len(minima)} sampled poses over "
                f"{travel:.4g} mm, tightest radial gap per pose {tight:.4g}–{loose:.4g} mm "
                f"(target {req.min_gap:g}–{req.max_gap:g})"), data
