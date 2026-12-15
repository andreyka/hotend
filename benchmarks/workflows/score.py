"""Independent geometric checks on saved workflow versions. Never imports model scripts."""

import json
import math
from dataclasses import dataclass
from pathlib import Path
from typing import Self

from build123d import Axis, Box, Compound, Cylinder, Pos, Solid, import_step
from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps

SCORER_VERSION = 1
# Numerical allowances for the exported shape in model units, not print accuracy.
MM = 0.05
MM3 = 0.01


@dataclass
class Turn:
    parts: list[Solid]
    result: dict

    @classmethod
    def read(cls, path: Path, count: int) -> Self:
        step, metadata = path / "model.step", path / "result.json"
        for file, limit in ((step, 64 << 20), (metadata, 4 << 20)):
            if file.is_symlink() or not file.is_file() or not 0 < file.stat().st_size <= limit:
                raise ValueError("missing or oversized artifact")
        result = json.loads(metadata.read_bytes())
        if result["status"] != "ok":
            raise ValueError("build not accepted")
        parts = list(import_step(str(step)).solids())
        if len(parts) != count or any(
            not s.is_valid or not 0 < s.volume < 1e9 for s in parts
        ):
            raise ValueError("unexpected solid count or invalid STEP")
        if count == 2 and _volume(*parts, common=True) > MM3:
            raise ValueError("parts overlap")
        return cls(parts, result)

    def controls(self):
        for key, spec in self.result.get("param_specs", {}).items():
            value = self.result.get("params", {}).get(key, spec["default"])
            if spec.get("unit", "mm") == "mm" and math.isfinite(value):
                yield key, value, spec


def _volume(left, right, *, common=False) -> float:
    """Volume of left minus right, or of their common material."""
    op = (BRepAlgoAPI_Common if common else BRepAlgoAPI_Cut)(left.wrapped, right.wrapped)
    if not op.IsDone() or op.Shape().IsNull() or not Compound.cast(op.Shape()).is_valid:
        raise ValueError("incomplete solid boolean")
    data = GProp_GProps()
    BRepGProp.VolumeProperties_s(op.Shape(), data)
    v = data.Mass()
    if not math.isfinite(v) or v < -1e-6:
        raise ValueError("invalid volume")
    return max(0.0, v)


def _match(actual, target, tolerance=MM3):
    """Require material agreement in both directions, not just equal total volume."""
    added, lost = _volume(actual, target), _volume(target, actual)
    if abs((actual.volume - target.volume) - (added - lost)) > MM3:
        raise ValueError("difference volumes inconsistent with measured solids")
    return max(added, lost) <= tolerance, {
        "extra_mm3": round(added, 6), "missing_mm3": round(lost, 6),
    }


def _size(body):
    return tuple(body.bounding_box().size)


def _near(a, b, tolerance=MM):
    return abs(a - b) <= tolerance


def _dims(body, expected):
    return all(_near(a, b) for a, b in zip(_size(body), expected, strict=True))


def _origin(s):
    b = s.bounding_box()
    return b.center().X, b.center().Y, b.min.Z


def _local(body, *, long_x=False):
    # Remove whole-assembly translation where the task does not specify a world origin.
    x, y, z = _origin(body)
    body = body.translate((-x, -y, -z))
    if long_x and _size(body)[1] > _size(body)[0]:
        body = body.rotate(Axis.Z, 90)
    return body


def _slab(x, y, h, z=0):
    return Pos(0, 0, z + h / 2) * Box(x, y, h)


def _disk(r, h, z=0):
    return Pos(0, 0, z + h / 2) * Cylinder(r, h)


def _intervals(s, point, direction):
    axis = Axis(point, direction)
    return sorted((v - axis.position).dot(axis.direction)
                  for v, _ in s.find_intersection_points(axis))


def _sides(turn):
    return sorted(turn.parts, key=lambda s: _size(s)[2], reverse=True)


def _box(turn, width):
    body, lid = _sides(turn)
    x, y, z = _origin(body)
    u, v, w = _origin(lid)
    cover = all(_near(a, b) for a, b in [(x, u), (y, v), (z + 25, w)])
    shell = _slab(width, 50, 25) - _slab(width - 4, 46, 24, 2)
    case_ok, case = _match(_local(body, long_x=True), shell)
    lid_ok, top = _match(_local(lid, long_x=True), _slab(width, 50, 3))
    return case_ok and lid_ok and cover, {"box": case, "lid": top, "seated": cover}


