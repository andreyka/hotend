"""Task-specific observations from the final STEP, independent of model names and claims.

These are bounded geometric proxies for the benchmark, not production checks. They assume
the usual upright assembled orientation, with rectangular parts parallel to the XY axes.
The engine's printing tessellation is rebuilt from STEP and sectioned with Manifold.
All distances in mm. A missing, malformed or unsupported solid earns no shape credit.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np
from manifold3d import CrossSection, Manifold, Mesh64

# Allow for tessellation near curved walls and avoid degenerate, exactly tangent tests.
EPS = 0.1


def _mesh(solid: Any) -> Manifold:
    from hotend_engine.export import print_mesh

    points, triangles = print_mesh(solid)
    shape = Manifold(Mesh64(np.ascontiguousarray(points), np.ascontiguousarray(triangles, dtype=np.uint64)))
    if shape.is_empty() or shape.volume() <= 0:
        raise ValueError("empty mesh")
    return shape


def _widths(section: CrossSection) -> tuple[float, float]:
    x, y, u, v = section.bounds()
    return u - x, v - y


def _center(section: CrossSection) -> tuple[float, float]:
    x, y, u, v = section.bounds()
    return (u + x) / 2, (v + y) / 2


def _holes(section: CrossSection) -> list[CrossSection]:
    """Only closed, interior contours. An open side is not a compartment."""
    holes = []
    for loop in section.to_polygons():
        # Manifold orients hole boundaries clockwise. Positive fill drops reversed
        # exterior loops, which allows nonconvex compartment outlines.
        inside = CrossSection([loop[::-1]])
        if not inside.is_empty():
            holes.append(inside - section)
    return holes


def _rectangle(w: float, h: float, at: tuple[float, float]) -> CrossSection:
    return CrossSection.square((w - EPS, h - EPS), center=True).translate(at)


def _fits(slot: CrossSection, w: float, h: float) -> bool:
    return not slot.is_empty() and (_rectangle(w, h, _center(slot)) - slot).area() < 0.01


def _round(section: CrossSection, minimum: float) -> bool:
    w, h = _widths(section)
    # An inscribed circular opening and a nearly circular bounding footprint.
    return (min(w, h) >= minimum - EPS and abs(w - h) < 0.03 * max(w, h)
            and abs(section.area() / (w * h) - math.pi / 4) < 0.025
            and not section.offset(-0.48 * max(w, h)).is_empty())


def _pockets(body: Manifold, z: float) -> list[CrossSection]:
    """A void at z must be open from above and supported below, excluding tubes."""
    top = body.trim_by_plane((0, 0, 1), z).project()
    floor = body.trim_by_plane((0, 0, -1), -z).project()
    return [hole for hole in _holes(body.slice(z)) if hole.area() >= 100
            and (hole - floor).area() < 0.05 * hole.area()
            and (hole ^ top).area() < 0.05 * hole.area()]


def _floors(body: Manifold, depth: float) -> list[float]:
    """Actual upward horizontal faces. Bound the number of expensive projections."""
    mesh = body.to_mesh64()
    triangles = mesh.vert_properties[mesh.tri_verts, :3]
    triangles = triangles[np.ptp(triangles[:, :, 2], axis=1) < 1e-5]
    normals = np.cross(triangles[:, 1] - triangles[:, 0], triangles[:, 2] - triangles[:, 0])
    up = normals[:, 2] > 0
    levels, indices = np.unique(triangles[up, 0, 2].round(5), return_inverse=True)
    areas = np.bincount(indices, weights=normals[up, 2])
    top = body.bounding_box()[5]
    levels = [float(levels[i]) for i in np.argsort(-areas) if top - levels[i] >= depth - EPS]
    return levels[:16]


def _wells(body: Manifold, floor: float, depth: float) -> list[CrossSection]:
    """Closed mouths at the required depth with continuous overhead clearance.

    Intersect with the section directly below the actual floor. A thin shelf or
    distant base under a smaller compartment cannot masquerade as a deep well.
    """
    mouths = _pockets(body, floor + depth - EPS)
    occupied = body.trim_by_plane((0, 0, 1), floor + EPS).project()
    support = body.slice(floor - EPS)
    return [(mouth - occupied) ^ support for mouth in mouths]


def _rails(body: Manifold, floor: float, depth: float, slots: list[CrossSection], axis: int) -> bool:
    """Low end stops allow finger access. Require continuous anti-roll rails instead.

    Project the void of the full depth slab. What remains is material at *every*
    height up to the required depth. Check both sides of each slot for a continuous
    rail covering the middle 80% of the cell, even if the end stops are shorter.
    """
    x, y, _, u, v, _ = body.bounding_box()
    slab = Manifold.cube((u - x, v - y, depth - 2 * EPS)).translate((x, y, floor + EPS))
    retained = slab.project() - (slab - body).project()
    for slot in slots:
        center = _center(slot)
        bounds = slot.bounds()
        for side in (-1, 1):
            at = list(center)
            at[axis] = bounds[axis + (2 if side > 0 else 0)] + side * 0.35
            size = (0.6, 40.4) if axis == 0 else (40.4, 0.6)
            if (_rectangle(*size, tuple(at)) - retained).area() > 0.01:
                return False
    return True


def _tray(probe: str, body: Manifold) -> tuple[bool, str]:
    x, y, _, u, v, _ = body.bounding_box()
    depth = 20 if probe == "drawer_tray" else 7
    counts = []
    for floor in _floors(body, depth):
        slots = _wells(body, floor, 1 if probe == "battery_tray" else depth)
        counts.append(len(slots))
        if probe == "drawer_tray":
            if (len(slots) == 3 and all(slot.area() >= 100 for slot in slots)
                    and any(_fits(slot, 76, 76) for slot in slots)):
                return True, "three open compartments with room for a 76 x 76 x 20 mm block"
        elif len(slots) == 4 and all(not slot.is_empty() for slot in slots):
            for w, h in ((14.5, 50.5), (50.5, 14.5)):
                axis = int(w > h)
                span = (u - x, v - y)[axis]
                centers = sorted(_center(slot)[axis] for slot in slots)
                orthogonal = [_center(slot)[1 - axis] for slot in slots]
                if (span <= 80 + EPS and min(np.diff(centers)) >= 14.5 - EPS
                        and max(orthogonal) - min(orthogonal) <= 2
                        and all(_fits(slot, w, h) for slot in slots)
                        and _rails(body, floor, depth, slots, axis)):
                    return True, f"four parallel AA pockets, 7 mm deep across {span:.1f} mm"
    return False, f"compartment counts {counts} at {depth} mm depth, no matching layout or clearance"


def _coaster(body: Manifold) -> tuple[bool, str]:
    x, y, _, u, v, top = body.bounding_box()
    for floor in _floors(body, 1):
        if top - floor > 8 + EPS:
            continue
        # A closed contour at one height can conceal a slot lower down. Check
        # connectivity through a slab spanning the first millimetre of the rim.
        # Exterior air reaches the padded slab boundary, even via a narrow slot.
        slab = Manifold.cube((u - x + 2, v - y + 2, 1 - EPS))
        air = slab.translate((x - 1, y - 1, floor + EPS / 2)) - body
        wells = _wells(body, floor, 1)
        for region in air.decompose():
            a, b, _, c, d, _ = region.bounding_box()
            if a < x - EPS or b < y - EPS or c > u + EPS or d > v + EPS:
                continue
            inside = region.slice(floor + 0.5)
            if any(not (mouth ^ inside).offset(-(82 - EPS) / 2).is_empty() for mouth in wells):
                return True, f"supported 82 mm disc inside a {top - floor:.2f} mm rim"
    return False, "no 82 mm disc inside a continuous, supported rim 1 to 8 mm deep"


def _cup(body: Manifold) -> tuple[bool, str]:
    bottom, top = body.bounding_box()[2::3]
    heights = [bottom + (top - bottom) * h for h in (0.35, 0.8)]
    counts = []
    for z in heights:
        hull = body.slice(z).hull().simplify(EPS)
        if hull.is_empty():
            return False, "empty cup section"
        contour = hull.to_polygons()[0]
        lengths = np.linalg.norm(contour - np.roll(contour, 1, axis=0), axis=1)
        counts.append(int(np.count_nonzero(lengths > 0.08 * lengths.sum())))
    mouth = any(not slot.is_empty() and _fits(slot, 60, 60)
                for floor in _floors(body, 90) for slot in _wells(body, floor, 90))
    return counts == [6, 6] and mouth, f"major sides {counts}, open 60 x 60 x 90 mm pocket: {mouth}"


def _basket(body: Manifold, lid: Manifold) -> tuple[bool, str]:
    bottom, top = body.bounding_box()[2::3]
    rim = body.slice((bottom + top) / 2)
    cover = lid.project()
    round_parts = _round(rim.hull(), 62) and _round(cover.hull(), 62)
    covered = False
    for floor in _floors(body, 48):
        if lid.bounding_box()[5] < top - EPS or lid.bounding_box()[2] > top + 1:
            continue
        # A lid skirt may overlap the rim, but not the figure's occupied volume.
        below = lid.trim_by_plane((0, 0, -1), -(floor + 48 - EPS)).project()
        for well in _wells(body, floor, 48):
            if (not well.is_empty() and _round(well, 62)
                    and (well - cover).area() <= 0.05 * well.area()
                    and not (well - below).offset(-(62 - EPS) / 2).is_empty()):
                covered = True
    return round_parts and covered, f"round basket and lid: {round_parts}, covered 62 x 48 mm well: {covered}"


def _long_x(body: Manifold) -> Manifold:
    x, y, _, u, v, _ = body.bounding_box()
    return body.rotate((0, 0, 90)) if v - y > u - x else body


def _phone(body: Manifold) -> tuple[bool, str]:
    body = _long_x(body)
    for floor in _floors(body, 10):
        # Use the actual floor and the inside of the surrounding walls. The
        # outer bounding box need not be symmetric about the phone's seat.
        occupied = body.trim_by_plane((0, 0, 1), floor + EPS).project()
        support = body.slice(floor - EPS)
        material = body.trim_by_plane((0, 0, 1), floor - 4 + EPS).project()
        for mouth in _holes(occupied):
            if not _fits(mouth, 130, 80):
                continue
            cx, cy = _center(mouth)
            back = _rectangle(70, 75, (cx, cy))
            if (back - support).area() > 0.05 * back.area():
                continue
            for sign in (-1, 1):
                camera = _rectangle(25, 80, (cx + sign * 52.5, cy))
                if (camera ^ material).area() < 0.01:
                    return True, (f"supported 130 x 80 x 10 mm phone at z={floor:.2f}, "
                                  "clear 25 x 80 x 4 mm camera relief at a short end")
    return False, "no supported 130 x 80 x 10 mm seat with a 25 x 80 x 4 mm camera relief at the end"


def _opening(body: Manifold, lid: Manifold, usb: bool) -> tuple[bool, str]:
    x, y, _, u, v, _ = body.bounding_box()
    ends = (90, 270) if u - x >= v - y else (0, 180)
    for turn in (ends if usb else (0, 90, 180, 270)):
        wall = body.rotate((0, 0, turn))
        cover = lid.rotate((0, 0, turn))
        # Project both assembled parts onto the same near side. Start from gaps
        # in the base so a gap between the lid and rim cannot supply a passage.
        lo, hi = wall.bounding_box()[1::3]
        midway = (lo + hi) / 2
        projection = wall.trim_by_plane((0, 1, 0), midway).rotate((90, 0, 0)).project()
        blocked = cover.trim_by_plane((0, 1, 0), midway).rotate((90, 0, 0)).project()
        for gap in (projection.hull() - projection - blocked).decompose():
            if usb and _fits(gap, 12, 7):
                return True, "12 x 7 mm short-wall passage with the lid fitted"
            if not usb and not gap.offset(-(9 - EPS) / 2).is_empty():
                return True, "9 mm cable passage with the lid fitted"
    return False, "no 12 x 7 mm USB passage" if usb else "no 9 mm cable passage"


def _corner(body: Manifold, lid: Manifold) -> tuple[bool, str]:
    x, y, bottom, u, v, top = body.bounding_box()
    through = [h for h in _holes(lid.project()) if _round(h, 3) and max(_widths(h)) <= 4.2]
    if len(through) == 1:
        cx, cy = _center(through[0])
        corner = (0 < min(cx - x, u - cx) < 0.25 * (u - x)
                  and 0 < min(cy - y, v - cy) < 0.25 * (v - y))
        for fraction in (0.75, 0.5, 0.25, 0.9):
            z = bottom + fraction * (top - bottom)
            for bore in _holes(body.slice(z)):
                if not (corner and _round(bore, 2) and max(_widths(bore)) <= 6
                        and math.dist((cx, cy), _center(bore)) < 0.2):
                    continue
                # A sealed inner cavity also has round sections. Require an
                # unobstructed pilot from above down to this measured section.
                pilot = CrossSection.circle((2 - EPS) / 2, 64).translate(_center(bore))
                material = body.trim_by_plane((0, 0, 1), z).project()
                if (pilot ^ material).area() < 0.01 and (pilot - through[0]).area() < 0.01:
                    return True, "one corner lid hole aligns with an accessible bore in the base"
    return False, f"{len(through)} M3-sized lid holes, no unique aligned corner bore"


def measure(path: Path, probe: str) -> dict[str, Any]:
    """Choose the tallest solid as the body, keeping the assembled XY frame."""
    from build123d import import_step

    try:
        solids = import_step(str(path)).solids()
        count = 2 if probe in {"steamer_basket", "snap_box", "board_enclosure", "hooked_box"} else 1
        if len(solids) != count:
            return {"probe": probe, "passed": False, "why": f"read {len(solids)} solids, expected {count}"}
        solids = sorted(solids, key=lambda solid: solid.bounding_box().size.Z, reverse=True)
        body = _mesh(solids[0])
        if probe in {"battery_tray", "drawer_tray"}:
            ok, why = _tray(probe, body)
        elif probe == "coaster":
            ok, why = _coaster(body)
        elif probe == "pen_cup":
            ok, why = _cup(body)
        elif probe == "steamer_basket":
            ok, why = _basket(body, _mesh(solids[1]))
        elif probe == "phone_case":
            ok, why = _phone(body)
        elif probe in {"snap_box", "board_enclosure"}:
            ok, why = _opening(body, _mesh(solids[1]), probe == "board_enclosure")
        elif probe == "hooked_box":
            ok, why = _corner(body, _mesh(solids[1]))
        else:
            raise ValueError(f"unknown probe {probe}")
        return {"probe": probe, "passed": bool(ok), "why": why}
    except Exception as error:  # noqa: BLE001 - invalid STEP or unreadable mesh is never a pass
        return {"probe": probe, "passed": False, "why": f"STEP probe failed ({type(error).__name__})"}
