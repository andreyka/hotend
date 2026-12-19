"""Independent readback of the actual STEP exports, without Hotend checks."""

from __future__ import annotations

import math

from build123d import Axis, import_step

_NOISE = 1e-5


def _hit(first, second):
    # Probe these small solids with a different sampling schedule from the worker.
    common = first.intersect(second)
    return common is not None and sum(s.volume for s in common.solids()) > _NOISE


def _same(a, b):
    return math.dist(tuple(a), b) < _NOISE


def _drive(parts):
    spindle, knob = parts["shaft"], parts["knob"]
    center = (6, -5, 2)
    axis = Axis(center, (0, 0, 1))
    stops = [next((k for k in range(1, 11) if _hit(spindle.rotate(axis, sign * k), knob)), None)
             for sign in (-1, 1)]
    return {
        "envelope": _same(knob.bounding_box().size, (27, 27, 12))
        and _same(knob.bounding_box().center(), center)
        and _same(spindle.bounding_box().size, (8.6, 10, 22)),
        "clear": not _hit(spindle, knob),
        "both_stops": None not in stops,
    }


def _slide(parts):
    shoe, guide = parts["shoe"], parts["guide"]
    answer = {
        "stock": _same(shoe.bounding_box().size, (6, 8, 4)),
        "housing": _same(guide.bounding_box().size, (16, 34, 8)),
        "travel": True,
        "minimum": True,
        "maximum": True,
    }
    for station in (0, -1, -3, -5, -7, -8):
        moved = shoe.translate((0, station, 0))
        answer["travel"] &= not _hit(moved, guide)
        for sign in (-1, 1):
            answer["minimum"] &= not _hit(moved.translate((sign * 0.15, 0, 0)), guide)
            answer["maximum"] &= _hit(moved.translate((sign * 0.251, 0, 0)), guide)
    return answer


def measure(path):
    model = import_step(path)
    shapes = {part.label: part for part in model.children}
    if len(shapes) != len(model.children) or any(
        not part.is_valid or len(part.solids()) != 1 or not 0 < part.volume < math.inf
        for part in shapes.values()
    ):
        return {"valid": False}
    if set(shapes) == {"marker"}:
        marker = shapes["marker"]
        return {
            "outline": _same(marker.bounding_box().size, (28, 18, 3)),
            "solid_stock": abs(marker.volume - 28 * 18 * 3) < _NOISE,
        }
    if set(shapes) == {"shaft", "knob"}:
        return _drive(shapes)
    if set(shapes) == {"shoe", "guide"}:
        return _slide(shapes)
    return {"named_parts": False}
