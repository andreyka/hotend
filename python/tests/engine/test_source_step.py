"""A model edits native geometry in place in the original STEP frame."""

from __future__ import annotations

import math

import pytest
from build123d import (
    Box,
    Compound,
    Cylinder,
    Edge,
    Pos,
    Rectangle,
    Solid,
    Unit,
    Vertex,
    export_step,
    import_step,
)
from conftest import X2D_CONTEXT, build_request, prepare_job, run_all
from landlock_exec import landlock_abi

from hotend_engine.checks.preservation import compare_parts
from hotend_engine.context import BuildContext
from hotend_engine.errors import ModelError
from hotend_engine.parts import NamedPart
from hotend_engine.readback import holes
from hotend_engine.reference_io import MAX_STEP_BYTES
from hotend_engine.source_step import load_source_step

# Widen one hole. The smaller bore and the original, offset coordinate frame must survive.
EDIT = """
from build123d import Cylinder, Pos
PARAMS = {"diameter": {"default": 6, "min": 5, "max": 8, "unit": "mm",
                       "label": "Bore diameter", "provenance": "measured"}}
def build(p, ctx):
    part = ctx.source_step()
    part.move(Pos(100, 0, 0))
    return {"plate": ctx.source_step() - Pos(28, -5, 4) * Cylinder(p.diameter / 2, 12)}
"""

# Untrusted code controls its job directory after the host has supplied the source.
# Even a top-level replacement must not affect a build, a rebuild or a sweep.
REPLACE = """
from pathlib import Path
from build123d import Box, export_step
if not Path("replaced").exists():
    assert not Path("source.step").exists(), "original bytes available to untrusted code"
    Path("replaced").touch()
export_step(Box(1, 1, 1), "source.step")
"""


def plate():
    blank = Pos(20, -5, 4) * Box(36, 24, 8)
    return blank - Pos(28, -5, 4) * Cylinder(2, 12) - Pos(13, -3, 4) * Cylinder(1.5, 12)


def test_native_assembly_preserves_placements_and_independent_solids(tmp_path):
    part = Pos(30, 12, 9) * Box(3, 4, 5)
    assembly = Compound(children=[part, Pos(-44, 0, 2) * Cylinder(2, 14)])
    assembly.label = "Assembly with descriptive metadata"
    export_step(assembly, tmp_path / "source.step")
    ctx = BuildContext(None, None, None, _source_brep=load_source_step(tmp_path))
    (tmp_path / "source.step").unlink()
    shape = ctx.source_step()
    assert isinstance(shape, Compound)
    assert len(shape.solids()) == 2
    assert tuple(shape.bounding_box().min) == pytest.approx((-46, -2, -5))
    assert tuple(shape.bounding_box().max) == pytest.approx((31.5, 14, 11.5))
    assert shape.volume == pytest.approx(60 + 56 * math.pi)
    shape.move(Pos(100, 0, 0))
    assert ctx.source_step().bounding_box().min.X == pytest.approx(-46)


@pytest.mark.parametrize("unsupported", [
    Pos(11, 0, 2) * Rectangle(4, 2),
    Edge.make_line((0, 0, 0), (9, 0, 1)),
    Vertex(11, 12, 13),
], ids=["sheet", "curve", "point"])
def test_solid_and_independent_geometry_cannot_lose_the_extra_shape(tmp_path, unsupported):
    export_step(Compound([Box(3, 4, 5), unsupported]), tmp_path / "source.step")
    with pytest.raises(ModelError, match="only closed solids"):
        load_source_step(tmp_path)


def test_partial_root_transfer_refused_even_when_a_valid_solid_is_available(tmp_path, monkeypatch):
    from OCP import STEPControl

    class PartialReader(STEPControl.STEPControl_Reader):
        def NbRootsForTransfer(self):
            return super().NbRootsForTransfer() + 1

    export_step(Box(3, 4, 5), tmp_path / "source.step")
    monkeypatch.setattr(STEPControl, "STEPControl_Reader", PartialReader)
    with pytest.raises(ModelError, match="every root"):
        load_source_step(tmp_path)


def test_inch_input_is_converted_to_millimetres_with_its_original_offset(tmp_path):
    export_step(Pos(2, 0, 0) * Box(1, 2, 3), tmp_path / "source.step", unit=Unit.IN)
    ctx = BuildContext(None, None, None, _source_brep=load_source_step(tmp_path))
    shape = ctx.source_step()
    assert isinstance(shape, Solid)
    assert tuple(shape.bounding_box().size) == pytest.approx((25.4, 50.8, 76.2))
    assert shape.center().X == pytest.approx(50.8)


