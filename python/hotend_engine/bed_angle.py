"""Find a rotation about Z for a footprint that doesn't fit at 0 or 90 degrees.

The mesh suggests an angle. The caller must check the transformed solid before use.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np
from manifold3d import CrossSection


@dataclass(frozen=True)
class BedTurn:
    """Rotation of a resting part in the bed plane, and its new enclosing box."""

    angle: float
    width: float
    depth: float
    low: tuple[float, float] = (0., 0.)


def rotation_about_z(angle: float) -> np.ndarray:
    """Rigid positive rotation in degrees. Preserve exact axis-aligned transforms."""
    if angle == 0.0:
        return np.eye(3)
    if angle == 90.0:
        return np.array([[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]])
    radians = math.radians(angle)
    c, s = math.cos(radians), math.sin(radians)
    return np.array([[c, -s, 0.], [s, c, 0.], [0., 0., 1.]])


def free_spans(room: tuple, keepouts: tuple, slack: float) -> list[tuple[float, float]]:
    """Non-dominated width/depth pairs for an empty plate with rectangular exclusions.

    Every feasible rectangle can slide left and down until each edge is against
    the reach or a zone. Sweep right from each such origin, lowering the ceiling
    at each obstacle. Only the distinct trade-offs need another angle search.
    """
    left, right, front, back, _ = room
    starts_x = {left, *(zone.max[0] + slack for zone in keepouts)}
    starts_y = {front, *(zone.max[1] + slack for zone in keepouts)}
    zones = sorted(keepouts, key=lambda z: z.min[0])
    spans = set()
    for x in starts_x:
        for y in starts_y:
            if not (left <= x < right and front <= y < back):
                continue
            top = back
            for zone in zones:
                if zone.max[0] < x or zone.max[1] < y or zone.min[1] - slack >= top:
                    continue
                end = min(right, zone.min[0] - slack)
                if end > x:
                    spans.add((end - x, top - y))
                top = zone.min[1] - slack
                if top <= y:
                    break
            if top > y:
                spans.add((right - x, top - y))
    choices = []
    for width, depth in sorted(spans, reverse=True):
        if not choices or depth > choices[-1][1]:
            choices.append((width, depth))
    return sorted(choices, key=lambda span: -math.prod(span))


def best_yaw(xy: np.ndarray, room: tuple[float, float]) -> float | None:
    """Degrees counter-clockwise maximizing the smaller of X and Y spare, or None.

    Only hull vertices affect the bounding box. Between successive hull edges lining
    up with either bed axis, each span has the form a cos(yaw) + b sin(yaw) for a
    fixed pair of extreme points. Each span is concave in that interval (its second
    derivative is minus the span). The best minimum spare thus occurs at an endpoint
    or where the two spares are equal. This also finds narrow windows between whole
    degrees. Evaluate the events in O(n log n) time and O(n) memory.
    """
    if len(xy) < 3 or not np.isfinite(xy).all():
        return None
    polygons = CrossSection.hull_points(np.ascontiguousarray(xy, dtype=float)).to_polygons()
    if not polygons or len(polygons[0]) < 3:
        return None
    hull = polygons[0]  # counter-clockwise
    # Limit work even on very dense curves. Inscribed chords only propose an angle.
    if len(hull) > 16384:
        hull = hull[::math.ceil(len(hull) / 16384)]
    dx, dy = (np.roll(hull, -1, axis=0) - hull).T
    normals = np.arctan2(-dx, dy) % math.tau
    order = np.argsort(normals)
    normals = normals[order]
    quarter = math.pi / 2
    events = -normals % quarter
    boundaries = np.unique(np.r_[0., events, events + quarter, math.pi])
    lo, hi = boundaries[:-1], boundaries[1:]
    mid = (lo + hi) / 2

    def extreme(axis: float) -> np.ndarray:
        # An outward normal marks the end of its starting vertex's support interval.
        indices = np.searchsorted(normals, (axis - mid) % math.tau) % len(normals)
        return hull[order[indices]]

    a, b = (extreme(0) - extreme(math.pi)).T
    d, c = (extreme(quarter) - extreme(-quarter)).T
    b = -b
    # Equal spares where (a-c) cos(yaw) + (b-d) sin(yaw) = room_x - room_y.
    radius = np.hypot(a - c, b - d)
    phase = np.arctan2(b - d, a - c)
    delta = np.arccos(np.clip((room[0] - room[1]) / np.maximum(radius, 1e-12), -1, 1))
    best = (-math.inf, 0.)
    for yaw in (lo, hi, (phase + delta) % math.tau, (phase - delta) % math.tau):
        yaw = np.clip(yaw, lo, hi)
        cos, sin = np.cos(yaw), np.sin(yaw)
        spare = np.minimum(room[0] - (a * cos + b * sin), room[1] - (c * cos + d * sin))
        # Among equivalent choices use the smallest turn, independent of round-off.
        index = np.flatnonzero(spare >= spare.max() - 1e-9)[0]
        best = max(best, (round(float(spare[index]), 9), -float(yaw[index])))
    return round(math.degrees(-best[1]), 10)
