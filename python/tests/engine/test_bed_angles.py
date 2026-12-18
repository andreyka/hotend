"""Diagonal fit must survive from nominal design through exact, padded placements."""

from __future__ import annotations

import math

import numpy as np
import pytest
from build123d import Align, Box, Pos, Rot
from conftest import X2D_CONTEXT

from hotend_engine import prepare
from hotend_engine.bed_angle import best_yaw
from hotend_engine.parts import NamedPart
from hotend_engine.request import Context, Keepout
from hotend_engine.tessellate import tessellate

MAIN, AUX = Context.model_validate(X2D_CONTEXT).printer.nozzles
LOAD = Keepout(id="load", min=(55., 0.), max=(145., 8.))


def resting(shape, nozzle=MAIN, copies=1):
    """Set the chosen face down at the origin as the plate pass does."""
    part = NamedPart("rail", shape, "#4c78a8")
    mesh = tessellate([part]).meshes[part.name]
    moved, turned, translation = prepare.turned_part(part, mesh, np.eye(3))
    size = tuple(moved.shape.bounding_box().size)
    items = [prepare.Item(f"rail.{i}", part.name, i, moved.shape, turned, part.color,
                          np.eye(3), translation, size, nozzle) for i in range(1, copies + 1)]
    return items, mesh


def test_continuous_yaw_preserves_off_origin_geometry_and_both_copies():
    shape = Pos(30, -50, 62) * Rot(0, 0, 17) * Box(280, 30, 8)
    pieces, source_mesh = resting(shape, copies=2)
    original = source_mesh.vertices.copy()
    placed, refused = prepare.lay_out(pieces, 5, 2, 6, (LOAD,), prepare.CENTRE)
    assert not refused and [p.plate for p in placed] == [1, 2]
    for piece in placed:
        assert piece.spin_deg == pytest.approx(28, abs=1e-6)
        assert not piece.quarter_turn
        assert piece.shape.volume == pytest.approx(67200)
        assert tuple(piece.shape.bounding_box().min) == pytest.approx(piece.low, abs=1e-6)
        assert tuple(piece.shape.bounding_box().max) == pytest.approx(piece.high, abs=1e-6)
        assert piece.low[2] == 0 and np.subtract(piece.high, piece.low) == pytest.approx(
            [310 / math.sqrt(2), 310 / math.sqrt(2), 8])
        assert np.linalg.det(piece.rotation) == pytest.approx(1.)
        matrix = np.asarray(piece.to_json()["transform"]).reshape(3, 4)
        assert np.allclose(piece.mesh.vertices, original @ matrix[:, :3].T + matrix[:, 3])
        assert not prepare.touched_zones(piece.low, piece.high, piece.clearance, (LOAD,))
    assert np.array_equal(original, source_mesh.vertices)
    assert tuple(shape.center()) == pytest.approx((30, -50, 62))


def test_asymmetric_nozzle_has_a_sub_degree_window():
    # Every whole degree misses by at least 1.4 mm. The actual X2D auxiliary
    # bed begins at X 20.5 rather than zero.
    pieces, _ = resting(Box(330.2, 12, 6), AUX)
    (placed,), refused = prepare.lay_out(pieces, 5, 2, anchor=prepare.CENTRE)
    assert not refused and placed.spin_deg == pytest.approx(47.61103)
    assert placed.low[0] >= 22.5 and placed.high[0] <= 254
    assert placed.low[1] >= 2 and placed.high[1] <= 254
    # A fraction more length or a full millimetre of brim room no longer fits.
    assert prepare.lay_out(pieces, 5, 2, 1)[1][0]["cause"] == prepare.CLEARANCE
    too_long, _ = resting(Box(330.3, 12, 6), AUX)
    assert prepare.lay_out(too_long, 5, 2)[1][0]["cause"] == prepare.TOO_LARGE


def test_keepout_can_require_a_different_diagonal():
    # At 45 degrees the footprint is 219.2 mm deep. Only 214 mm remain behind
    # the stripe, so the planner must search a different angle.
    stripe = Keepout(id="front", min=(0., 0.), max=(256., 40.))
    pieces, _ = resting(Box(280, 30, 8))
    (placed,), refused = prepare.lay_out(pieces, 5, 2, 3, (stripe,), prepare.CENTRE)
    assert not refused and 0 < placed.spin_deg < 45
    assert placed.high[0] <= 251 and placed.low[1] > 43
    assert not prepare.touched_zones(placed.low, placed.high, 3, (stripe,))
    middle = Keepout(id="middle", min=(0., 117.), max=(256., 139.))
    placed, (refused,) = prepare.lay_out(pieces, 5, 2, 3, (middle,), prepare.CENTRE)
    assert not placed and refused["cause"] == prepare.KEEPOUT


