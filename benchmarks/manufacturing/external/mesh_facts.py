"""Adapt one indexed STL in bed coordinates to Hotend's plate measurements.

One planar face per triangle. Welded vertex indices identify shared edges.
STLs have no declared fits or analytic cylinder faces, so there is no fit
metadata or cylindrical hole-ceiling recognition. Wall thickness stays unknown.
Only used by this offline comparison.
"""

from types import SimpleNamespace

import numpy as np
from build123d import GeomType
from hotend_engine import prepare, printfacts


class _Line:
    geom_type = GeomType.LINE

    def __init__(self, start, end):
        self.start = start
        self.delta = end - start
        self.length = float(np.linalg.norm(self.delta))

    def position_at(self, t):
        return self.start + t * self.delta


class _BedEdges:
    """Provide only the edges requested by the contact-region calculation."""

    def __init__(self, vertices, triangles):
        self.vertices = vertices
        self.triangles = triangles
        self.edges = {}

    def of(self, face):
        a, b, c = map(int, self.triangles[face])
        for i, j in ((a, b), (b, c), (c, a)):
            key = (min(i, j), max(i, j))
            if key not in self.edges:
                self.edges[key] = _Line(self.vertices[i], self.vertices[j])
            yield key


def plate_facts(vertices, triangles, measures, limit_deg):
    """Measure the same mesh in the final rigid pose used for slicing."""
    xyz = vertices[triangles]
    cross = np.cross(xyz[:, 1] - xyz[:, 0], xyz[:, 2] - xyz[:, 0])
    lengths = np.linalg.norm(cross, axis=1)
    if not np.all(lengths > 0):
        raise ValueError("A zero-area triangle reached the measurement step")
    normals = cross / lengths[:, None]
    centers = xyz.mean(axis=1)
    low = float(vertices[:, 2].min())
    bed = np.flatnonzero(
        (normals[:, 2] < printfacts._LEVEL)
        & (np.abs(centers[:, 2] - low) <= prepare.BED_TOLERANCE_MM)
    )
    contact = float(measures["contact"])
    areas = lengths * 0.5
    if not np.isclose(areas[bed].sum(), contact, atol=1e-6):
        raise ValueError("Posed contact area differs from the orientation measurement")
    turn = np.eye(3)
    regions = printfacts._contact_regions(
        [],
        _BedEdges(vertices, triangles),
        bed.tolist(),
        dict(zip(bed, areas[bed], strict=True)),
        turn,
    )
    strips, loops = [], []
    for region in regions:
        if region["perimeter"] > 0:
            ratio = 2 * region["area"] / region["perimeter"]
            wall = printfacts._narrowest_wall(region["edges"], turn)
            strips.append(
                wall
                if wall is not None and wall < printfacts._WALL_MARGIN * ratio
                else ratio
            )
        loops.extend(
            {"min_width_mm": round(loop["min_width"], 3), "fit": False}
            for loop in region["inner"]
        )
    loops.sort(key=lambda loop: -loop["min_width_mm"])
    span = (
        float(np.ptp(xyz[bed, :, :2].reshape(-1, 2), axis=0).max()) if len(bed) else 0.0
    )
    height = float(measures["height"])
    overhang = float(measures["overhang"])
    indices = np.arange(len(triangles))
    geometry = SimpleNamespace(
        planar_normals=normals,
        planar_points=centers,
        planar_areas=areas,
        planar_index=indices,
    )
    mesh = SimpleNamespace(
        vertices=vertices, triangles=triangles, triangle_face=indices
    )
    # Empty analytic face list disables precise bore recognition. Each triangle
    # still has its own plane for the engine's bridge and free-overhang tests.
    hanging = (
        printfacts._overhang_regions(
            geometry,
            mesh,
            [],
            turn[2],
            turn,
            prepare.overhang_threshold(limit_deg),
            low,
            overhang,
        )
        if overhang > 1e-9
        else ([], 0.0)
    )
    # Same conservative fallback as printfacts.piece_facts when classification
    # cannot account for the full measured area.
    classified, over_part = hanging if hanging is not None else (None, overhang)
    piece = {
        "contact_mm2": round(contact, 6),
        "contact_perimeter_mm": round(sum(r["perimeter"] for r in regions), 6),
        "strip_width_mm": round(min(strips, default=0.0), 6),
        "contact_span_mm": round(span, 6),
        "height_mm": round(height, 6),
        "slenderness": round(printfacts._slenderness(height, contact, regions), 6),
        "overhang_mm2": round(overhang, 6),
        "fit_overhang_mm2": 0.0,
        "overhang_over_part_mm2": round(min(overhang, over_part), 6),
        "overhang_regions": classified,
        "inner_loops": loops[: printfacts.MAX_ENTRIES],
        "fit_at_bed": [],
        "min_wall_mm": None,
    }
    return printfacts.plate_facts("PLA", [piece])
