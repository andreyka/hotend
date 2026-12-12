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
    return (_rectangle(w, h, _center(slot)) - slot).area() < 0.01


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


def _tray(probe: str, body: Manifold) -> tuple[bool, str]:
    x, y, bottom, u, v, top = body.bounding_box()
    samples = []
    for fraction in (0.5, 0.7, 0.85, 0.35):
        slots = _pockets(body, bottom + (top - bottom) * fraction)
        samples.append(len(slots))
        if probe == "drawer_tray":
            if len(slots) == 3 and any(_fits(slot, 76, 76) for slot in slots):
                return True, "three open compartments with room for a 76 mm square"
        elif len(slots) == 4:
            for w, h in ((14.5, 50.5), (50.5, 14.5)):
                axis = int(w > h)
                span = (u - x, v - y)[axis]
                centers = [_center(slot)[axis] for slot in slots]
                orthogonal = [_center(slot)[1 - axis] for slot in slots]
                if (span <= 80 + EPS and max(centers) - min(centers) >= 3 * 14.5 - EPS
                        and max(orthogonal) - min(orthogonal) <= 2
                        and all(_fits(slot, w, h) for slot in slots)):
                    return True, f"four parallel AA pockets across {span:.1f} mm"
    return False, f"compartment counts at sampled heights {samples}, no matching layout or clearance"


def _coaster(body: Manifold) -> tuple[bool, str]:
    top = body.bounding_box()[5]
    mouths = _pockets(body, top - 0.5)
    for mouth in mouths:
        # A tall cup is not a low rim, even when the outer limit is met.
        if not mouth.offset(-(82 - EPS) / 2).is_empty() and not _pockets(body, top - 8.0):
            return True, "continuous low rim around a supported 82 mm disc"
    return False, "no 82 mm disc inside a supported rim 0.5 to 8 mm deep"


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
    mouth = any(_fits(slot, 60, 60) for slot in _pockets(body, heights[-1]))
    return counts == [6, 6] and mouth, f"major sides {counts}, open 60 mm square pocket: {mouth}"


def _basket(body: Manifold, lid: Manifold) -> tuple[bool, str]:
    bottom, top = body.bounding_box()[2::3]
    rim = body.slice((bottom + top) / 2)
    cover = lid.project()
    round_parts = _round(rim.hull(), 62) and _round(cover.hull(), 62)
    covered = any(_round(hole, 62) and (hole - cover).area() <= 0.05 * hole.area()
                  for hole in _holes(rim))
    return round_parts and covered, f"round basket and lid: {round_parts}, covered 62 mm mouth: {covered}"


def _long_x(body: Manifold) -> Manifold:
    x, y, _, u, v, _ = body.bounding_box()
    return body.rotate((0, 0, 90)) if v - y > u - x else body


def _phone(body: Manifold) -> tuple[bool, str]:
    body = _long_x(body)
    x, y, bottom, u, v, top = body.bounding_box()
    cx, cy = (x + u) / 2, (y + v) / 2
    back = _rectangle(70, 75, (cx, cy))
    # Verify space for the main phone and its raised camera at one short end.
    main = _rectangle(130, 80, (cx, cy))
    for z in (top - 10 + EPS, bottom + 1, bottom + 2, bottom + 3):
        if top - z < 10 - EPS or (main ^ body.slice(z)).area() > 0.01:
            continue
        supported = (back - body.slice(z - 2 * EPS)).area() < 0.05 * back.area()
        material = body.trim_by_plane((0, 0, 1), z - 4 + EPS).project()
        for sign in (-1, 1):
            camera = _rectangle(25, 80, (cx + sign * 52.5, cy))
            if supported and (camera ^ material).area() < 0.01:
                return True, "supported back and 25 x 80 x 4 mm end relief"
    return False, "no 25 x 80 x 4 mm camera relief at the end of a supported phone back"


def _opening(body: Manifold, usb: bool) -> tuple[bool, str]:
    body = _long_x(body)
    for turn in ((90, 270) if usb else (0, 90, 180, 270)):
        wall = body.rotate((0, 0, turn))
        # Project just the near half onto its side. Material inside that half occludes
        # the route. This excludes blind recesses and includes open-top notches.
        y, v = wall.bounding_box()[1::3]
        wall = wall.trim_by_plane((0, 1, 0), (y + v) / 2)
        projection = wall.rotate((90, 0, 0)).project()
        for gap in (projection.hull() - projection).decompose():
            if usb and _fits(gap, 12, 7):
                return True, "12 x 7 mm short-wall passage"
            if not usb and not gap.offset(-(9 - EPS) / 2).is_empty():
                return True, "9 mm cable passage"
    return False, "no 12 x 7 mm USB passage" if usb else "no 9 mm cable passage"


def _corner(body: Manifold, lid: Manifold) -> tuple[bool, str]:
    x, y, bottom, u, v, top = body.bounding_box()
    through = [h for h in _holes(lid.project()) if _round(h, 3) and max(_widths(h)) <= 4.2]
    if len(through) == 1:
        cx, cy = _center(through[0])
        corner = (0 < min(cx - x, u - cx) < 0.25 * (u - x)
                  and 0 < min(cy - y, v - cy) < 0.25 * (v - y))
        for fraction in (0.75, 0.5, 0.25, 0.9):
            section = body.slice(bottom + fraction * (top - bottom))
            if corner and any(_round(h, 2) and max(_widths(h)) <= 6
                              and math.dist((cx, cy), _center(h)) < 0.2 for h in _holes(section)):
                return True, "one corner lid hole aligns with a bore in the base"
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
            ok, why = _opening(body, probe == "board_enclosure")
        elif probe == "hooked_box":
            ok, why = _corner(body, _mesh(solids[1]))
        else:
            raise ValueError(f"unknown probe {probe}")
        return {"probe": probe, "passed": bool(ok), "why": why}
    except Exception as error:  # noqa: BLE001 - invalid STEP or unreadable mesh is never a pass
        return {"probe": probe, "passed": False, "why": f"STEP probe failed ({type(error).__name__})"}
