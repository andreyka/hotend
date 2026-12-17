"""Measure explicit assembly targets on the worker's solids, before print preparation."""

from __future__ import annotations

import hashlib
import json
import math

import numpy as np

from ..interfaces import span
from ..interfaces import walls as cylinder_walls
from .base import ERROR, FAIL, PASS, CheckEnv, CheckResult

_EPS = 1e-6  # mm, kernel noise


def _pick(walls, station, tolerance, label, data):
    # Require a unique cylinder at the requested station. In particular never choose
    # the most convenient of multiple coaxial walls on a hollow or nested part.
    near = []
    for wall in walls:
        u = float((station - wall.start) @ wall.axis)
        v = float((wall.end - station) @ wall.axis)
        if min(u, v) <= _EPS:
            continue
        error = math.dist(station, wall.start + u * wall.axis)
        if not math.isfinite(error):
            raise ValueError("non-finite axis position")
        near.append((error, wall))
    matches = [w for d, w in near if d <= tolerance + _EPS]
    if len(matches) == 1:
        return matches[0], None
    if matches:
        return None, f"more than one complete {label} wall matches this point"
    if near:
        miss = min(d for d, _ in near)
        data[f"{label}_offset_mm"] = miss
        return None, f"the nearest {label} axis misses the specified point by {miss:.4g} mm"
    return None, f"no complete {label} wall spans the specified point"


def _pin(mate, pins, bores, data):
    station = np.array(mate.pin_at)
    data.update(pin_at=mate.pin_at, min_engagement_mm=mate.min_engagement_mm)
    pin, issue = _pick(pins, station, mate.tolerance_mm, "pin", data)
    if issue:
        return issue
    bore, issue = _pick(bores, station, mate.tolerance_mm, "bore", data)
    if issue:
        return issue
    # Parameterization may be reversed. Compare unoriented lines in the bore frame.
    sine = float(np.linalg.norm(np.cross(bore.axis, pin.axis)))
    if not math.isfinite(sine):
        raise ValueError("non-finite axis angle")
    data["angle_deg"] = math.degrees(math.asin(min(1.0, sine)))
    if sine > 1e-9:
        return f"pin and bore axes differ by {data['angle_deg']:.4g} degrees"
    length, offset, _ = span(pin, bore)
    clearance = bore.radius - pin.radius - offset
    if not all(map(math.isfinite, (length, offset, clearance))):
        raise ValueError("non-finite engagement")
    data.update(axis_offset_mm=offset, engagement_mm=length, radial_gap_mm=clearance,
                pin_diameter_mm=2 * pin.radius, bore_diameter_mm=2 * bore.radius)
    if offset > mate.tolerance_mm + _EPS:
        return f"pin and bore axes are offset by {offset:.4g} mm"
    if clearance < -_EPS:
        return f"the pin exceeds the available radius by {-clearance:.4g} mm"
    if (mate.radial_gap_mm is not None
            and abs(clearance - mate.radial_gap_mm) > mate.tolerance_mm + 1e-9):
        return (f"minimum radial gap is {clearance:.4g} mm, expected {mate.radial_gap_mm:g} "
                f"+/- {mate.tolerance_mm:g} mm (pin diameter {2 * pin.radius:g} mm, "
                f"bore diameter {2 * bore.radius:g} mm, axis offset {offset:.4g} mm)")
    if length + _EPS < (mate.min_engagement_mm or 0):
        return f"only {length:.4g} mm engages, below {mate.min_engagement_mm:g} mm"
    return None


def _planar_face(shape, point, tolerance):
    """Pick one face by its trimmed interior. Holes and sharp edges are not seats."""
    from build123d import GeomType
    from OCP.BRepClass import BRepClass_FaceClassifier
    from OCP.gp import gp_Pnt
    from OCP.TopAbs import TopAbs_IN

    found = []
    for face in shape.faces():
        if face.geom_type != GeomType.PLANE:
            continue
        normal = np.array(tuple(face.normal_at()))
        offset = float((point - np.array(tuple(face.center()))) @ normal)
        if abs(offset) > tolerance:
            continue
        projected = point - offset * normal
        hit = BRepClass_FaceClassifier(face.wrapped, gp_Pnt(*projected), _EPS)
        if hit.State() == TopAbs_IN:
            found.append((normal, projected, face.wrapped))
    return found[0] if len(found) == 1 else None


