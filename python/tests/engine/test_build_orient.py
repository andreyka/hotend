"""The print verdict: a build runs the orient stage of print preparation on its own tessellation
(`BuildRequest.orient`), and answers it exactly as a `prepare` request of stage `orient`."""

from __future__ import annotations

import copy

import pytest
from conftest import ASKED_CHECKS, X2D_CONTEXT, build_request, ok, prepare_job, run_all

CABLE_BOX_OUTPUTS = {"step": True, "brep": True, "mesh": True, "views": [], "threemf": True}


@pytest.fixture(scope="module")
def orient_jobs(tmp_path_factory, builds):
    root = tmp_path_factory.mktemp("build-orient")
    builds_with_orient = {
        # Copies and fit faces.
        "cable_box": ("cable_box.py", {"checks": ASKED_CHECKS, "outputs": CABLE_BOX_OUTPUTS,
                                       "orient": {"copies": {"lid": 3}}}),
        # The orientation the model prefers.
        "print_hint": ("print_hint.py", {"checks": ASKED_CHECKS, "orient": {}}),
        # The orientation the request asks for, before the model's.
        "print_hint_asked": ("print_hint.py", {
            "checks": ASKED_CHECKS, "orient": {"orientations": {"tray": {"up": "+x"}}}}),
        "unknown_part": ("cable_box.py", {"checks": ASKED_CHECKS,
                                          "orient": {"copies": {"nothing": 2}}}),
        "no_printer": ("cable_box.py", {
            "checks": ASKED_CHECKS, "orient": {},
            "context": {"material": copy.deepcopy(X2D_CONTEXT["material"])}}),
    }
    specs = {
        f"build_{name}": (prepare_job(root / f"build_{name}", build_request(**overrides), model),
                          False)
        for name, (model, overrides) in builds_with_orient.items()
    }
    prepares = {
        "cable_box": (builds["cable_box_asked"].dir, {"copies": {"lid": 3}}),
        "print_hint": (builds["print_hint"].dir, {}),
        "print_hint_asked": (builds["print_hint"].dir,
                             {"orientations": {"tray": {"up": "+x"}}}),
    }
    for name, (built, extra) in prepares.items():
        request = {"protocol": 0, "op": "prepare", "stage": "orient", "views": [],
                   "context": copy.deepcopy(X2D_CONTEXT), **extra}
        specs[f"prepare_{name}"] = (prepare_job(root / f"prepare_{name}", request,
                                                copy_from=built), False)
    return run_all(specs)


# print_hint's dome asks to stand on its round side: its build fails a check on purpose.
STATUS = {"build_cable_box": "ok", "prepare_cable_box": "ok",
          "build_print_hint": "check_error", "prepare_print_hint": "ok",
          "build_print_hint_asked": "check_error", "prepare_print_hint_asked": "ok"}


def answered(orient_jobs, name: str) -> dict:
    job = orient_jobs[name]
    assert job.returncode == 0, job.stderr
    assert job.result["status"] == STATUS[name], job.result["error"]
    return job.result


@pytest.mark.parametrize("name", ["cable_box", "print_hint", "print_hint_asked"])
def test_a_build_answers_its_orient_stage_as_prepare_does(orient_jobs, name):
    result = answered(orient_jobs, f"build_{name}")
    prepared = answered(orient_jobs, f"prepare_{name}")
    assert result["stage"] == "orient"
    assert result["orientations"] == prepared["orientations"]
    assert result["facts"] == prepared["facts"]
    assert result["timings"]["orient_s"] >= 0
    # Nothing is laid out: a build has no plate fields at all.
    assert not {"plates", "unplaced"} & set(result)


def test_the_asked_orientation_is_the_one_used(orient_jobs):
    model = {e["part"]: e
             for e in answered(orient_jobs, "build_print_hint")["orientations"]}
    asked = {e["part"]: e
             for e in answered(orient_jobs, "build_print_hint_asked")["orientations"]}
    assert [model[part]["preferred_by"] for part in ("post", "dome", "tray")] == [
        "the model", "the model", None]
    assert [asked[part]["preferred_by"] for part in ("post", "dome", "tray")] == [
        "the model", "the model", "the request"]
    assert asked["tray"]["up"] == [1.0, 0.0, 0.0]


def test_copies_are_pieces_of_the_facts(orient_jobs):
    result = ok(orient_jobs["build_cable_box"])
    box, lid = result["orientations"]
    assert (box["copies"], lid["copies"]) == (1, 3)
    assert result["facts"]["pieces"] == [box["facts"]] + [lid["facts"]] * 3


