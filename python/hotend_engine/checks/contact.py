"""Unilateral tooth contact from actual radial sections, without a prescribed speed ratio."""

from __future__ import annotations

import math

import numpy as np


class MeshContact:
    """Minimum signed gap and derivatives with respect to both rotor angles.

    Sample A's measured outline against B's periodic polar surface. For a
    bevel pair, project points along rays from the apex onto B's measured
    section. This is a locally conical approximation, without end effects.
    """

    def __init__(self, a, b, joint_a, joint_b, apex=None):
        ca, cb = np.asarray(joint_a.origin), np.asarray(joint_b.origin)
        if apex is None:
            va, vb = cb - ca, ca - cb
            self.distance = math.dist(ca, cb)
            threshold = self.distance - float(b.radii.max())
            self.cone = None
        else:
            va, vb = cb - apex, ca - apex
            da, db = float(np.linalg.norm(vb)), float(np.linalg.norm(va))
            self.cone = da, db
            threshold = da * db / float(b.radii.max())

        # Unit vectors toward the other shaft, with a common tangent at pitch.
        va, vb = va / np.linalg.norm(va), vb / np.linalg.norm(vb)
        self.phase_a = math.atan2(a.v @ va, a.u @ va)
        self.phase_b = math.atan2(b.v @ vb, b.u @ vb)
        self.sign = math.copysign(1, np.cross(joint_a.direction, va) @ np.cross(joint_b.direction, vb))
        if threshold <= 0:
            raise ValueError("The working section reaches the other shaft")
        # Restrict each time step to the sector whose tips can enter B.
        self.a, self.b = a.radii, b.radii
        self.step_a = math.tau / len(self.a)
        self.inv_b = len(self.b) / math.tau
        half = math.ceil(math.acos(min(1, threshold / float(self.a.max()))) / self.step_a) + 2
        self.indices = np.arange(-half, half + 1)

    def gap(self, angle_a, angle_b):
        """Return radial gap in mm and the angular Jacobian in mm/radian."""
        offset = angle_a - self.phase_a
        indices = self.indices - round(offset / self.step_a)
        theta = indices * self.step_a + offset
        ra = self.a[indices % len(self.a)]
        x = ra * np.cos(theta)
        y = ra * np.sin(theta)
        # Express the moving A samples in B's local radial/tangent frame.
        if self.cone is None:
            bx, scale = self.distance - x, 1.0
        else:
            da, db = self.cone
            bx, scale = da, x / db
        by = self.sign * y
        distance = np.hypot(bx, by)
        index = (np.arctan2(by, bx) + self.phase_b - angle_b) * self.inv_b
        lo = np.floor(index).astype(np.int64)
        radius = self.b[lo % len(self.b)]
        dr = self.b[(lo + 1) % len(self.b)] - radius
        radius = radius + (index - lo) * dr
        gaps = distance - scale * radius
        k = int(gaps.argmin())
        # Differentiate one active material point. A second contact may
        # become active after the next projected impulse.
        if self.cone is None:
            X, dx, ds, s = bx[k], y[k], 0.0, 1.0
        else:
            X, dx, ds, s = da, 0.0, -y[k] / db, scale[k]
        Y, dy, d = by[k], self.sign * x[k], distance[k]
        slope = s * dr[k] * self.inv_b
        ga = (X * dx + Y * dy) / d - ds * radius[k] - slope * (X * dy - Y * dx) / (d * d)
        return float(gaps[k]), float(ga), float(slope)