def _slider(first, resized):
    # An earlier adjustable size survives a follow-up. The runner can report tool
    # use separately. Geometrically identical scripts may be authored in many ways.
    current = {name: value for name, value, _ in resized.controls()}
    linked = any(_near(v, 90) and _near(current.get(k, 0), 100)
                 and "min" in spec and "max" in spec and spec["min"] <= 90 and spec["max"] >= 100
                 for k, v, spec in first.controls())
    return linked, {"width_control_retained": linked}


def _label(old, new):
    # A 0.5 mm pocket needs a floor, square corners, and the right location.
    _, lid = _sides(old)
    _, top = _sides(new)
    seated = all(_near(a, b) for a, b in zip(_origin(lid), _origin(top), strict=True))
    original = _local(lid, long_x=True)
    target = original - _slab(30, 12, 1, 2.5)
    ok, diff = _match(_local(top, long_x=True), target)
    removed = lid.volume - top.volume
    return ok and seated and _near(removed, 180, MM3), {
        **diff, "removed_mm3": round(removed, 6), "position_kept": seated,
    }


def _pocket(turn, *, measured):
    part = _local(turn.parts[0])
    width, length, height = _size(part)
    hits = _intervals(part, (0, 0, 0), (0, 0, 1))
    if len(hits) != 2:
        return False, {"floor_intersections": len(hits)}
    floor = hits[1]
    depth = height - floor
    if depth <= 0.2 or floor < 2 - MM:
        return False, {"floor_mm": floor, "depth_mm": depth}
    # Measure at right angles, then test clearance over the whole pocket, a
    # continuous support layer underneath and material all around its sides.
    diameters = []
    for direction in ((1, 0, 0), (0, 1, 0)):
        cross = _intervals(part, (0, 0, floor + depth / 2), direction)
        if len(cross) != 4 or abs(cross[1] + cross[2]) > 2 * MM:
            return False, {"center_section": cross}
        diameters.append(cross[2] - cross[1])
    diameter = sum(diameters) / 2
    if not 12 <= diameter <= 80 or not _near(*diameters):
        return False, {"diameters_mm": diameters}
    r = diameter / 2
    empty = _volume(_disk(r - MM, depth + 1, floor + MM), part, common=True)
    support = _volume(_disk(r - MM, 2 - 2 * MM, floor - 2 + MM), part)
    collar = _disk(r + 0.5, depth / 2, floor + depth / 4) - _disk(
        r + MM, depth, floor
    )
    missing = _volume(collar, part)
    ok = (_near(width, length, 0.5) and _near(hits[0], 0)
          and max(empty, support, missing) <= MM3)
    if measured:
        ok &= _near(diameter, 39) and _near(depth, 7)
    return ok, {
        "diameter_mm": diameter, "depth_mm": depth, "floor_mm": floor,
        "blocked_mm3": empty, "missing_floor_mm3": support, "missing_collar_mm3": missing,
    }


def _estimate(first):
    ok, geometry = _pocket(first, measured=False)
    if not ok:
        return False, geometry
    diameter = geometry["diameter_mm"]
    guessed = any(spec.get("provenance") == "guessed" and -MM <= diameter - value <= 4
                  for _, value, spec in first.controls())
    return guessed, {"estimated_size_declared": guessed, "diameter_mm": diameter}


def _notches(turn, right):
    actual = _local(turn.parts[0])
    target = _slab(90, 45, 28) - _slab(86, 41, 27, 2)
    for direction, width in ((-1, 10), (1, right)):
        target = target - Pos(direction * 44, 0, 0) * _slab(4, width, 13, 16)
    return _match(actual, target)



def _prismatic(part, thickness):
    # Reject blind pockets. Nonvertical faces of a straight extrusion
    # should lie in the base or top plane.
    for face in part.faces():
        if abs(face.normal_at().Z) > 1e-5:
            b = face.bounding_box()
            if not _near(b.size.Z, 0) or min(abs(b.min.Z), abs(b.min.Z - thickness)) > MM:
                return False
    return True


