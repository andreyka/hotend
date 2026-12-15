"""Rigid paths are remeasured on the worker's solids, with no external services."""

from __future__ import annotations

import json
import math
from fractions import Fraction

import pytest
from build123d import Box, Cylinder, Pos, Rot, Solid, Wire
from conftest import X2D_CONTEXT, build_request, prepare_job, run_worker
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv, has_blocking_failure, run_checks
from hotend_engine.checks import motion as motion_check
from hotend_engine.checks.translation import _interior_peak
from hotend_engine.context import BuildContext
from hotend_engine.errors import ModelError
from hotend_engine.model import check_declared_parts, load_model
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_motion
from hotend_fit.sampler import ERROR_CHECKS, _Runner

SLIDE = {"part": "tab", "translate": [20, 0, 0]}
TURN = {"part": "tab", "rotate": {"origin": [3, 0, 0], "axis": [0, 0, 2], "degrees": 180}}
MODEL = """
from build123d import Box, Pos
PARAMS = {"offset": {"default": 0, "min": 0, "max": 12, "provenance": "style"}}
MOTION = {"paths": [{"id": "slide", "steps": 2, "moves": [
    {"part": "tab", "translate": [20, 0, 0]}]}]}
def build(p, ctx):
    return {"tab": Pos(-10, 0, 0) * Box(3, 3, 3), "post": Pos(0, p.offset, 0) * Box(3, 3, 3)}
"""


def path(*moves, steps=2, name="slide"):
    return {"id": name, "steps": steps, "moves": list(moves)}


def check(shapes, *paths):
    parts = [NamedPart(name, shape, "#aa22cc") for name, shape in shapes.items()]
    env = CheckEnv(parts, BuildContext(None, None, None), CheckOptions(only=("motion",)),
                   motion=parse_motion({"paths": paths}) if paths else None)
    return run_checks(env)


def test_worker_uses_the_literal_and_real_solids_for_a_static_clear_midpoint_collision(tmp_path):
    job_dir = prepare_job(tmp_path / "job", build_request())
    # Runtime changes to script data cannot redirect the worker's independent check.
    model = MODEL.replace("    return", '    MOTION["paths"].clear()\n    return')
    (job_dir / "model.py").write_text(model)
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    assert job.result["status"] == "check_error", job.result
    assert job.check("parts_do_not_intersect")["status"] == "pass"
    row = job.check("motion")
    assert row["status"] == "fail" and row["severity"] == "error"
    hit = row["data"]["collision"]
    assert set(hit["parts"]) == {"tab", "post"}
    assert hit["fraction"] == 0.5 and hit["volume_mm3"] == pytest.approx(27)


def test_parameter_sampler_rechecks_the_path_at_each_setting(tmp_path):
    source = tmp_path / "model.py"
    source.write_text(MODEL)
    assert "motion" in ERROR_CHECKS
    runner = _Runner(source, X2D_CONTEXT, 2.0, 0.8, ERROR_CHECKS)
    assert "motion" in runner.run({"offset": 0}, "default").failed
    assert runner.run({"offset": 8}, "sweep").ok


def test_a_hinge_sweeps_around_its_own_origin_without_moving_the_model():
    tab = Pos(11, 0, 0) * Box(2, 2, 2)
    post = Pos(3, 8, 0) * Box(2, 2, 2)
    hit, clear = check({"tab": tab, "post": post}, path(TURN, steps=4, name="open"),
                       path(SLIDE))
    assert hit.status == "fail" and hit.data["collision"]["step"] == 2
    assert hit.data["collision"]["volume_mm3"] == pytest.approx(8)
    assert clear.status == "pass"
    assert tuple(tab.center()) == pytest.approx((11, 0, 0))


def test_turn_then_translate_in_world_coordinates_and_include_endpoint():
    move = {"part": "tab", "translate": [5, 0, 0],
            "rotate": {"origin": [0, 0, 0], "axis": [0, 0, 1], "degrees": -90}}
    hit, = check({"tab": Pos(10, 0, 0) * Box(2, 2, 2),
                  "post": Pos(5, -10, 0) * Box(2, 2, 2)}, path(move))
    assert hit.status == "fail"
    assert hit.data["collision"]["fraction"] == 1


