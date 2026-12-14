"""Joints made without a feature card: faces of two parts that face each other closely and
belong to no declared fit are warned about by `fit_pairs` (`data.kind` = `undeclared`), when
the request asks (`checks.undeclared_joints`)."""

from __future__ import annotations

import math

import numpy as np
import pytest
from build123d import Align, Box, Cylinder, Pos
from fit_helpers import check_env, resolver

from hotend_engine.checks.fit_pairs import fit_pairs
from hotend_engine.checks.undeclared import (
    CONTACT_MM,
    CURVED_CONTACT_MM,
    FACING_COS,
    MIN_AREA_MM2,
    REACH_MM,
    _ray_hits,
    _samples,
)
from hotend_fit import cards

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)


def undeclared(shapes: dict, r=None, **options) -> list:
    options.setdefault("undeclared_joints", True)
    results = fit_pairs(check_env(shapes, r or resolver(), **options))
    return [result for result in results if result.data.get("kind") == "undeclared"]


def lipped(gap: float, lip: float = 4.0):
    """An open box and a lid whose lip goes into the opening with `gap` on every side."""
    box = Box(60, 40, 30, align=BOTTOM) - Pos(0, 0, 2) * Box(56, 36, 30, align=BOTTOM)
    lid = Pos(0, 0, 30) * Box(60, 40, 2, align=BOTTOM) + Pos(0, 0, 30 - lip) * Box(
        56 - 2 * gap, 36 - 2 * gap, lip, align=BOTTOM)
    return {"box": box, "lid": lid}


def test_a_lip_drawn_by_hand_with_a_typed_gap_is_warned_about():
    (found,) = undeclared(lipped(0.3))
    assert found.id == "fit_pairs" and found.status == "warn" and found.part is None
    assert found.data["parts"] == ["box", "lid"] and found.data["reach"] == REACH_MM
    assert found.data["gap"] == pytest.approx(0.3, abs=0.005)
    assert found.data["gap_min"] == pytest.approx(0.3, abs=0.005)
    # The four sides of the lip, 4 mm deep, sampled at 0.5 mm.
    around = 2 * (55.4 + 35.4) * 4.0
    assert found.data["area"] == pytest.approx(around, rel=0.1)
    assert len(found.data["faces"]) == 4
    assert all(not face["contact"] for face in found.data["faces"])
    assert found.message.startswith(
        "'box' and 'lid' face each other about 0.30 mm apart over about ")
    assert "cannot verify this joint" in found.message
    assert "typed gap" not in found.message and "does not follow" not in found.message
    assert "build the joint with a feature card" in found.message
    # A warning, not a failure: the build still stands.
    assert found.severity == "error" and found.status != "fail"


def test_it_is_only_looked_for_when_the_request_asks():
    results = fit_pairs(check_env(lipped(0.3), resolver()))
    assert [result.status for result in results] == ["skipped"]
    assert results[0].message == "Skipped: no declared fits."
    assert undeclared(lipped(0.3), undeclared_joints=False) == []


def test_a_gap_wider_than_the_reach_or_a_small_patch_is_not_a_joint():
    assert undeclared(lipped(REACH_MM + 0.2)) == []
    # A 2 x 2 mm stub next to a wall: 4 mm2 face each other, under the minimum.
    wall = Box(20, 2, 20, align=BOTTOM)
    stub = Pos(0, 2.3, 5) * Box(2, 2, 2, align=BOTTOM)
    assert 2 * 2 < MIN_AREA_MM2
    assert undeclared({"wall": wall, "stub": stub}) == []
    # The same wall with a plate beside it at the same distance is one.
    plate = Pos(0, 2.3, 0) * Box(20, 2, 20, align=BOTTOM)
    (found,) = undeclared({"wall": wall, "plate": plate})
    assert found.data["area"] == pytest.approx(400.0, rel=0.05)


def test_a_lid_that_only_rests_on_the_rim_is_not_a_joint():
    box = Box(60, 40, 30, align=BOTTOM) - Pos(0, 0, 2) * Box(56, 36, 30, align=BOTTOM)
    lid = Pos(0, 0, 30) * Box(60, 40, 2, align=BOTTOM)
    assert undeclared({"box": box, "lid": lid}) == []
    # Nor are parts drawn apart from each other.
    assert undeclared({"box": box, "lid": Pos(100, 0, 0) * lid}) == []


