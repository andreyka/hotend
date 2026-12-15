"""Exercise the public declarations and the trusted verifier on actual solids."""

from __future__ import annotations

import ast
import inspect
from copy import deepcopy
from pathlib import Path

import pytest
from bd_warehouse.gear import SpurGear
from build123d import Box, Cylinder, Pos, Rot
from conftest import build_request, prepare_job, run_worker
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.context import BuildContext
from hotend_engine.model import load_model
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.capabilities import joint_motion
from hotend_fit.contract import parse_motion

EXAMPLE = Path(__file__).resolve().parents[3] / "docs/examples/spur_drive.py"
SPUR = {"kind": "spur", "driver": "first", "follower": "second", "teeth": [12, 24], "module_mm": 2}
SHAFT = {"kind": "shaft", "driver": "second", "follower": "third"}


def turn(x, travel=None, z=0, axis=(0, 0, 1)):
    return {"kind": "revolute", "axis": axis, "origin": [x, 0, z], "travel": travel}


def slide(travel, **extra):
    return {"kind": "prismatic", "axis": [0, 2, 0], "travel": travel, **extra}


def path(joints, *, name="run", steps=4, **rest):
    return {"id": name, "steps": steps, "mechanism": {"joints": joints, **rest}}


def check(shapes, *paths):
    parts = [NamedPart(name, shape, "#009900") for name, shape in shapes.items()]
    return run_checks(CheckEnv(parts, BuildContext(None, None, None),
                               CheckOptions(only=("motion",)), motion=parse_motion({"paths": paths})))


def test_worker_reloads_the_example_and_measures_both_gears(tmp_path):
    request = build_request()
    request["checks"].update(contract=True, require_use=True)
    job = prepare_job(tmp_path / "job", request)
    # In-model mutation must not be able to erase the verifier's links.
    source = EXAMPLE.read_text(encoding="utf-8").replace("    def gear(teeth):",
                                        '    MOTION["paths"].clear()\n    def gear(teeth):')
    (job / "model.py").write_text(source)
    built = run_worker(job)
    assert built.returncode == 0, built.stderr
    assert built.result["status"] == "ok", built.result
    row = built.check("motion")
    assert row["status"] == "pass"
    data = row["data"]
    targets = {r["data"].get("requirement") for r in built.result["checks"]
               if r["id"] == "contract" and r["data"].get("met") is True}
    assert {"input", "output"}.issubset(targets)
    assert data["poses_checked"] == 9 and not data["continuous"]
    assert data["moves"][1]["rotate"]["degrees"] == -15
    assert data["links"][0]["speed_ratio"] == -0.5
    assert min(data["links"][0]["locked_overlap_mm3"]) > 0.001
    assert {k: v["teeth"] for k, v in data["profiles"].items()} == {"pinion": 12, "wheel": 24}


@pytest.mark.parametrize(("index", "paths"), [(0, 1), (1, 2)])
def test_documented_slide_and_reverse_insertion_build(index, paths, tmp_path):
    doc = (EXAMPLE.parents[1] / "JOINTS.md").read_text(encoding="utf-8")
    snippet = doc.split("```python\n")[index + 1].split("```")[0]
    job = prepare_job(tmp_path / "job", build_request())
    (job / "model.py").write_text(snippet)
    built = run_worker(job)
    assert built.returncode == 0, built.stderr
    assert built.result["status"] == "ok", built.result
    motion = [r for r in built.result["checks"] if r["id"] == "motion"]
    assert len(motion) == paths
    assert all(r["status"] == "pass" for r in motion)


def test_agent_example_is_the_verified_train():
    doc = inspect.getdoc(joint_motion)
    assert len(doc.encode()) < 1500
    snippet = doc[doc.index("MOTION = "):].split("\n\n")[0]
    declaration = ast.literal_eval(snippet.split(" = ", 1)[1])
    assert parse_motion(declaration).paths[0].moves == load_model(EXAMPLE).motion.paths[0].moves


def test_compound_reduction_handles_reversed_axes_and_out_of_order_links():
    joints = {"fourth": turn(76, 5, z=8), "third": turn(36, z=8, axis=[0, 0, -5]),
              "second": turn(36), "first": turn(0, 30)}
    last = {**SPUR, "driver": "third", "follower": "fourth", "teeth": [10, 30]}
    motion = parse_motion({"paths": [path(joints, links=[last, SHAFT, SPUR])]})
    assert {m.part: m.rotate.degrees for m in motion.paths[0].moves} == {
        "first": 30, "second": -15, "third": 15, "fourth": 5}
    assert parse_motion(motion.model_dump(mode="json", exclude_none=True)) == motion


@pytest.mark.parametrize(("other", "msg"), [
    (turn(36, 15), "must turn"), (turn(36, -14), "must turn"),
    (turn(36, z=2), "one working plane"), (turn(37), "between axes"),
    (turn(36, axis=[1, 0, 0]), "parallel"), (slide(10), "revolute"),
])
def test_wrong_transmission_geometry_and_targets_are_rejected(other, msg):
    with pytest.raises(ValidationError, match=msg):
        parse_motion({"paths": [path({"first": turn(0, 30), "second": other}, links=[SPUR])]})