def test_a_diagonal_keeps_the_full_support_and_brim_allowance():
    pieces, _ = resting(Box(225, 60, 20))
    (placed,), refused = prepare.lay_out(pieces, 5, 5, 20, (LOAD,), prepare.CENTRE,
                                         supports_room=14)
    assert not refused and placed.clearance == 20
    assert placed.spin_deg == 45 and not prepare.touched_zones(
        placed.low, placed.high, 20, (LOAD,))


def test_angle_search_on_an_irregular_outline_agrees_with_dense_sweep():
    rng = np.random.default_rng(742)
    for _ in range(12):
        points = rng.normal(0, (100., 45.), (16, 2))
        room = rng.uniform(150., 350., 2)
        optimum = best_yaw(points, room)
        yaw = np.deg2rad(np.r_[optimum, np.arange(0., 180., .1)])
        x = np.ptp(points @ np.array([np.cos(yaw), -np.sin(yaw)]), axis=0)
        y = np.ptp(points @ np.array([np.sin(yaw), np.cos(yaw)]), axis=0)
        spare = np.minimum(room[0] - x, room[1] - y)
        assert spare[0] >= spare.max() - 1e-6


def test_mesh_estimate_cannot_clear_a_solid_that_does_not_fit():
    solid = Box(320, 40, 8)
    incomplete = np.array([[0, 0, 0], [280, 0, 0], [0, 30, 8], [280, 30, 8]])
    assert prepare.bed_turn((320, 40, 8), (252, 252, 260), solid, incomplete) is None


def test_verified_height_prefers_a_lower_pose_without_faking_nozzle_dimensions():
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    cup = Box(90, 90, 170, align=bottom) - Pos(0, 0, 2) * Box(86, 86, 170, align=bottom)
    part = NamedPart("cup", cup, "#4c78a8")
    geo = prepare.PartGeometry(part, tessellate([part]).meshes["cup"])

    def choose(height, **args):
        return prepare.choose_orientation(geo, 45, reach_size=MAIN.reach.size,
                                          preferred_height_mm=height, **args)

    assert choose(None).measures["height"] == pytest.approx(170)
    lower = choose(143.8)
    assert lower.measures["height"] == pytest.approx(90) and lower.modelled_fits_reach
    # No choice within the preferred height. Leave the downstream blocker intact.
    assert choose(60).measures["height"] == pytest.approx(170)
    for pinned in (False, True):
        explicit = choose(143.8, preferred=(0, 0, 1), preferred_by="the request", pinned=pinned)
        assert explicit.measures["height"] == pytest.approx(170)

        advice, = [c for c in explicit.candidates if c["recommended"]]
        assert advice["height"] == pytest.approx(90)
        drawn = next(c for c in explicit.candidates if c["source"] == "as_modelled")
        assert drawn["above_preferred_height"] and drawn["fits_reach"]
    hint = choose(143.8, preferred=(0, 0, 1), preferred_by="the model")
    assert hint.measures["height"] == pytest.approx(90)
    assert "143.8 mm" in hint.overridden
    assert not any(c["recommended"] for c in choose(60).candidates)
    blocked = prepare.choose_orientation(geo, 45, reach_size=(10., 10., 10.))
    assert not any(c["recommended"] for c in blocked.candidates)


def test_worker_checks_orients_and_plates_the_same_lower_pose(tmp_path):
    from conftest import ASKED_CHECKS, build_request, ok, prepare_job, run_worker

    request = build_request(checks=ASKED_CHECKS, orient={})
    request["context"]["printer"]["preferred_height_mm"] = 143.8
    folder = prepare_job(tmp_path / "build", request)
    (folder / "model.py").write_text("""from build123d import Box, Pos
PARAMS = {}
def build(p, ctx):
    return {"cup": Box(90,90,170) - Pos(0,0,2) * Box(86,86,170)}
""")
    job = run_worker(folder)
    choice, = ok(job)["orientations"]
    assert choice["measures"]["height"] == pytest.approx(90)
    for name in ("fits_build_volume", "bed_contact", "overhangs"):
        assert job.check(name, "cup")["data"]["orientation"]["up"] == choice["up"]
    # A standalone inspection does not request the orient stage.
    request.pop("orient")
    recheck = prepare_job(tmp_path / "recheck", request)
    (recheck / "model.py").write_text((folder / "model.py").read_text())
    assert run_worker(recheck).check("fits_build_volume", "cup")["data"]["orientation"]["up"] == choice["up"]
    plate_request = {"protocol": 0, "op": "prepare", "context": request["context"],
                     "views": [], "threemf": False}
    prepared = ok(run_worker(prepare_job(tmp_path / "plate", plate_request, copy_from=folder)))
    assert prepared["orientations"][0]["up"] == choice["up"]
    assert prepared["plates"][0]["items"][0]["bbox"]["max"][2] == pytest.approx(90)