def test_two_moving_parts_against_one_another_and_a_third_fixed_part():
    scene = {"tab": Pos(-10, 0, 0) * Box(2, 2, 2), "mate": Pos(10, 0, 0) * Box(2, 2, 2),
             "post": Pos(0, 15, 0) * Box(2, 2, 2)}
    cross = path(SLIDE, {"part": "mate", "translate": [-20, 0, 0]})
    same = path(SLIDE, {"part": "mate", "translate": [20, 0, 0]}, name="together")
    hit, clear = check(scene, cross, same)
    assert has_blocking_failure([hit])
    assert hit.data["collision"]["parts"] == ["tab", "mate"]
    assert hit.data["collision"]["fraction"] == 0.5
    assert clear.status == "pass" and clear.data["pairs_checked"] == 9
    assert clear.data["scope"] == "continuous_translation" and clear.data["continuous"] is True
    assert clear.data["bounds_pairs"] == 3 and clear.data["sampled_only_pairs"] == 0
    assert "throughout" in clear.message
    json.dumps(clear.to_json(), allow_nan=False)


def test_a_pin_inside_a_tube_clears_despite_overlapping_bounds():
    scene = {"pin": Pos(0, 0, -3) * Cylinder(2, 3),
             "sleeve": Cylinder(5, 12) - Cylinder(3, 14)}
    row, = check(scene, path({"part": "pin", "translate": [0, 0, 6]}))
    assert row.status == "pass" and row.data["solid_intersections"] == 3
    assert not row.data["continuous"] and row.data["sampled_only_pairs"] == 1
    assert "between samples" in row.message


def test_touch_is_allowed_but_an_initial_overlap_is_not():
    for x, status in [(2, "pass"), (1, "fail")]:
        row, = check({"tab": Pos(x, 0, 0) * Box(2, 2, 2), "post": Box(2, 2, 2)}, path(SLIDE))
        assert row.status == status
        if status == "fail":
            assert row.data["collision"]["fraction"] == 0


def test_continuous_slide_catches_a_thin_obstacle_between_samples():
    scene = {"tab": Box(1, 1, 1), "post": Pos(5, 0, 0) * Box(1, 1, 1)}
    coarse, dense = check(scene, path(SLIDE), path(SLIDE, steps=4, name="dense"))
    # The coarse grid still misses this obstacle. Continuous translation
    # now replays the interior collision without requiring denser sampling.
    for row in (coarse, dense):
        assert row.status == "fail" and row.data["continuous"] is True
        assert row.data["collision"]["fraction"] == 0.25
        assert row.data["collision"]["volume_mm3"] == pytest.approx(1)
    assert coarse.data["collision"]["step"] is None
    assert coarse.data["collision"]["method"] == "box_sweep"
    assert dense.data["collision"]["step"] == 1
    assert dense.data["collision"]["method"] == "sample"


@pytest.mark.parametrize("bad", [
    {}, {"paths": []}, {"paths": [path()]}, {"paths": [path(SLIDE), path(SLIDE)]},
    {"paths": [path(SLIDE, SLIDE)]}, {"paths": [path(SLIDE, steps=3)]},
    {"paths": [path(SLIDE, steps=66)]}, {"paths": [path(TURN, steps=2)]},
    {"paths": [path({"part": "tab", "translate": [0, 0, 0]})]},
    {"paths": [path({**SLIDE, "ignore": ["post"]})]},
    {"paths": [path({**SLIDE, "translate": [0, False, 1]})]},
    {"paths": [path({**SLIDE, "translate": [math.inf, 0, 1]})]},
    {"paths": [path({**SLIDE, "translate": [0, 1]})]},
    {"paths": [path({"part": "tab", "rotate": {**TURN["rotate"], "axis": [0, 0, 0]}},
                    steps=8)]},
])
def test_reject_malformed_unbounded_or_ambiguous_motion(bad):
    with pytest.raises(ValidationError):
        parse_motion(bad)


def test_read_without_execution_and_reject_omitted_part(tmp_path):
    source = tmp_path / "model.py"
    source.write_text("raise Exception('never execute')\n" + MODEL)
    model = load_model(source)
    with pytest.raises(ModelError, match="tab"):
        check_declared_parts(model, ["post"])
    for bad in ["dict(paths=[])", "{'paths': [], 'paths': []}"]:
        source.write_text("PARAMS = {}\nMOTION = " + bad + "\ndef build(p, ctx): pass")
        with pytest.raises(ModelError) as caught:
            load_model(source)
        assert caught.value.type == "MotionError"


