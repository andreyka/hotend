"""Rigid paths are remeasured on the worker's solids, with no external services."""

from __future__ import annotations

import json
import math

import pytest
from build123d import Box, Cylinder, Pos
from conftest import X2D_CONTEXT, build_request, prepare_job, run_worker
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv, has_blocking_failure, run_checks
from hotend_engine.checks import motion as motion_check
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
    assert clear.data["scope"] == "sampled_rigid_motion" and clear.data["continuous"] is False
    assert "between samples" in clear.message
    json.dumps(clear.to_json(), allow_nan=False)


def test_a_pin_inside_a_tube_clears_despite_overlapping_bounds():
    scene = {"pin": Pos(0, 0, -3) * Cylinder(2, 3),
             "sleeve": Cylinder(5, 12) - Cylinder(3, 14)}
    row, = check(scene, path({"part": "pin", "translate": [0, 0, 6]}))
    assert row.status == "pass" and row.data["solid_intersections"] == 3


def test_touch_is_allowed_but_an_initial_overlap_is_not():
    for x, status in [(2, "pass"), (1, "fail")]:
        row, = check({"tab": Pos(x, 0, 0) * Box(2, 2, 2), "post": Box(2, 2, 2)}, path(SLIDE))
        assert row.status == status
        if status == "fail":
            assert row.data["collision"]["fraction"] == 0


def test_sampling_can_miss_a_thin_obstacle_and_a_denser_path_finds_it():
    scene = {"tab": Box(1, 1, 1), "post": Pos(5, 0, 0) * Box(1, 1, 1)}
    coarse, dense = check(scene, path(SLIDE), path(SLIDE, steps=4, name="dense"))
    assert coarse.status == "pass" and coarse.data["continuous"] is False
    assert dense.status == "fail" and dense.data["collision"]["fraction"] == 0.25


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