def _flower(turn):
    body = _local(turn.parts[0])
    x, y, thickness = _size(body)
    radii = []
    for i in range(180):
        a = math.tau * (i + 0.23) / 180
        hits = _intervals(body, (0, 0, thickness / 2), (math.cos(a), math.sin(a), 0))
        if len(hits) != 2 or not hits[0] < 0 < hits[1]:
            return False, {"solid_center": False}
        radii.append(hits[1])
    ordered = sorted(radii)
    low, high = ordered[18], ordered[-19]
    mid = (high + low) / 2
    peaks = [i for i, r in enumerate(radii) if radii[i - 1] <= mid < r]
    lobes = len(peaks)
    separation = [(i - peaks[j - 1]) % 180 for j, i in enumerate(peaks)]
    # Measure curvature at each crest. This rejects sharp regular hexagons
    # and six-pointed stars whose radial signal also has six peaks.
    rounded = []
    for i, start in enumerate(peaks):
        end = peaks[(i + 1) % lobes]
        run = (end - start) % 180
        if not run:
            return False, {"lobes": lobes}
        peak = max(range(start, start + run), key=lambda j: radii[j % 180])
        crest = radii[peak % 180]
        tip, shoulder = (crest - (radii[(peak - k) % 180] + radii[(peak + k) % 180]) / 2
                         for k in (2, 5))
        rounded.append(shoulder > 0.03 and tip < 0.32 * shoulder)
    ok = (44 <= max(x, y) <= 56 and _near(thickness, 4) and high - low >= 1
          and _prismatic(body, 4)
          and lobes == 6 and all(20 <= gap <= 40 for gap in separation) and all(rounded))
    return ok, {"lobes": lobes, "rounded_crests": sum(rounded), "relief_mm": high - low}


def _charm_hole(old, new):
    target = _local(old.parts[0]) - _disk(3, 6, -1)
    return _match(_local(new.parts[0]), target)


def _pair(turn):
    return sorted((_local(s) for s in turn.parts), key=lambda s: _size(s)[0])


def _coasters(turn, recessed):
    evidence = {}
    valid = True
    for body, d in zip(_pair(turn), (80, 95), strict=True):
        expected = _disk(d / 2, 5)
        if recessed:
            expected = expected - _disk(27.5, 2, 4)
        ok, deviation = _match(body, expected)
        evidence[str(d)] = deviation
        valid &= ok
    return valid, evidence


def _ring(turn, gap):
    stand, ring = _sides(turn)
    x, y, z = _origin(stand)
    u, v, w = _origin(ring)
    aligned = _near(x, u) and _near(y, v) and _near(z + 5, w)
    body, washer = _local(stand), _local(ring)
    base = _disk(25, 5) + _disk(6, 30, 5)
    # Permit small edge treatments, but require a circular shaft and bore
    # throughout the central six millimetres of the assembled ring.
    base_ok, delta = _match(body, base, 70)
    inner_band = _disk(14 - MM, 6, 1) - _disk(6 + gap + MM, 8)
    missing = _volume(inner_band, washer)
    blocked = _volume(_disk(6 + gap - MM, 10, -1), washer, common=True)
    peg_missing = _volume(_disk(6 - MM, 28, 6), body)
    excess = _volume(body, _disk(6 + MM, 30, 5) + _disk(25 + MM, 6, -0.9))
    good = (aligned and base_ok and _dims(body, (50, 50, 35)) and _dims(washer, (28, 28, 8))
            and max(missing, blocked, peg_missing, excess) <= MM3)
    return good, {"base": delta, "aligned": aligned, "required_gap_mm": gap,
                  "missing_ring_mm3": missing, "blocked_bore_mm3": blocked,
                  "peg_missing_mm3": peg_missing, "stand_excess_mm3": excess}


def _ring_edit(old, new):
    previous, current = (_local(_sides(t)[1]) for t in (old, new))
    return _match(current, previous - _disk(6.6, 10, -1))


def _wedge(turn, tall):
    body = _local(turn.parts[0], long_x=True)
    slopes = []
    for y in (-12, 0, 12):
        samples = []
        for x in (-36, -20, 0, 20, 36):
            hits = _intervals(body, (x, y, 0), (0, 0, 1))
            if len(hits) != 2 or not _near(hits[0], 0):
                return False, {"solid_from_base": False}
            samples.append(hits[1])
        slopes.append(samples)
    want = [2 + (tall - 2) * k / 80 for k in (4, 20, 40, 60, 76)]
    linear = any(all(_near(a, b) for row in slopes for a, b in zip(row, target, strict=True))
                 for target in (want, want[::-1]))
    return (linear and _dims(body, (80, 32, tall)) and
            _near(body.volume, 80 * 32 * (tall + 2) / 2, 1)), {
        "heights_mm": slopes, "volume_mm3": body.volume,
    }


def _spacer_blank():
    blank = _slab(100, 40, 8)
    for x in (-40, 40):
        blank = blank - Pos(x, 0) * _disk(2.5, 10, -1)
    return blank


def _spacer_keep(turn):
    part = _local(turn.parts[0], long_x=True)
    rim = _slab(100, 40, 8) - _slab(94, 34, 10, -1)
    missing = [_volume(rim, part)]
    for x in (-40, 40):
        ring = _disk(7.5, 8) - _disk(2.5, 10, -1)
        missing.append(_volume(Pos(x, 0) * ring, part))
    outside = _volume(part, _spacer_blank())
    return _dims(part, (100, 40, 8)) and max(*missing, outside) <= MM3, {
        "missing_rim_mm3": missing[0], "missing_bands_mm3": missing[1:],
        "extra_material_mm3": outside,
    }