def test_missing_comparison_or_over_budget_fails_before_geometry(monkeypatch):
    def unexpected(*args):
        raise AssertionError("should have rejected this before transforming")

    monkeypatch.setattr(motion_check, "_pose", unexpected)
    assert check({"tab": Box(1, 1, 1)}) == []
    lone, = check({"tab": Box(1, 1, 1)}, path(SLIDE))
    assert has_blocking_failure([lone]) and "two distinct" in lone.message
    scene = {"tab": Box(1, 1, 1), **{f"p{i}": Box(1, 1, 1) for i in range(8)}}
    monkeypatch.setattr(motion_check, "combinations", unexpected)
    row, = check(scene, path(SLIDE, steps=64))
    assert has_blocking_failure([row]) and "520 pair tests" in row.message
    row, = check(scene, path(SLIDE, steps=32), path(TURN, steps=32, name="open"))
    assert has_blocking_failure([row]) and "528 pair tests" in row.message


@pytest.mark.parametrize("volume", [math.nan, math.inf, -1, 0, None])
def test_bad_or_failed_boolean_holds_back_the_build(monkeypatch, volume):
    from types import SimpleNamespace

    def broken(*args, **kwargs):
        if volume is None:
            raise RuntimeError("unfinished operation")
        return [SimpleNamespace(volume=volume)]

    monkeypatch.setattr(motion_check, "boolean_solids", broken)
    row, = check({"tab": Box(1, 1, 1), "post": Box(1, 1, 1)}, path(SLIDE))
    assert has_blocking_failure([row]) and row.data["could_not_run"] is True


def test_worker_replays_an_off_grid_collision_on_reloaded_solids(tmp_path):
    request = build_request()
    request["checks"]["only"] = ["motion", "parts_do_not_intersect"]
    job_dir = prepare_job(tmp_path / "job", request)
    model = MODEL.replace("Box(3, 3, 3)", "Box(0.05, 2, 2)").replace(
        "Pos(0, p.offset, 0)", "Pos(-4.87655, p.offset, 0)")
    (job_dir / "model.py").write_text(model)
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    assert job.result["status"] == "check_error", job.result
    assert job.check("parts_do_not_intersect")["status"] == "pass"
    row = job.check("motion")
    assert row["status"] == "fail" and row["data"]["continuous"]
    hit = row["data"]["collision"]
    assert hit["step"] is None and hit["method"] == "box_sweep"
    assert float(hit["fraction_decimal"]) == pytest.approx(5.12345 / 20, abs=1e-12)
    assert hit["volume_mm3"] == pytest.approx(0.2)


def test_synchronous_relative_translation_is_replayed_in_the_world_frame():
    scene = {"tab": Box(1, 1, 1), "mate": Pos(10, 0, 0) * Box(1, 1, 1)}
    row, = check(scene, path({"part": "tab", "translate": [20, 8, -4]},
                             {"part": "mate", "translate": [-20, 8, -4]}))
    assert row.status == "fail" and row.data["continuous"]
    assert row.data["collision"]["fraction"] == 0.25
    assert row.data["collision"]["volume_mm3"] == pytest.approx(1)
    assert row.data["poses_checked"] == 1 and row.data["pairs_checked"] == 2
    assert row.data["solid_intersections"] == 1
    assert tuple(scene["mate"].center()) == pytest.approx((10, 0, 0))


@pytest.mark.parametrize(("z", "fraction", "volume"), [(0, 1 / 8, 0.25), (4, 1 / 12, 4 / 27)])
def test_diagonal_collision_can_peak_strictly_between_all_face_events(z, fraction, volume):
    # In 0 < u = 4t < 1, volume is u(1-u) or u(1-u)^2. It vanishes at
    # both ends of this interval and at every scheduled sample.
    scene = {"tab": Box(1, 1, 1), "post": Pos(1, 0, 0) * Box(1, 1, 1)}
    row, = check(scene, path({"part": "tab", "translate": [4, 4, z]}))
    assert row.status == "fail" and row.data["box_pairs"] == 1
    assert row.data["collision"]["fraction"] == pytest.approx(fraction)
    assert row.data["collision"]["volume_mm3"] == pytest.approx(volume)


