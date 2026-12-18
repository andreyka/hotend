"""Mesh adapter for the CAD engine's orientation score. No remeshing or scaling."""

from types import SimpleNamespace

import numpy as np

from hotend_engine import prepare
from hotend_engine.bed_angle import best_yaw, rotation_about_z

REACH = (256.0, 256.0, 260.0)
MARGIN = 5.0
LIMIT = prepare.DEFAULT_MAX_OVERHANG_DEG


class Surface(prepare.PartGeometry):
    """One planar face per facet. Use exact STL vertices and ignore stored normals."""

    def __init__(self, part):
        self.part = SimpleNamespace(name="model")
        self.points = part.vertices
        corners = part.vertices[part.triangles]
        self.planar_points = corners.mean(axis=1)
        cross = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
        self.planar_areas = np.linalg.norm(cross, axis=1) * 0.5
        self.planar_normals = cross / (2 * self.planar_areas[:, None])
        self.tri_normals = np.empty((0, 3))
        self.tri_areas = np.empty(0)
        self.unmeasured = 0

    def stand_directions(self):
        # Aggregate before testing the supporting plane. The CAD routine's dense
        # points-by-faces matrix would use > 1 TB for a 500k triangle STL.
        keys, groups = np.unique(
            np.round(-self.planar_normals, 6), axis=0, return_inverse=True
        )
        groups = groups.ravel()
        sums = np.bincount(groups, self.planar_areas)
        valid = np.flatnonzero(sums >= prepare.MIN_STAND_AREA_MM2)
        ranked = []
        for idx in valid[np.argsort(-sums[valid], kind="stable")]:
            up = keys[idx] / np.linalg.norm(keys[idx])
            along = self.points @ up
            offsets = self.planar_points[groups == idx] @ up
            contact = np.abs(offsets - along.min()) <= prepare.BED_TOLERANCE_MM
            area = self.planar_areas[groups == idx][contact].sum()
            if area >= prepare.MIN_STAND_AREA_MM2:
                ranked.append((-area, tuple(up)))
        return [np.array(u) for _, u in sorted(ranked)[: prepare.MAX_FACE_CANDIDATES]]


def place(part):
    surface = Surface(part)
    choice = prepare.choose_orientation(
        surface,
        LIMIT,
        reach_size=REACH,
        margin=MARGIN,
        preferred_height_mm=143.8,
        allow_diagonal=False,
    )
    # A triangle soup has no CAD solid for bed_turn's B-rep confirmation.
    # For a selected pose needing in-plane rotation, check all vertices instead.
    rotation = choice.rotation
    points = part.vertices @ rotation.T
    room = prepare.reach_room(REACH, MARGIN)
    yaw = 0.0
    if np.any(np.ptp(points, axis=0)[:2] > room[:2]):
        yaw = best_yaw(points[:, :2], room[:2])
        if yaw is not None:
            rotation = rotation_about_z(yaw) @ rotation
            points = part.vertices @ rotation.T
    if (
        not np.allclose(rotation.T @ rotation, np.eye(3), atol=1e-10)
        or abs(np.linalg.det(rotation) - 1) > 1e-10
    ):
        raise ValueError("placement is not rigid")
    size = np.ptp(points, axis=0)
    translation = np.r_[(np.asarray(REACH[:2]) - size[:2]) * 0.5, 0.0] - points.min(
        axis=0
    )
    placed = points + translation
    fits = bool(np.all(size <= np.asarray(room) + 1.0e-6))
    return placed, dict(
        up=choice.up.tolist(),
        yaw=yaw,
        rotation=rotation.tolist(),
        translation=translation.tolist(),
        fits=fits,
        as_received=choice.as_modelled,
        measures=choice.measures,
        candidates=choice.candidates,
    )
