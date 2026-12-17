"""3MF tessellation at shared CAD edges and at file precision."""

from __future__ import annotations

import numpy as np
import pytest
from build123d import Axis, Box, Compound, Pos, Sphere, chamfer, fillet
from conftest import read_3mf
from OCP.BRep import BRep_Tool

from hotend_engine import export, plate3mf
from hotend_engine.parts import NamedPart, load_parts, save_parts
from hotend_engine.readback import check_3mf
from hotend_engine.reference_io import read_reference_file


def test_same_edge_sampled_differently_on_adjoining_faces(tmp_path):
    # The tiny round forces OCCT to report different positions along a shared edge.
    # Go through the stored B-rep, as a separate export job does.
    block = Box(10, 10, 10)
    solid = fillet(block.edges().filter_by(Axis.Z)[:1], 0.0000015)
    save_parts([NamedPart("round", solid, "#112233")], tmp_path)
    (part,) = load_parts(tmp_path)
    assert part.shape.is_valid and len(part.shape.faces()) == 7
    viewer = tmp_path / "view.3mf"
    assert export.write_3mf([part], viewer) == []
    assert check_3mf([part], viewer)["differences"] == []
    assert read_3mf(viewer)["round"]["volume"] == pytest.approx(1000, abs=0.0001)

    plate = tmp_path / "plate.3mf"
    assert export.write_plate_3mf([(part.name, part.shape)], plate) == []
    mesh = read_reference_file(plate, "3mf")
    assert mesh.notes == []
    (surface,) = mesh.objects[0].geometry()
    assert plate3mf.closed_and_oriented(surface.triangles)
    assert len(surface.triangles) > 12  # the rounded edge survives
    before = plate.read_bytes()
    assert export.write_plate_3mf([(part.name, part.shape)], plate) == []
    assert plate.read_bytes() == before


@pytest.mark.parametrize("offset", [150, -150])
def test_viewing_coordinates_keep_the_chamfer_and_the_placement(tmp_path, offset):
    block = Pos(offset, offset, 0) * Box(20, 10, 10)
    solid = chamfer(block.edges().filter_by(Axis.Z)[:1], 0.000003)
    part = NamedPart("chamfer", solid, "#112233")
    vertices, triangles = export.print_mesh(solid)
    assert solid.is_valid and len(vertices) == 10
    # Two edges would collapse if sent to lib3mf in world coordinates.
    assert len(np.unique(vertices.astype(np.float32), axis=0)) == 8
    viewer = tmp_path / "view.3mf"
    assert export.write_3mf([part], viewer) == []
    assert check_3mf([part], viewer)["differences"] == []
    found = read_3mf(viewer)[part.name]
    assert found["min"] == pytest.approx([offset - 10, offset - 5, -5])
    assert found["max"] == pytest.approx([offset + 10, offset + 5, 5])
    read = read_reference_file(viewer, "3mf")
    assert read.notes == []
    (mesh,) = read.objects[0].geometry()
    assert np.array_equal(mesh.triangles, triangles)
    assert mesh.vertices == pytest.approx(vertices, abs=2e-6)


def test_unrepresentable_facets_are_never_deleted_to_make_a_file(tmp_path):
    block = Box(300, 300, 10)
    solid = chamfer(block.edges().filter_by(Axis.Z)[:1], 0.000003)
    assert solid.is_valid
    # The remaining triangles would still form a closed box if the entire chamfer
    # disappeared during vertex welding. Refuse that mesh, even as a slicer file.
    path = tmp_path / "plate.3mf"
    with pytest.raises(plate3mf.PlateFileError, match="missing"):
        export.write_plate_3mf([("part", solid)], path)
    assert not path.exists()


def test_insufficient_file_precision_cannot_leave_a_collapsed_triangle(tmp_path):
    block = Pos(150, 150, 0) * Box(20, 10, 10)
    bevel = chamfer(block.edges().filter_by(Axis.Z)[:1], 0.000003)
    # Two solids on opposite sides of the origin, so a common translation would
    # magnify errors in one to make the other more precise.
    shape = Compound([bevel, Pos(-150, -150, 0) * Box(10, 10, 10)])
    path = tmp_path / "view.3mf"
    with pytest.raises(RuntimeError, match="zero area"):
        export.write_3mf([NamedPart("part", shape, "#112233")], path)
    assert not path.exists()