def test_source_step_takes_no_path_and_exposes_no_files_by_default(tmp_path):
    assert load_source_step(tmp_path) is None
    ctx = BuildContext(None, None, None)
    with pytest.raises(ValueError, match="no starting STEP"):
        ctx.source_step()
    with pytest.raises(TypeError):
        ctx.source_step("elsewhere.step")


@pytest.mark.parametrize("case", ["link", "broken_link", "hardlink", "directory", "empty",
                                  "oversize", "malformed", "out_of_bounds"])
def test_refuse_unusable_source(tmp_path, case):
    path = tmp_path / "source.step"
    other = tmp_path / "unrelated.step"
    if case in ("link", "hardlink"):
        export_step(Box(2, 3, 4), other)
    if case in ("link", "broken_link"):
        path.symlink_to(other)
    elif case == "hardlink":
        path.hardlink_to(other)
    elif case == "directory":
        path.mkdir()
    elif case == "empty":
        path.touch()
    elif case == "oversize":
        with path.open("wb") as f:
            f.truncate(MAX_STEP_BYTES + 1)
    elif case == "malformed":
        path.write_text("not a STEP solid")
    elif case == "out_of_bounds":
        export_step(Pos(200_000, 0, 0) * Box(5, 5, 5), path)
    with pytest.raises(ModelError, match="starting STEP"):
        load_source_step(tmp_path)


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("native-edit")
    confined = landlock_abi() > 0
    tasks = {}
    for name in ("edit", "missing", "sweep", "invalid"):
        request = build_request(checks={"enabled": True, "verify_determinism": True})
        if name == "sweep":
            request = {"protocol": 0, "op": "sweep", "model_path": "model.py", "params": {},
                       "settings": [{"diameter": 5}, {"diameter": 8}],
                       "context": X2D_CONTEXT, "limits": {"wall_seconds": 240}}
        directory = prepare_job(root / name, request)
        if name == "invalid":
            (directory / "source.step").write_bytes(b"bad input")
        elif name != "missing":
            export_step(plate(), directory / "source.step")
        (directory / "model.py").write_text(REPLACE + EDIT)
        tasks[name] = directory, confined
    return run_all(tasks)


def test_native_edit_survives_rebuild_export_and_fresh_measure_and_view(jobs, tmp_path):
    job = jobs["edit"]
    assert job.returncode == 0, job.stderr
    assert job.result["status"] == "ok", job.result.get("error")
    assert "determinism_s" in job.result["timings"]
    shape = import_step(job.dir / "model.step")
    assert isinstance(shape.solids()[0], Solid)
    assert [hole["diameter"] for hole in holes(shape)] == pytest.approx([3, 6])
    assert shape.volume == pytest.approx(plate().volume - 8 * math.pi * (3**2 - 2**2))
    assert tuple(shape.bounding_box().min) == pytest.approx((2, -17, 0))
    assert tuple(shape.bounding_box().max) == pytest.approx((38, 7, 8))
    # A misplaced hole can match every size and the total removed volume.
    # Require zero extra and zero missing material against the intended edit.
    expected = plate() - Pos(28, -5, 4) * Cylinder(3, 12)
    result, = compare_parts({"plate": NamedPart("plate", expected, "#000000")},
                            [NamedPart("plate", shape, "#000000")])
    assert result.status == "pass", result.data

    # Both follow-up operations work solely from the worker's persisted B-rep.
    followup = {
        "measure": {"queries": [{"kind": "volume", "part": "plate"}]},
        "views": {"views": ["top"], "size": [320, 240]},
    }
    results = run_all({
        op: (prepare_job(tmp_path / op, {"protocol": 0, "op": op, **args}, copy_from=job.dir),
             landlock_abi() > 0)
        for op, args in followup.items()
    })
    assert results["measure"].result["results"][0]["volume"] == pytest.approx(shape.volume)
    assert (results["views"].dir / "views/top.png").is_file()


def test_model_cannot_supply_its_own_source(jobs):
    assert jobs["missing"].result["status"] == "model_error"
    assert "no starting STEP" in jobs["missing"].result["error"]["message"]
    assert jobs["invalid"].result["status"] == "model_error"
    assert jobs["invalid"].result["error"]["type"] == "SourceStepError"


def test_sweep_uses_original_step_for_every_setting(jobs):
    job = jobs["sweep"]
    assert job.returncode == 0, job.stderr
    assert job.result["status"] == "ok", job.result
    first, second = job.result["sweep"]["samples"]
    assert first["status"] == second["status"] == "ok"
    for row in [first, second]:
        assert row["parts"]["plate"] == pytest.approx([36, 24, 8])
    assert first["geometry_sha256"] != second["geometry_sha256"]
