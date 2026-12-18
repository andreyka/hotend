"""An opt-in print project can partition a STEP without changing its geometry."""

from __future__ import annotations

from itertools import pairwise

import pytest
from build123d import Box, Compound, Cylinder, Pos, export_step
from conftest import X2D_CONTEXT, build_request, prepare_job, run_all, run_worker
from landlock_exec import landlock_abi

from hotend_engine.checks import CheckEnv
from hotend_engine.checks.build_volume import fits_build_volume
from hotend_engine.checks.preservation import compare_parts
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart, load_parts
from hotend_engine.request import CheckOptions, Context
from hotend_engine.source_step import load_source_step
from hotend_engine.subdivision import _cut, _verify
from hotend_engine.tessellate import tessellate

SCRIPT = """PARAMS = {}
def build(p, ctx):
    return ctx.split_for_print()
"""


def context(tmp_path, shape, settings=X2D_CONTEXT):
    export_step(shape, tmp_path / "source.step")
    data = Context.model_validate(settings)
    return BuildContext(data.printer, data.material, None, _source_brep=load_source_step(tmp_path))


@pytest.mark.parametrize("shape, axis, count", [
    # 255 mm fits flat on a diagonal, even with the edge margin.
    (Box(510, 40, 8), 0, 2),
    # A diagonal also works for the narrow edge of a large panel.
    (Box(510, 254, 10), 0, 2),
    (Pos(42, -51, 8) * Box(10, 620, 30), 1, 2),
    (Cylinder(8, 650), 2, 3),
])
def test_fewest_equal_slabs_preserve_the_source_frame(tmp_path, shape, axis, count):
    ctx = context(tmp_path, shape)
    original = ctx.source_step()
    pieces = ctx.split_for_print()
    assert list(pieces) == [f"piece_{i:02}" for i in range(1, count + 1)]
    low, high = original.bounding_box().min, original.bounding_box().max
    for i, piece in enumerate(pieces.values()):
        assert piece.is_valid and len(piece.solids()) == 1
        assert tuple(piece.bounding_box().min)[axis] == pytest.approx(
            tuple(low)[axis] + i * tuple(high - low)[axis] / count)
    for left, right in pairwise(pieces.values()):
        face, = set(left.faces()).intersection(right.faces())
        assert face.area > 0
    pieces["piece_01"].move(Pos(60, 0, 0))
    assert tuple(ctx.source_step().bounding_box().min) == pytest.approx(tuple(low))


def test_main_nozzle_fit_keeps_an_auxiliary_warning(tmp_path):
    ctx = context(tmp_path, Box(518, 110, 110))
    parts = [NamedPart(name, shape, "#444444") for name, shape in ctx.split_for_print().items()]
    assert len(parts) == 2
    env = CheckEnv(parts, ctx, CheckOptions(orientation="prepared"), tessellate(parts))
    for part in parts:
        row = fits_build_volume(env, part)
        assert row.status == "warn" and row.severity == "error"
        assert row.data["margin"] == 2
        assert {n["nozzle_id"]: n["fits"] for n in row.data["nozzles"]} == {1: True, 0: False}


def test_active_nozzle_changes_the_partition_without_scaling(tmp_path):
    small = {"printer": {"id": "mini", "nozzles": [{"id": 0, "diameter": 0.4, "reach": {
        "x": [10, 110], "y": [0, 90], "z": [0, 80],
    }}]}}
    shape = Box(295, 20, 10)
    pieces = context(tmp_path, shape, small).split_for_print()
    assert len(pieces) == 3  # The 98.33 mm pieces fit diagonally across 96 x 86 mm.
    assert sum(p.volume for p in pieces.values()) == pytest.approx(shape.volume)


@pytest.mark.parametrize("shape, reason", [
    (Box(259, 20, 20), "already fits"),
    (Compound([Box(350, 20, 10), Pos(0, 60, 0) * Box(20, 20, 20)]), "one closed STEP solid"),
    (Box(350, 350, 10), "single-axis"),
    (Box(3000, 10, 10), "single-axis"),
    (Box(390, 2, 0.2), "too little contact"),
    # Two distinct contacts on a frame, then disconnected rails for more cuts.
    (Box(390, 40, 10) - Box(385, 20, 20), "disconnected"),
])
def test_unsuitable_cuts_are_refused(tmp_path, shape, reason):
    with pytest.raises(ValueError, match=reason):
        context(tmp_path, shape).split_for_print()


