"""Task-specific observations from the final STEP, independent of model names and claims.

These are bounded geometric proxies for the benchmark, not production checks. They assume
the usual upright assembled orientation, with rectangular parts parallel to the XY axes.
Manifold sections locate candidate seats and walls. The phone, camera and note
block also require collision-free sweeps checked against the original STEP solid.
All distances in mm. A missing, malformed or unsupported solid earns no shape credit.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np
from manifold3d import CrossSection, Manifold, Mesh64

from .eval_reference import _common

# Allow for tessellation near curved walls and avoid degenerate, exactly tangent tests.
EPS = 0.1
# Same face allowance as a model's keepout_box, independent of the mesh tolerance.
INSET = 0.005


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


def _overlap(solid: Any, at: tuple[float, float], size: tuple[float, float],
             bottom: float, top: float) -> float:
    """Volume in an axis-aligned clearance prism. An incomplete Boolean fails closed."""
    from build123d import Plane, Solid

    x, y = at
    w, h = size
    origin = (x - w / 2 + INSET, y - h / 2 + INSET, bottom + INSET)
    probe = Solid.make_box(w - 2 * INSET, h - 2 * INSET, top - bottom - 2 * INSET, Plane(origin))
    return _common(solid, probe)


def _walls(body: Manifold, floor: float, depth: float, inset: float = EPS) -> CrossSection:
    """Subtract the projected air in the slab to keep material at every height."""
    x, y, _, u, v, _ = body.bounding_box()
    slab = Manifold.cube((u - x, v - y, depth - 2 * inset)).translate((x, y, floor + inset))
    return slab.project() - (slab - body).project()


def _rails(body: Manifold, floor: float, depth: float, slots: list[CrossSection], axis: int) -> bool:
    """Require continuous anti-roll rails along the middle 80% of each cell."""
    retained = _walls(body, floor, depth)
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


def _drawer_wells(body: Manifold, floor: float, depth: float) -> list[CrossSection]:
    """A finger notch can open an outer wall without joining two compartments.

    Require a closed lower third. Within that outline the full-height walls
    must still separate the three wells. A local opening may interrupt at most
    20% of a rim and cannot span half the narrower side. Use a 0.5 mm boundary
    strip and 2 mm reach to allow rounded transitions at the floor.
    """
    low = _walls(body, floor, depth / 3, INSET)
    wells = [well for well in _holes(low) if well.area() >= 100]
    if len(wells) != 3:
        return []
    outline = low
    for well in wells:
        outline = outline + well
    full = _walls(body, floor, depth, INSET)
    near_wall = full.offset(2)
    for cell in (outline - full).decompose():
        if sum((cell ^ well).area() > 0 for well in wells) > 1:
            return []

    support = body.slice(floor - INSET)
    occupied = body.trim_by_plane((0, 0, 1), floor + INSET).project()
    clear = []
    for well in wells:
        rim = well - well.offset(-0.5)
        gaps = rim - near_wall
        if gaps.area() > 0.2 * rim.area() or any(
            max(_widths(gap)) >= min(_widths(well)) / 2
            for gap in gaps.decompose() if not gap.is_empty()
        ):
            return []
        # Each floor must support at least 95% of its well. Require at least half
        # the footprint clear from above, with room for a 10 mm disc.
        slot = (well - occupied) ^ support
        if ((well - support).area() > 0.05 * well.area()
                or slot.area() < max(100, well.area() / 2) or slot.offset(-5 + EPS).is_empty()):
            return []
        clear.append(slot)
    return clear


def _drawer(body: Manifold, solid: Any) -> tuple[bool, str]:
    top = body.bounding_box()[5]
    retained = False
    for floor in _floors(body, 20):
        wells = _drawer_wells(body, floor, 20)
        if not wells:
            continue
        retained = True
        for slot in wells:
            if _fits(slot, 76, 76) and not _overlap(solid, _center(slot), (76, 76), floor, top + 20):
                return True, "three retained compartments and a clear path for a 76 x 76 x 20 mm block"
    if retained:
        return False, "no supported 76 x 76 x 20 mm block can enter the three wells from above"
    return False, "no three supported open wells separated by continuous 20 mm dividers"


def _battery_tray(body: Manifold) -> tuple[bool, str]:
    x, y, _, u, v, _ = body.bounding_box()
    depth = 7
    counts = []
    for floor in _floors(body, depth):
        slots = _wells(body, floor, 1)
        counts.append(len(slots))
        if len(slots) == 4 and all(not slot.is_empty() for slot in slots):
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


def _phone(body: Manifold, solid: Any) -> tuple[bool, str]:
    """Locate a seat independently of lips above it. Keep the camera fixed to
    the phone while testing both possible short ends, then sweep vertically.
    A clear final pose alone cannot demonstrate insertion through a flexing rim.
    """
    top = body.bounding_box()[5]
    body_hit = camera_hit = blocked = None
    for floor in _floors(body, 10):
        sides = body.trim_by_plane((0, 0, 1), floor + EPS)
        sides = sides.trim_by_plane((0, 0, -1), -(floor + 10 - EPS))
        support = body.slice(floor - INSET)
        for mouth in _holes(sides.project()):
            cx, cy = _center(mouth)
            w, h = _widths(mouth)
            portrait = h > w
            back = _rectangle(75, 70, (cx, cy)) if portrait else _rectangle(70, 75, (cx, cy))
            if (back - support).area() > 0.05 * back.area() or (back - mouth).area() > 0.05 * back.area():
                continue
            size = (80, 130) if portrait else (130, 80)
            intrusion = _overlap(solid, (cx, cy), size, floor, floor + 10)
            if intrusion:
                body_hit = intrusion
                continue
            bar = (80, 25) if portrait else (25, 80)
            # The camera travels inside the phone footprint above the seat.
            # Extend its prism to meet the body probe without a gap at the seam.
            intrusion = min(
                _overlap(solid, (cx, cy + d) if portrait else (cx + d, cy),
                         bar, floor - 4, floor + 2 * INSET)
                for d in (-52.5, 52.5)
            )
            if intrusion:
                camera_hit = intrusion
                continue
            blocked = _overlap(solid, (cx, cy), size, floor, top + 10)
            if not blocked:
                return True, (f"supported 130 x 80 x 10 mm phone at z={floor:.2f}, "
                              "clear 25 x 80 x 4 mm camera relief and rigid vertical insertion")
    if blocked:
        return False, (f"seated phone and camera clear, rigid vertical insertion blocked "
                       f"({blocked:.5g} mm3 interference), flexibility unverified")
    if camera_hit:
        return False, f"phone body clears, seated camera blocked at either end ({camera_hit:.5g} mm3 minimum)"
    if body_hit:
        return False, f"seated phone body blocked ({body_hit:.5g} mm3 interference)"
    return False, "no supported seat for a 130 x 80 x 10 mm phone"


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
        if probe in {"drawer_tray", "phone_case"} and not solids[0].is_valid:
            raise ValueError("invalid STEP solid")
        if probe == "drawer_tray":
            ok, why = _drawer(body, solids[0])
        elif probe == "phone_case":
            ok, why = _phone(body, solids[0])
        elif probe == "battery_tray":
            ok, why = _battery_tray(body)
        elif probe == "coaster":
            ok, why = _coaster(body)
        elif probe == "pen_cup":
            ok, why = _cup(body)
        elif probe == "steamer_basket":
            ok, why = _basket(body, _mesh(solids[1]))
        elif probe in {"snap_box", "board_enclosure"}:
            ok, why = _opening(body, _mesh(solids[1]), probe == "board_enclosure")
        elif probe == "hooked_box":
            ok, why = _corner(body, _mesh(solids[1]))
        else:
            raise ValueError(f"unknown probe {probe}")
        return {"probe": probe, "passed": bool(ok), "why": why}
    except Exception as error:  # noqa: BLE001 - invalid STEP or unreadable mesh is never a pass
        return {"probe": probe, "passed": False, "why": f"STEP probe failed ({type(error).__name__})"}