def test_viewer_failure_stops_mixed_export_but_standalone_step_is_checked(tmp_path, monkeypatch):
    from hotend_engine.request import ExportRequest
    from hotend_engine.worker import run_export

    save_parts([NamedPart("plate", Box(24, 20, 6), "#112233")], tmp_path)

    def unavailable(*args):
        raise RuntimeError("private kernel details")

    monkeypatch.setattr(export, "write_3mf", unavailable)
    for formats in [("3mf",), ("step", "3mf", "stl")]:
        failed = run_export(ExportRequest(op="export", formats=formats), tmp_path, {})
        assert failed["status"] == "check_error" and failed["artifacts"] == {}
        row, = failed["checks"]
        assert row["status"] == "fail" and row["data"]["could_not_run"]
        assert "STEP alone" in row["message"] and "private kernel details" not in str(failed)
        assert "sha256" not in row["data"]
    single = run_export(ExportRequest(op="export", formats=("step",)), tmp_path, {})
    assert single["status"] == "ok" and set(single["artifacts"]) == {"step"}
    assert set(single["checks"][0]["data"]["sha256"]) == {"step"}


@pytest.mark.parametrize("persistent", [False, True])
def test_missing_face_gets_one_fresh_attempt_or_no_file(tmp_path, monkeypatch, persistent):
    shape = Box(8, 10, 12)
    triangulation = BRep_Tool.Triangulation_s
    calls = 0

    def missing(face, location):
        nonlocal calls
        calls += 1
        if persistent or calls == 1:
            return None
        return triangulation(face, location)

    monkeypatch.setattr(BRep_Tool, "Triangulation_s", missing)
    path = tmp_path / "plate.3mf"
    if persistent:
        with pytest.raises(plate3mf.PlateFileError, match="missing"):
            export.write_plate_3mf([("part", shape)], path)
        assert calls == 2
        assert not path.exists()
    else:
        assert export.write_plate_3mf([("part", shape)], path) == []
        assert calls == 1 + len(shape.faces())
        assert read_3mf(path)["part"]["volume"] == 960


def test_large_blended_body_preserves_small_rounds_and_chord_error(tmp_path, monkeypatch):
    # A metre-long rail with a small spherical boss at one end. Making the
    # rail longer must not multiply the sampling density of the boss.
    center = np.array([420., 0., 5.])
    rail = Box(1000, 20, 10) + Pos(*center) * Sphere(7)
    calls = []
    original = export._tessellate

    def record(shape, deflection, *, relative):
        calls.append((deflection, relative))
        return original(shape, deflection, relative=relative)

    monkeypatch.setattr(export, "_tessellate", record)
    vertices, triangles = export.print_mesh(rail)
    assert calls == [(export.MAX_CHORD_ERROR_MM / 2, False)]
    curved = vertices[triangles]
    curved = curved[(curved[:, :, 2] > center[2]).all(axis=1)]
    assert len(curved) > 0
    centers = curved.mean(axis=1)
    assert np.max(np.abs(np.linalg.norm(centers - center, axis=1) - 7)) <= export.MAX_CHORD_ERROR_MM
    part = NamedPart("rail", rail, "#123456")
    path = tmp_path / "rail.3mf"
    export.write_3mf([part], path)
    assert check_3mf([part], path)["differences"] == []


@pytest.mark.parametrize("scale", [1., 0.1])
def test_extruded_spline_keeps_physical_deflection_and_closed_faces(tmp_path, monkeypatch, scale):
    from build123d import Face, Line, Spline, Wire, extrude

    # A wavy handle profile, including a miniature with a stricter chord budget.
    curve = Spline((0, 0), (8, 3), (18, 1), (26, 0))
    boundary = Wire([curve, Line((26, 0), (26, -6)), Line((26, -6), (0, -6)),
                     Line((0, -6), (0, 0))])
    solid = extrude(Face(boundary), amount=10).scale(scale)
    calls = []
    original = export._tessellate

    def record(shape, deflection, *, relative):
        calls.append((deflection, relative))
        return original(shape, deflection, relative=relative)

    monkeypatch.setattr(export, "_tessellate", record)
    mesh, indices = export.print_mesh(solid)
    limit = min(export.MAX_CHORD_ERROR_MM, 26 * scale * export.LINEAR_DEFLECTION / 2)
    assert len(calls) == 1 and not calls[0][1]
    assert calls[0][0] == pytest.approx(min(limit, export.MAX_CHORD_ERROR_MM / 2))
    assert plate3mf.closed_and_oriented(indices)
    # Check the chord midpoints against the original spline in the sketch plane.
    # The spline dips below its end point. Exclude only the far straight edge.
    on_curve = mesh[(mesh[:, 1] > -5 * scale) & (np.abs(mesh[:, 2]) < 1e-6)]
    points = on_curve[np.argsort(on_curve[:, 0])]
    assert len(points) > 8
    for midpoint in (points[:-1] + points[1:]) / (2 * scale):
        assert scale * curve.distance_to(tuple(midpoint)) <= limit
    part = NamedPart("handle", solid, "#123456")
    path = tmp_path / "handle.3mf"
    export.write_3mf([part], path)
    assert check_3mf([part], path)["differences"] == []