def _windows(old, new):
    part = _local(new.parts[0], long_x=True)
    through = _prismatic(part, 8)
    savings = 1 - part.volume / old.parts[0].volume
    return through and savings >= 0.25 - 1e-6, {
        "saved_fraction": savings, "through_cuts": through,
    }


def _same_stand(old, new):
    return _match(_local(_sides(new)[0]), _local(_sides(old)[0]))


def _same_base(old, new):
    return _match(_sides(new)[0], _sides(old)[0])


# Each gate consumes one or more numbered turns. No credit for an omitted
# version, invalid geometry, or a check that could not run.
_TESTS = {
    "lid_recess": (2, {
        "initial_box_and_lid": ((1,), lambda t: _box(t, 90)),
        "resized_pair": ((2,), lambda t: _box(t, 100)),
        "width_control_retained": ((1, 2), _slider),
        "unchanged_box": ((2, 3), _same_base),
        "label_only": ((2, 3), _label),
    }),
    "tea_light": (1, {
        "usable_estimated_pocket": ((1,), lambda t: _pocket(t, measured=False)),
        "estimated_control": ((1,), _estimate),
        "measured_clearance_and_floor": ((2,), lambda t: _pocket(t, measured=True)),
    }),
    "cable_exit": (1, {
        "two_equal_exits": ((1,), lambda t: _notches(t, 10)),
        "widen_positive_exit_only": ((2,), lambda t: _notches(t, 14)),
    }),
    "flower_charm": (1, {
        "six_rounded_lobes": ((1,), _flower),
        "center_bore_only": ((1, 2), _charm_hole),
    }),
    "coaster_restore": (2, {
        "two_blanks": ((1,), lambda t: _coasters(t, False)),
        "both_recessed": ((2,), lambda t: _coasters(t, True)),
        "small_restored": ((1, 3), lambda a, b: _match(_pair(b)[0], _pair(a)[0])),
        "large_retained": ((2, 3), lambda a, b: _match(_pair(b)[1], _pair(a)[1])),
    }),
    "ring_stand": (2, {
        "original_assembly": ((1,), lambda t: _ring(t, 0.3)),
        "new_clearance": ((2,), lambda t: _ring(t, 0.6)),
        "unchanged_stand": ((1, 2), _same_stand),
        "bore_only": ((1, 2), _ring_edit),
    }),
    "desk_wedge": (1, {
        "initial_ramp": ((1,), lambda t: _wedge(t, 10)),
        "revised_ramp": ((2,), lambda t: _wedge(t, 14)),
    }),
    "shelf_spacer": (1, {
        "mounting_blank": ((1,), lambda t: _match(_local(t.parts[0], long_x=True), _spacer_blank())),
        "rim_and_mounts": ((2,), _spacer_keep),
        "lighter_through_cut": ((1, 2), _windows),
    }),
}


def score(case: dict, versions: list[Path | None]) -> dict:
    """Check one fresh saved version per message, ordered by the maker's turns."""
    name = case["id"]
    count, tests = _TESTS[name]
    checks, evidence, errors, turns = {}, {}, {}, {}
    expected = max(max(indices) for indices, _ in tests.values())
    if len(versions) > expected:
        raise ValueError("give one final version directory per turn")
    seen = set()
    for i in range(1, expected + 1):
        path = versions[i - 1] if i <= len(versions) else None
        if path is None:
            errors[f"turn_{i}"] = "no_version"
            continue
        try:
            path = Path(path).resolve(strict=True)
            if path in seen:
                errors[f"turn_{i}"] = "no_new_version"
                continue
            seen.add(path)
            turn = Turn.read(path, count)
            turns[i] = turn
            evidence[f"turn_{i}"] = [
                {"size_mm": list(_size(s)), "volume_mm3": s.volume} for s in turn.parts
            ]
        except Exception as exc:  # noqa: BLE001 - CAD failures stay in the denominator.
            errors[f"turn_{i}"] = type(exc).__name__
    for key, (required, probe) in tests.items():
        checks[key] = False
        if all(i in turns for i in required):
            try:
                ok, data = probe(*(turns[i] for i in required))
                json.dumps(data, allow_nan=False)
                checks[key] = bool(ok)
                evidence[key] = data
            except Exception as exc:  # noqa: BLE001 - a failed kernel probe is never a pass.
                errors[key] = type(exc).__name__
    return {"id": name, "scorer": SCORER_VERSION, "passed": all(checks.values()),
            "score": sum(checks.values()) / len(checks), "checks": checks,
            "evidence": evidence, "errors": errors}