@pytest.mark.parametrize(("height", "status"), [(0.003, "pass"), (0.004, "pass"),
                                                 (0.005, "fail")])
def test_continuous_volume_uses_the_existing_strict_threshold(height, status):
    scene = {"tab": Box(1, 1, height), "post": Pos(1, 0, 0) * Box(1, 1, height)}
    row, = check(scene, path({"part": "tab", "translate": [4, 4, 0]}))
    assert row.status == status and row.data["continuous"]
    assert row.data["overlap_tolerance_mm3"] == 0.001


def test_the_cubic_tangent_at_the_limit_is_clear():
    # Test the exact comparison on both orientations of the same cubic.
    a = tuple(map(Fraction, (0, 1, 1)))
    b = tuple(map(Fraction, (1, 0, 0)))
    for start, end, t in [(a, b, 1 / 3), (b, a, 2 / 3)]:
        limit = Fraction(4, 27)
        assert _interior_peak(start, end, limit) is None
        assert _interior_peak(start, end, limit + Fraction(1, 10**25)) is None
        peak = _interior_peak(start, end, limit - Fraction(1, 10**25))
        assert float(peak) == pytest.approx(t)


def test_sliding_face_contact_is_clear_along_the_whole_path():
    scene = {"tab": Box(1, 1, 1), "post": Pos(5, 1, 0) * Box(1, 1, 1)}
    row, = check(scene, path(SLIDE))
    assert row.status == "pass" and row.data["box_pairs"] == 1
    assert row.data["continuous"] and row.data["poses_checked"] == 3


def test_separation_in_time_proves_clearance_for_non_box_shapes():
    # The swept spatial envelope contains the post, but at x=2 the moving
    # pin has y=2 and at y=8 it has x=8.
    scene = {"tab": Cylinder(0.3, 2), "post": Pos(2, 8, 0) * Cylinder(0.3, 2)}
    row, = check(scene, path({"part": "tab", "translate": [10, 10, 0]}))
    assert row.status == "pass" and row.data["continuous"]
    assert row.data["bounds_pairs"] == 1 and row.data["box_pairs"] == 0


def test_unsupported_shapes_do_not_become_boxes_or_silently_claim_full_coverage():
    skew = Solid.make_loft([Wire.make_rect(1, 1), Pos(0.2, 0, 1) * Wire.make_rect(1, 1)],
                           ruled=True)
    for tool in (Cylinder(0.5, 1), Rot(0, 0, 12) * Box(1, 1, 1), skew,
                 Box(1, 1, 1) - Cylinder(0.05, 2)):
        scene = {"tab": tool, "post": Pos(5, 0, 0) * Box(1, 1, 1)}
        coarse, dense = check(scene, path(SLIDE), path(SLIDE, steps=4, name="dense"))
        assert coarse.status == "pass" and coarse.data["continuous"] is False
        assert coarse.data["sampled_only_pairs"] == 1 and coarse.data["box_pairs"] == 0
        assert "between samples" in coarse.message
        assert dense.status == "fail" and dense.data["collision"]["method"] == "sample"


def test_rotation_does_not_hide_a_separate_continuous_box_collision():
    scene = {"tab": Box(1, 1, 1), "post": Pos(5, 0, 0) * Box(1, 1, 1),
             "wheel": Pos(0, 50, 0) * Cylinder(1, 1)}
    spin = {"part": "wheel", "rotate": {
        "axis": [0, 0, 1], "origin": [0, 50, 0], "degrees": 90}}
    row, = check(scene, path(SLIDE, spin))
    assert row.status == "fail" and row.data["continuous"] is False
    assert row.data["continuous_pairs"] == 1 and row.data["sampled_only_pairs"] == 2
    assert row.data["collision"]["method"] == "box_sweep"


def test_an_analytic_hit_that_cannot_be_replayed_is_inconclusive(monkeypatch):
    monkeypatch.setattr(motion_check, "boolean_solids", lambda *_args, **_kwargs: [])
    row, = check({"tab": Box(1, 1, 1), "post": Pos(5, 0, 0) * Box(1, 1, 1)}, path(SLIDE))
    assert has_blocking_failure([row]) and row.data["could_not_run"] is True
    assert "collision" not in row.data