def test_a_tongue_drawn_exactly_as_wide_as_its_slot_is_reported_as_touching():
    base = Box(40, 20, 10, align=BOTTOM) - Pos(0, 0, 5) * Box(10, 20, 5, align=BOTTOM)
    tongue = Pos(0, 0, 5) * Box(10, 20, 12, align=BOTTOM)
    (found,) = undeclared({"base": base, "tongue": tongue})
    assert found.data["gap_max"] == 0.0 and "face each other touching over" in found.message
    assert any(face["contact"] for face in found.data["faces"])


def test_a_pin_in_a_hole_made_by_hand_is_found_on_curved_faces():
    base = Box(30, 30, 10, align=BOTTOM) - Pos(0, 0, 4) * Cylinder(3.2, 6, align=BOTTOM)
    cover = Pos(0, 0, 10) * Box(30, 30, 3, align=BOTTOM) + Pos(0, 0, 4.5) * Cylinder(
        3.0, 5.5, align=BOTTOM)
    (found,) = undeclared({"base": base, "cover": cover})
    # Curved faces are compared on facets: the gap is right within the mesh's deviation.
    assert found.data["gap"] == pytest.approx(0.2, abs=0.1)
    # The wall of the hole around the pin, and its floor 0.5 mm under the pin's end.
    assert found.data["area"] == pytest.approx(
        2 * math.pi * 3.2 * 5.5 + math.pi * 3.0**2, rel=0.05)


def test_a_joint_made_by_a_feature_card_is_not_reported_but_one_beside_it_is():
    r = resolver()
    card = cards.peg_hole(diameter=6.0, length=6.0, fit="slide", ctx=r)
    base = card.apply_a(Box(40, 30, 10, align=BOTTOM), at=Pos(0, 0, 10))
    cover = card.apply_b(Pos(0, 0, 10) * Box(40, 30, 3, align=BOTTOM), at=Pos(0, 0, 10))
    shapes = {"base": base, "cover": cover}
    results = fit_pairs(check_env(shapes, r, undeclared_joints=True))
    # The card's own pairs are measured as before; nothing else is said.
    assert {result.data["kind"] for result in results} == {"pair", "joint", "robustness"}
    assert not [result for result in results if result.status == "fail"]

    # A second pin, typed by hand 14 mm to the side of the card's peg.
    r2 = resolver()
    card2 = cards.peg_hole(diameter=6.0, length=6.0, fit="slide", ctx=r2)
    by_hand = {
        "base": card2.apply_a(Box(40, 30, 10, align=BOTTOM), at=Pos(0, 0, 10))
        - Pos(14, 0, 4) * Cylinder(2.25, 6, align=BOTTOM),
        "cover": card2.apply_b(Pos(0, 0, 10) * Box(40, 30, 3, align=BOTTOM), at=Pos(0, 0, 10))
        + Pos(14, 0, 4.5) * Cylinder(2.0, 5.5, align=BOTTOM),
    }
    (found,) = undeclared(by_hand, r2)
    assert found.data["gap"] == pytest.approx(0.25, abs=0.1)
    # Only the hand-made pin: the card's peg and hole (about 150 mm2 more) are left out.
    assert found.data["area"] == pytest.approx(
        2 * math.pi * 2.25 * 5.5 + math.pi * 2.0**2, rel=0.05)


def test_without_a_mesh_it_says_that_it_did_not_look():
    (found,) = undeclared(lipped(0.3), mesh=False)
    assert found.status == "skipped" and found.data["parts"] == ["box", "lid"]
    assert "could not be looked for" in found.message

# Independent oracle for the accelerated ray and triangle traversal. Solve
# origin + t * direction = a + u * (b-a) + v * (c-a) for every candidate,
# without a bounding box, spatial subdivision or cross-product ray test.
def _exhaustive_hits(origins, directions, triangles, normals, start):
    best = np.full(len(origins), np.inf)
    for (a, b, c), normal in zip(triangles, normals, strict=True):
        indices = np.flatnonzero(directions @ normal <= FACING_COS)
        if not len(indices):
            continue
        matrix = np.empty((len(indices), 3, 3))
        matrix[:, :, 0], matrix[:, :, 1], matrix[:, :, 2] = b - a, c - a, -directions[indices]
        u, v, t = np.linalg.solve(matrix, (origins[indices] - a)[..., None])[..., 0].T
        inside = (u >= -1e-9) & (v >= -1e-9) & (u + v <= 1 + 1e-9)
        valid = inside & (start <= t) & (t <= REACH_MM)
        best[indices[valid]] = np.minimum(best[indices[valid]], t[valid])
    best[~np.isfinite(best)] = np.nan
    return best