def test_requires_source_and_printer_reach(tmp_path):
    with pytest.raises(ValueError, match="no starting STEP"):
        BuildContext(None, None, None).split_for_print()
    with pytest.raises(ValueError, match="main nozzle reach"):
        context(tmp_path, Box(400, 10, 20), {}).split_for_print()


def test_same_volume_and_bounds_do_not_prove_reassembly():
    blank = Box(350, 30, 8)
    original = blank - Pos(-80, 0, 0) * Cylinder(3, 12)
    altered = blank - Pos(80, 0, 0) * Cylinder(3, 12)
    bounds = [-175, 0, 175]
    pieces = _cut(altered.solids()[0], 0, bounds)
    assert sum(p.volume for p in pieces) == pytest.approx(original.volume)
    with pytest.raises(ValueError, match="reassembly"):
        _verify(NamedPart("source", original, "#ffffff"), pieces, 0, bounds, 0.4)


def test_worker_rebuild_checks_and_exports_the_derived_set(tmp_path):
    request = build_request(checks={"enabled": True, "orientation": "prepared",
                                    "verify_determinism": True})
    folder = prepare_job(tmp_path / "derived", request)
    blank = Pos(50, 12, 4) * Box(350, 40, 8)
    original = blank - Pos(-80, 12, 4) * Cylinder(4, 12) - Pos(160, 12, 4) * Cylinder(3, 12)
    export_step(original, folder / "source.step")
    (folder / "model.py").write_text(SCRIPT)
    confined = landlock_abi() > 0
    job = run_worker(folder, confined)
    assert job.returncode == 0 and job.result["status"] == "ok", job.result.get("error")
    assert "determinism_s" in job.result["timings"]
    for check in ("fits_build_volume", "valid_solid", "manifold", "min_wall"):
        assert [r["status"] for r in job.checks(check)] == ["pass", "pass"]
    assert job.check("parts_do_not_intersect")["status"] == "pass"
    first, second = load_parts(folder)
    joined = first.shape.fuse(second.shape)
    proof, = compare_parts({"source": NamedPart("source", original, first.color)},
                           [NamedPart("source", joined, first.color)])
    assert proof.status == "pass", proof.data
    followup = {"prepare": {"context": X2D_CONTEXT}, "export": {"formats": ["step", "3mf"]}}
    jobs = run_all({
        op: (prepare_job(tmp_path / op, {"protocol": 0, "op": op, **args}, copy_from=folder),
             confined)
        for op, args in followup.items()
    })
    assert jobs["prepare"].result["status"] == "ok" and not jobs["prepare"].result["unplaced"]
    assert jobs["export"].check("exported_files")["status"] == "pass"


def test_fixed_seams_do_not_move_when_equipment_changes(tmp_path):
    ctx = context(tmp_path, Box(400, 40, 8), {})
    pieces = ctx.split_for_print(planning_nozzle=(160.0, 160.0, 160.0, 0.4))
    assert len(pieces) == 3
    assert ctx.printer is None
    current = context(tmp_path, Box(400, 40, 8))
    assert len(current.split_for_print()) == 2
    assert len(current.split_for_print(planning_nozzle=(160.0, 160.0, 160.0, 0.4))) == 3

    # Existing copies retain the original fixed seam plan. New copies use fewer seams.
    assert len(current.split_for_print(planning_nozzle=(160., 160., 160., .4),
                                       planning_version=2)) == 2


def test_do_not_split_a_rail_that_fits_diagonally(tmp_path):
    ctx = context(tmp_path, Box(280, 30, 8))
    with pytest.raises(ValueError, match="already fits"):
        ctx.split_for_print()
    # Frozen copies made before diagonal placement must still regenerate.
    assert len(ctx.split_for_print(planning_nozzle=(256., 256., 260., .4))) == 2
    with pytest.raises(ValueError, match="already fits"):
        ctx.split_for_print(planning_nozzle=(256., 256., 260., .4), planning_version=2)