def _seat_blocker(shapes, point, normal, gap, endpoints):
    """The open segment between the measured faces must be clear of all solids."""
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.gp import gp_Dir, gp_Lin, gp_Pnt
    from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
    from OCP.TopAbs import TopAbs_IN, TopAbs_OUT

    line = gp_Lin(gp_Pnt(*point), gp_Dir(*normal))
    middle = gp_Pnt(*(point + normal * (gap / 2)))
    for name, shape in shapes.items():
        probe = IntCurvesFace_ShapeIntersector()
        probe.Load(shape.wrapped, 1e-7)
        probe.Perform(line, -_EPS, gap + _EPS)
        if not probe.IsDone():
            raise ValueError("incomplete seat intersection")
        found = False
        for i in range(1, probe.NbPnt() + 1):
            distance = probe.WParameter(i)
            if not math.isfinite(distance):
                raise ValueError("invalid seat intersection")
            if name in endpoints and probe.Face(i).IsSame(endpoints[name][0]):
                if probe.State(i) != TopAbs_IN or abs(distance - endpoints[name][1]) > _EPS:
                    raise ValueError("inconsistent seat intersection")
                found = True
            elif 0 < distance < gap:
                return name
        if name in endpoints and not found:
            raise ValueError("missing seat intersection")
        # With no interior crossings, a solid can still fill the entire gap.
        for solid in shape.solids():
            state = BRepClass3d_SolidClassifier(solid.wrapped, middle, 1e-7).State()
            if state == TopAbs_IN:
                return name
            if state != TopAbs_OUT:
                raise ValueError("indeterminate seat occupancy")
    return None


def _gap(mate, name, shapes, data):
    moving, base = shapes[name], shapes[mate.part]
    target = mate.gap_mm
    label = "nearest gap"
    if mate.seat_at is None:
        noise = _EPS
        gap = float(moving.distance_to(base))
        if gap < 0:
            raise ValueError("negative surface distance")
    else:
        label = "seat gap"
        # Planar projections need only floating-point roundoff. A full kernel
        # tolerance here can hide a thin gap or exceed the declared tolerance.
        noise = 1e-9
        tolerance = mate.tolerance_mm + noise
        seat = _planar_face(base, np.array(mate.seat_at), tolerance)
        if seat is None:
            return False, "the seat point must lie inside one flat face of the base"
        normal, point, base_face = seat
        opposite = _planar_face(moving, point + normal * target, tolerance)
        if opposite is None:
            return False, f"no unique facing surface at the requested {target:g} mm seat gap"
        outward, end, moving_face = opposite
        if math.dist(outward, -normal) > 1e-8:
            return False, "the two seat faces do not face each other squarely"
        gap = float((end - point) @ normal)
    if not math.isfinite(gap):
        raise ValueError("invalid surface distance")
    data["gap_mm"] = gap
    if gap < -noise or abs(gap - target) > mate.tolerance_mm + noise:
        return False, f"{label} is {gap:.4g} mm, expected {target:g} mm"
    if mate.seat_at is not None and gap > noise:
        endpoints = {mate.part: (base_face, 0), name: (moving_face, gap)}
        blocker = _seat_blocker(shapes, point, normal, gap, endpoints)
        if blocker is not None:
            data["blocking_part"] = blocker
            return False, f"'{blocker}' blocks the {gap:.4g} mm seat gap"
    return True, f"{label} {gap:.4g} mm"


def _digest(targets):
    return hashlib.sha256(json.dumps(targets, sort_keys=True, allow_nan=False).encode()).hexdigest()


def check_mates(env: CheckEnv) -> list[CheckResult]:
    shapes = {p.name: p.shape for p in env.parts}
    walls = {}

    def cylinders(name, inward):
        key = name, inward
        if key not in walls:
            walls[key] = list(cylinder_walls(shapes[name], inward))
        return walls[key]

    results = []
    for name, mate in env.assembly.mates.items():
        other = mate.part
        if mate.gap_mm is None and mate.pin_at is None:
            continue
        targets = mate.model_dump(exclude={"note", "mate"})
        # Keep the existing digest for saved designs without a radial target.
        radial = targets.pop("radial_gap_mm")
        data = {"kind": "assembly", "parts": [name, other], "tolerance_mm": mate.tolerance_mm,
                "expected_gap_mm": mate.gap_mm, "seat_at": mate.seat_at,
                "target_sha256": _digest(targets)}
        if radial is not None:
            # A requested clearance edit may change this one value while
            # preserving the station, seat, tolerance and engagement.
            data["placement_sha256"] = data["target_sha256"]
            data["expected_radial_gap_mm"] = radial
            data["target_sha256"] = _digest({**targets, "radial_gap_mm": radial})
        notes, errors = [], []
        try:
            if mate.gap_mm is not None:
                met, message = _gap(mate, name, shapes, data)
                (notes if met else errors).append(message)
            if mate.pin_at is not None:
                problem = _pin(mate, cylinders(name, False), cylinders(other, True), data)
                if problem:
                    errors.append(problem)
                else:
                    target = ("" if radial is None else
                              f" (target {radial:g} +/- {mate.tolerance_mm:g} mm)")
                    notes.append(f"pin engagement {data['engagement_mm']:.4g} mm, "
                                 f"radial gap {data['radial_gap_mm']:.4g} mm{target}")
        except Exception as exc:  # noqa: BLE001 - unrelated OCCT exception types
            data.update(could_not_run=True, exception=type(exc).__name__)
            errors.append("the assembled position could not be measured")
        message = f"'{name}' against '{other}' in the assembled position: " + ", ".join(errors or notes)
        results.append(CheckResult("fit_pairs", FAIL if errors else PASS, ERROR,
                                   message + ".", None, data))
    return results