@pytest.mark.parametrize("bad", [
    path({"first": slide(1, limits=[1, 2])}),
    path({"first": slide(-1, limits=[0, 1])}),
    path({"first": slide(False)}), path({"first": turn(0, 0)}), path({"first": turn(0)}),
    path({"first": turn(0, 60), "second": turn(36)}, links=[SPUR]),
    path({"first": turn(0, 30)}, links=[SPUR]),
    path({"first": turn(0, 30), "second": turn(36)}, links=[SPUR, SPUR]),
    path({"first": turn(0, 30), "second": turn(36)},
         links=[SPUR, {**SPUR, "driver": "second", "follower": "first", "teeth": [24, 12]}]),
    path({"second": turn(0, 30), "third": turn(1)}, links=[SHAFT]),
    path({"first": slide(1)}, interfaces=[{"parts": ["b", "c"], "min_mm": 1}]),
    path({"first": slide(1)}, interfaces=[{"parts": ["first", "b"], "max_mm": -1}]),
    path({"first": slide(1)}, removal=2), path({"first": turn(0, 5)}, removal=1),
    {**path({"first": slide(3)}), "moves": [{"part": "b", "translate": [0, 0, 1]}]},
])
def test_reject_ambiguous_or_unbounded_declarations(bad):
    with pytest.raises(ValidationError):
        parse_motion({"paths": [bad]})


@pytest.mark.parametrize(("distance", "phase", "why"), [
    (36.2, 0, "overlap"), (42, 7.5, "engagement"), (36.2, 7.5, "gear 'first'"),
])
def test_wrong_phase_disconnected_teeth_and_smooth_wheel_fail(distance, phase, why):
    first = Cylinder(9, 6) if why.startswith("gear") else SpurGear(2, 12, 20, 6)
    scene = {"first": first, "second": Pos(distance, 0, 0) * Rot(Z=phase) * SpurGear(2, 24, 20, 6)}
    row, = check(scene, path({"first": turn(0, 30), "second": turn(distance)},
                             links=[{**SPUR, "offset_mm": distance - 36}]))
    assert row.status == "fail" and why in row.message, row


def test_gap_is_measured_even_when_bounds_are_always_separated():
    scene = {"drawer": Box(2, 2, 2), "rail": Pos(2.25, 5, 0) * Box(2, 2, 2)}
    run = path({"drawer": slide(10)}, interfaces=[
        {"parts": ["drawer", "rail"], "min_mm": 0.250001}])
    row, = check(scene, run)
    assert row.status == "fail" and "sample 2/4" in row.message
    assert row.data["solid_intersections"] == 0
    assert row.to_json()["data"]["mechanism"]["interfaces"][0]["min_mm"] == 0.250001
    gap = run["mechanism"]["interfaces"][0]
    gap["min_mm"] = 0.25
    passed, = check(scene, run)
    assert passed.status == "pass" and "sampled" in passed.message
    assert passed.data["interfaces"][0]["min_mm"] == pytest.approx(0.25)
    assert passed.data["moves"][0]["translate"] == [0, 10, 0]
    gap["max_mm"] = 2
    assert "at most 2" in check(scene, run)[0].message
    gap["parts"][1] = "absent"
    assert "missing" in check(scene, run)[0].message
    assert "absent" in parse_motion({"paths": [run]}).parts_named()


def test_hinge_shaft_clearance_checked_on_actual_rotating_solid():
    pin = Cylinder(2, 6)
    hinge = path({"sleeve": turn(0, 90)}, interfaces=[
        {"parts": ["pin", "sleeve"], "min_mm": 0.2, "max_mm": 0.4}])
    for radius, expected in ((2.3, "pass"), (2.1, "fail"), (3, "fail")):
        sleeve = Cylinder(5, 4) - Cylinder(radius, 10)
        row, = check({"pin": pin, "sleeve": sleeve}, hinge)
        assert row.status == expected
        assert row.data["interfaces"][0]["min_mm"] == pytest.approx(radius - 2)


def test_insertion_requires_the_right_order_and_does_not_remove_operating_obstacles():
    scene = {"base": Pos(0, -5, 0) * Box(2, 2, 2), "tray": Box(2, 2, 2),
             "cap": Pos(0, 5, 0) * Box(2, 2, 2)}
    cap = path({"cap": slide(10)}, name="unclip", removal=1)
    tray = path({"tray": slide(10)}, name="remove", removal=2)
    operate = path({"tray": slide(10)})
    a, b, c = check(scene, cap, tray, operate)
    assert a.status == b.status == "pass" and b.data["pairs_per_pose"] == 1
    assert c.status == "fail" and c.data["collision"]["parts"] == ["tray", "cap"]
    wrong = deepcopy(tray)
    wrong["mechanism"]["removal"] = 1
    assert check(scene, wrong)[0].status == "fail"
    short = path({"tray": slide(1)}, removal=1)
    assert "within the assembly" in check(scene, short)[0].message
    with pytest.raises(ValidationError, match="once per part"):
        parse_motion({"paths": [cap, path({"cap": slide(1)}, removal=2)]})