@pytest.mark.parametrize(("name", "why"), [
    ("unknown_part", "orient.copies names unknown part(s) nothing"),
    ("no_printer", "context.printer with its nozzles is needed to lay out a plate"),
])
def test_an_orient_stage_that_cannot_run_leaves_the_build_standing(orient_jobs, name, why):
    result = ok(orient_jobs[f"build_{name}"])
    assert not {"stage", "orientations", "facts"} & set(result)
    judged = [w for w in result["warnings"] if w.startswith("The parts were not judged")]
    assert judged == [f"The parts were not judged for printing: {why}."]
    assert result["timings"]["orient_s"] >= 0


def test_a_build_without_the_orient_stage_answers_as_before(builds):
    result = ok(builds["cable_box_asked"])
    assert not {"stage", "orientations", "facts"} & set(result)
    assert "orient_s" not in result["timings"]


def test_orientation_reuses_only_this_builds_wall_measurements(monkeypatch):
    """A build has already cast wall rays. Separate preparation still casts its own."""
    from importlib import import_module
    from types import SimpleNamespace

    from build123d import Box

    from hotend_engine.checks.base import CheckEnv, CheckResult
    from hotend_engine.parts import NamedPart
    from hotend_engine.print_jobs import build_orient
    from hotend_engine.request import BuildOrient, CheckOptions, Context
    from hotend_engine.tessellate import tessellate

    parts = [NamedPart("thin", Box(9, 7, 1), "#4c78a8"),
             NamedPart("thick", Box(9, 7, 4), "#4c78a8")]
    mesh = tessellate(parts)
    context = Context.model_validate(X2D_CONTEXT)
    args = (BuildOrient(orientations={"thin": {"up": "+x"}}), context, parts, mesh,
            SimpleNamespace(fit=None), SimpleNamespace(print_hints=None))
    reference = build_orient(*args)
    wall = import_module("hotend_engine.checks.min_wall")
    measure = wall.min_wall
    env = CheckEnv(parts, None, CheckOptions(min_wall=2.0), mesh)
    measured = [measure(env, part) for part in parts]
    assert [row.status for row in measured] == ["fail", "pass"]
    calls = []

    def counted(env, part):
        calls.append(part.name)
        return measure(env, part)

    monkeypatch.setattr(wall, "min_wall", counted)
    assert build_orient(*args, checks=measured) == reference
    assert calls == []

    # A different check with similar fields, or a skipped check, supplies no measurement.
    unrelated = CheckResult("contract", "pass", "error", "", "thin", {"thinnest": 7.0})
    skipped = CheckResult("min_wall", "skipped", "error", "", "thin", {"thinnest": 8.0})
    assert build_orient(*args, checks=[unrelated, skipped, measured[1]]) == reference
    assert calls == ["thin"]
    calls.clear()
    assert build_orient(*args) == reference
    assert calls == ["thin", "thick"]


def test_wall_reuse_obeys_the_same_preparation_mesh_budget():
    from types import SimpleNamespace

    from hotend_engine.printfacts import MAX_WALL_TRIANGLES, _thinnest_wall

    small = SimpleNamespace(triangles=range(MAX_WALL_TRIANGLES))
    large = SimpleNamespace(triangles=range(MAX_WALL_TRIANGLES + 1))
    assert _thinnest_wall(None, small, 0.0) == 0.0
    assert _thinnest_wall(None, large, 2.0) is None
    assert _thinnest_wall(None, None, 2.0) is None


def test_overhangs_measure_curved_faces_from_one_normal_pass(monkeypatch):
    import math

    from build123d import Sphere

    from hotend_engine.checks.orientation import judge_overhangs
    from hotend_engine.parts import NamedPart
    from hotend_engine.tessellate import tessellate

    part = NamedPart("shell", Sphere(10) - Sphere(8), "#4c78a8")
    mesh = tessellate([part]).meshes[part.name]
    normals, areas = mesh.triangle_normals_and_areas()
    down = normals[:, 2] < -math.sin(math.radians(45)) - 1e-6
    expected = {i: float(areas[(mesh.triangle_face == i) & down].sum())
                for i in range(len(part.shape.faces()))}
    assert len(expected) == 2 and min(expected.values()) > 0
    calls = []

    def counted():
        calls.append(True)
        return normals, areas

    monkeypatch.setattr(mesh, "triangle_normals_and_areas", counted)
    result = judge_overhangs(None, part, mesh)
    assert calls == [True]
    assert {face["face"]: face["area"] for face in result.data["faces"]} == {
        i: round(value, 4) for i, value in expected.items()
    }
