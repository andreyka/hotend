"""Match the nodes of triangulated CAD faces and check for collapsed facets."""

from __future__ import annotations

from collections.abc import Iterable
from typing import Any

import numpy as np


def has_flat_facets(vertices: np.ndarray, triangles: np.ndarray) -> bool:
    """Test the coordinates at the precision in which the file will use them."""
    for first in range(0, len(triangles), 100_000):
        a, b, c = vertices[triangles[first:first + 100_000]].astype(
            np.float64, copy=False
        ).transpose(1, 0, 2)
        if np.any(np.all(np.cross(b - a, c - a) == 0, axis=1)):
            return True
    return False


def weld(
    points: np.ndarray, corners: np.ndarray, face_starts: list[int], decimals: int
) -> tuple[np.ndarray, np.ndarray] | None:
    """Keep vertices in first-seen order. Ignore repeated nodes at e.g. a sphere's
    poles, but never discard the last triangle of any face of the original shape."""
    rounded = np.round(points, decimals) + 0.0  # canonicalise minus zero
    unique, first, inverse = np.unique(rounded, axis=0, return_index=True, return_inverse=True)
    order = np.argsort(first, kind="stable")
    rank = np.empty(len(order), dtype=np.int64)
    rank[order] = np.arange(len(order))
    triangles = rank[inverse.ravel()][corners]
    distinct = ((triangles[:, 0] != triangles[:, 1]) & (triangles[:, 1] != triangles[:, 2])
                & (triangles[:, 2] != triangles[:, 0]))
    if not np.logical_or.reduceat(distinct, face_starts).all():
        return None
    return unique[order], triangles[distinct]


def shared_nodes(surfaces: Iterable[Any], points: np.ndarray) -> np.ndarray | None:
    """Match two samples only when they belong to the same edge and index in the B-rep.

    OCCT can report a different position for one node on each side of a seam. Its edge
    polygons list samples in edge order, even for faces traversing the edge in reverse.
    Follow them across adjoining faces, including both uses of a seam on a periodic face.
    Refuse any movement beyond ten millionths of a millimetre, including chains at corners.
    """
    from OCP.BRep import BRep_Tool
    from OCP.collections import (
        IndexedMap_TopoDS_Shape_TopTools_ShapeMapHasher as EdgeMap,
    )
    from OCP.TopAbs import TopAbs_EDGE
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopLoc import TopLoc_Location
    from OCP.TopoDS import TopoDS

    location = TopLoc_Location()
    edges = EdgeMap()
    seen: dict[int, list[int]] = {}
    parent = np.arange(len(points))
    offset = -1
    for face in surfaces:
        mesh = BRep_Tool.Triangulation_s(face.wrapped, location)
        if mesh is None:
            return None
        explorer = TopExp_Explorer(face.wrapped, TopAbs_EDGE)
        while explorer.More():
            edge = TopoDS.Edge(explorer.Current())
            explorer.Next()
            polygon = BRep_Tool.PolygonOnTriangulation_s(edge, mesh, location)
            if polygon is None:
                continue
            nodes = [offset + polygon.Node(i) for i in range(1, polygon.NbNodes() + 1)]
            other = seen.setdefault(edges.Add(edge), nodes)
            if other is nodes or len(other) != len(nodes):
                continue
            for a, b in zip(other, nodes, strict=True):
                while parent[a] != a:
                    a = parent[a]
                while parent[b] != b:
                    b = parent[b]
                parent[max(a, b)] = min(a, b)
        offset += mesh.NbNodes()
    while np.any(parent != parent[parent]):
        parent = parent[parent]
    aligned = points[parent]
    if np.array_equal(points, aligned) or np.any(np.linalg.norm(points - aligned, axis=1) > 1e-5):
        return None
    return aligned