def _check_rays(origins, directions, triangles, start):
    normals = np.cross(triangles[:, 1] - triangles[:, 0], triangles[:, 2] - triangles[:, 0])
    normals /= np.linalg.norm(normals, axis=1, keepdims=True)
    expected = _exhaustive_hits(origins, directions, triangles, normals, start)
    actual = _ray_hits(origins, directions, triangles, normals, start)
    np.testing.assert_allclose(actual, expected, atol=1e-12, rtol=1e-12, equal_nan=True)
    return actual


def test_dense_overlapping_layers_find_the_nearest_facing_triangle_across_splits():
    # Tilted sheets with a back-facing foreground and holes in the middle
    # sheet. Many rays can hit both sheets, others miss the mesh entirely.
    tile = np.array([[[0, 0, 0], [0, 1, 0], [1, 0, 0]],
                     [[1, 1, 0], [1, 0, 0], [0, 1, 0]]], dtype=float)
    sheet = np.concatenate([tile + [x, y, 0] for x in range(12) for y in range(12)])
    sheet[:, :, 2] = 0.007 * sheet[:, :, 0] + 0.003 * sheet[:, :, 1]
    layers = np.concatenate([sheet[:, ::-1] + [0, 0, 0.05],
                             sheet[::2] + [0, 0, 0.3], sheet + [0, 0, 0.65]])
    rng = np.random.default_rng(145)
    rng.shuffle(layers)
    origins = rng.uniform(-1, 13, (512, 3))
    origins[:, 2] = 0
    directions = rng.uniform(-0.5, 0.5, origins.shape)
    directions[:, 2] = 1
    directions /= np.linalg.norm(directions, axis=1, keepdims=True)
    hits = _check_rays(origins, directions, layers, -CURVED_CONTACT_MM)
    assert np.any(np.isnan(hits)) and np.any(hits < 0.55) and np.any(hits > 0.6)
    assert np.nanmin(hits) >= 0.3


@pytest.mark.parametrize("scale", [0.001, 1.0, 10_000.0])
def test_ray_boxes_preserve_edge_tolerance_at_different_scales(scale):
    triangle = scale * np.array([[[0, 0, 0], [0, 1, 0], [1, 0, 0]]], dtype=float)
    xy = np.array([[0, 0], [-0.5e-9, 0.25], [-1.5e-9, 0.25],
                   [0.5, 0.5 + 0.5e-9], [0.5, 0.5 + 1.5e-9]]) * scale
    origins = np.column_stack((xy, np.full(len(xy), -0.25)))
    hits = _check_rays(origins, np.tile([0., 0., 1.], (len(xy), 1)), triangle, -CONTACT_MM)
    np.testing.assert_allclose(hits, [0.25, 0.25, np.nan, 0.25, np.nan], equal_nan=True)


@pytest.mark.parametrize("touch", [CONTACT_MM, CURVED_CONTACT_MM])
def test_ray_segment_includes_backward_contact_and_forward_reach_endpoints(touch):
    triangle = np.array([[[0, 0, 0], [0, 1, 0], [1, 0, 0]]], dtype=float)
    distances = [-touch - 1e-7, -touch, -touch / 2, 0, REACH_MM, REACH_MM + 1e-7]
    origins = np.array([[0.2, 0.2, -t] for t in distances])
    directions = np.tile([0., 0., 1.], (len(origins), 1))
    hits = _check_rays(origins, directions, triangle, -touch)
    np.testing.assert_allclose(hits, [np.nan, -touch, -touch / 2, 0, REACH_MM, np.nan],
                               equal_nan=True)


def test_grouped_subdivisions_preserve_each_clipped_triangle_and_its_area():
    # Different grid sizes, with two non-adjacent triangles sharing a grid.
    sizes = (2.0, 0.3, 2.0, 1.0)
    triangles = np.array([[[0, 0, i], [s, 0, i], [0, s, i]] for i, s in enumerate(sizes)])
    low, high = np.array([0, 0, 0]), np.array([1.1, 1.3, 3])
    points, owners, weights = _samples(triangles, low, high, 0.5)
    for i, s in enumerate(sizes):
        n = math.ceil(math.sqrt(2) * s / 0.5)
        expected = []
        for x in range(n):
            for y in range(n - x):
                for offset in (1 / 3, 2 / 3):
                    if x + y + 2 * offset > n:
                        continue
                    point = ((x + offset) * s / n, (y + offset) * s / n, i)
                    if np.all(point <= high):
                        expected.append(point)
        np.testing.assert_allclose(sorted(map(tuple, points[owners == i])), sorted(expected))
        np.testing.assert_allclose(weights[owners == i], 0.5 * (s / n) ** 2)
