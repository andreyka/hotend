"""The exported files read back (`readback`): what agrees, and every kind of file that does not.

Each wrong file is written by the product's own writers from a model changed on purpose, or
is a good file changed in one place, and is then held against the unchanged design.
"""

from __future__ import annotations

import hashlib
import re
import zipfile

import numpy as np
import pytest
from build123d import (
    Align,
    Axis,
    Box,
    Compound,
    Cylinder,
    Face,
    Pos,
    Rot,
    Solid,
    Sphere,
    fillet,
)

from hotend_engine import readback
from hotend_engine.export import write_3mf, write_step
from hotend_engine.parts import NamedPart, load_parts
from hotend_engine.readback import CHECK_ID, holes, judge, read_back

FLOOR = (Align.CENTER, Align.CENTER, Align.MIN)


def part(name, shape, color="#4c78a8"):
    solids = shape.solids()
    return NamedPart(name, solids[0] if len(solids) == 1 else Compound(list(solids)), color)


def plate(hole_at=(15, 5), hole=3.4, size=(60, 40, 10)):
    shape = Box(*size, align=FLOOR)
    shape -= Pos(*hole_at, 0) * Cylinder(hole / 2, size[2], align=FLOOR)
    shape -= Pos(-15, 5, 6) * Cylinder(3, size[2], align=FLOOR)
    return part("plate", shape)


def lid():
    return part("lid", Pos(0, 0, 30) * Box(30, 20, 3, align=FLOOR), "#f58518")


@pytest.fixture
def design():
    return [plate(), lid()]


def files(folder, parts):
    step, mesh = folder / "a.step", folder / "a.3mf"
    write_step(parts, step)
    write_3mf(parts, mesh)
    return step, mesh


def row(design, step, mesh):
    result = judge(design, step, mesh)
    assert (result.id, result.severity, result.part) == (CHECK_ID, "error", None)
    assert (result.status == "fail") == bool(result.data["differences"])
    return result


# --- files that match -----------------------------------------------------------------


@pytest.mark.parametrize(("key", "kind"), [("step", "step"), ("threemf", "3mf")])
def test_export_checks_selected_bytes_and_rejects_shifted_holes(tmp_path, key, kind):
    from hotend_engine.export import export_formats

    selected = [plate()]
    artifacts, _ = export_formats(selected, (kind,), tmp_path)
    row = readback.check_export(selected, tmp_path, artifacts)
    assert row.status == "pass"
    path = tmp_path / artifacts[key]
    assert row.data["sha256"] == {key: hashlib.sha256(path.read_bytes()).hexdigest()}
    export_formats([plate(hole_at=(10, 5))], (kind,), tmp_path)
    assert readback.check_export(selected, tmp_path, artifacts).status == "fail"
    path.write_bytes(b"incomplete")
    assert readback.check_export(selected, tmp_path, artifacts).status == "fail"


def test_export_with_a_silent_writer_error_offers_no_files(tmp_path, design, monkeypatch):
    from types import SimpleNamespace

    from hotend_engine import export
    from hotend_engine.parts import save_parts
    from hotend_engine.worker import run_export

    save_parts(design, tmp_path)
    monkeypatch.setattr(export, "write_step", lambda _, path: write_step([lid()], path))
    request = SimpleNamespace(formats=("step", "3mf", "stl"), parts=None)
    result = run_export(request, tmp_path, {})
    assert result["status"] == "check_error"
    assert not result["artifacts"]
    assert result["checks"][0]["status"] == "fail"
    assert "STEP" in result["checks"][0]["message"]


def test_staged_step_cannot_be_replaced_by_a_clean_reexport(tmp_path, design):
    staged = tmp_path / "staged.step"
    write_step([lid()], staged)
    bad = read_back(design, tmp_path)
    assert bad.status == "fail"
    assert bad.data["formats"] == {"step": "fail", "threemf": "pass"}
    assert "staged_step_sha256" not in bad.data
    write_step(design, staged)
    expected = hashlib.sha256(staged.read_bytes()).hexdigest()
    good = read_back(design, tmp_path)
    assert good.status == "pass"
    assert good.data["staged_step_sha256"] == expected


@pytest.mark.parametrize(("writer", "lost"), [("write_3mf", "threemf"), ("write_step", "step")])
def test_writer_error_preserves_other_file_evidence(tmp_path, design, monkeypatch, writer, lost):
    def broken(*args):
        raise RuntimeError("mesh is invalid")

    monkeypatch.setattr(readback, writer, broken)
    result = read_back(design, tmp_path)
    assert result.status == "fail" and result.data["could_not_run"] is True
    assert result.data["formats"] == {"threemf": "pass", "step": "pass", lost: "unverified"}
    assert result.data["step" if lost == "threemf" else "threemf"]
    checked = "STEP" if lost == "threemf" else "3MF"
    assert f"The {checked} matches the design." in result.message


def test_good_files_match_and_say_what_they_hold(tmp_path, design):
    result = read_back(design, tmp_path)
    assert result.status == "pass"
    assert result.message == ("The STEP and 3MF files were read back and match the design: "
                              "all 2 parts, sizes, volume and holes.")
    step, mesh = result.data["step"], result.data["threemf"]
    assert [entry["name"] for entry in step] == [entry["name"] for entry in mesh] == ["plate", "lid"]
    assert step[0]["min"] == [-30, -20, 0] and step[0]["max"] == [30, 20, 10]
    assert step[0]["size"] == mesh[0]["size"] == [60.0, 40.0, 10.0]
    assert [entry["closed"] for entry in mesh] == [True, True]
    assert [(h["diameter"], h["at"], h["length"], h["through"]) for h in step[0]["holes"]] == [
        (3.4, [15.0, 5.0, 0.0], 10.0, True),
        (6.0, [-15.0, 5.0, 0.0], 4.0, False),
    ]


def test_one_part_is_named_in_the_singular(tmp_path):
    assert ": the part, sizes" in read_back([plate()], tmp_path).message


@pytest.mark.parametrize("shape", [
    Sphere(12),
    Pos(400, -300, 20) * Sphere(40),
    Rot(20, 35, 50) * (Box(30, 20, 10) - Cylinder(4, 10)),
    Cylinder(90, 3) - Cylinder(88, 3),
    Compound([Box(10, 10, 10), Pos(30, 0, 0) * Box(10, 10, 10)]),
], ids=["ball", "far_ball", "turned", "ring", "two_solids"])
def test_curved_turned_and_far_parts_match_too(tmp_path, shape):
    result = read_back([part("thing", shape)], tmp_path)
    assert result.status == "pass", result.data["differences"]


@pytest.mark.parametrize("name", ["lidded_box", "cable_box_asked", "print_hint", "box"])
def test_the_models_of_the_suite_match(builds, tmp_path, name):
    result = read_back(load_parts(builds[name].dir), tmp_path)
    assert result.status == "pass", result.data["differences"]


# --- files that do not ----------------------------------------------------------------


def wrong(design, changed, tmp_path):
    result = row(design, *files(tmp_path, changed))
    assert result.status == "fail"
    assert result.message.startswith("The exported files do not match the design. ")
    return result.data["differences"]


def test_a_missing_part_is_named_in_both_files(tmp_path, design):
    assert wrong(design, design[:1], tmp_path) == [
        "STEP: the part 'lid' is missing", "3MF: the part 'lid' is missing"]


def test_a_part_too_many_is_said_without_its_name(tmp_path, design):
    said = wrong(design[:1], design, tmp_path)
    assert said == ["STEP: a part the design does not have is in the file",
                    "3MF: a part the design does not have is in the file"]


def test_a_moved_hole_is_found_though_size_and_volume_agree(tmp_path, design):
    said = wrong(design, [plate(hole_at=(17, 5)), lid()], tmp_path)
    assert said == [
        "STEP: 'plate' is missing a 3.40 mm through hole centered at (15.00, 5.00, 5.00) mm",
        "STEP: 'plate' has an unexpected 3.40 mm through hole centered at (17.00, 5.00, 5.00) mm",
        "3MF: 'plate' differs from the design's print mesh",
    ]


def test_a_moved_hole_only_in_the_viewing_mesh_is_found(tmp_path, design):
    step, mesh = files(tmp_path, design)
    write_3mf([plate(hole_at=(17, 5)), lid()], mesh)
    result = row(design, step, mesh)
    assert result.data["differences"] == ["3MF: 'plate' differs from the design's print mesh"]
    assert result.data["threemf"][0]["closed"] is True


@pytest.mark.parametrize("changed", ["step", "3mf", "both"])
def test_equal_volume_shifted_slot_is_found_in_each_file(tmp_path, changed):
    def slotted(x):
        return [part("plate", Box(60, 40, 10) - Pos(x, 0, 0) * Box(12, 7, 14))]

    left, right = slotted(-10), slotted(10)
    step, mesh = files(tmp_path, left)
    expected = []
    if changed in ("step", "both"):
        write_step(right, step)
        expected.append("STEP: 'plate' has material in different places than the design")
    if changed in ("3mf", "both"):
        write_3mf(right, mesh)
        expected.append("3MF: 'plate' differs from the design's print mesh")
    assert row(left, step, mesh).data["differences"] == expected


@pytest.mark.parametrize("extra_in_file", [False, True])
def test_even_a_one_sided_step_difference_below_the_volume_tolerance_is_found(
        tmp_path, extra_in_file):
    full = Box(20, 20, 10)
    # A small square recess changes neither the outer box nor the round holes.
    recessed = full - Pos(3, 2, 5) * Box(0.1, 0.1, 0.2)
    assert 0 < full.volume - recessed.volume < 0.01
    design, saved = (recessed, full) if extra_in_file else (full, recessed)
    path = tmp_path / "a.step"
    write_step([part("plate", saved)], path)
    report = readback.check_step([part("plate", design)], path)
    assert report["differences"] == [
        "STEP: 'plate' has material in different places than the design"]


def test_matching_step_cuts_share_one_non_destructive_intersection(tmp_path, monkeypatch):
    from OCP import BOPAlgo

    intersections, cuts = [], []

    class Intersections(BOPAlgo.BOPAlgo_PaveFiller):
        def Perform(self):
            assert self.NonDestructive()
            intersections.append(self)
            super().Perform()

    class Cut(BOPAlgo.BOPAlgo_BOP):
        def PerformWithFiller(self, filler):
            cuts.append((self.Operation(), filler))
            super().PerformWithFiller(filler)

    monkeypatch.setattr(BOPAlgo, "BOPAlgo_PaveFiller", Intersections)
    monkeypatch.setattr(BOPAlgo, "BOPAlgo_BOP", Cut)
    result = read_back([plate()], tmp_path)
    assert result.status == "pass"
    (shared,) = intersections
    assert cuts == [(BOPAlgo.BOPAlgo_CUT, shared), (BOPAlgo.BOPAlgo_CUT21, shared)]


@pytest.mark.parametrize("failure", ["intersection", "reverse_cut", "null", "shell", "solid"])
def test_failed_or_invalid_step_boolean_leaves_the_file_unverified(tmp_path, monkeypatch, failure):
    from OCP import BOPAlgo
    from OCP.BRep import BRep_Builder
    from OCP.TopoDS import TopoDS_Shape, TopoDS_Shell, TopoDS_Solid

    class Intersections(BOPAlgo.BOPAlgo_PaveFiller):
        def HasErrors(self):
            return failure == "intersection" or super().HasErrors()

    class Cut(BOPAlgo.BOPAlgo_BOP):
        def HasErrors(self):
            if failure == "reverse_cut" and self.Operation() == BOPAlgo.BOPAlgo_CUT21:
                return True
            return super().HasErrors()

        def Shape(self):
            if failure == "null":
                return TopoDS_Shape()
            if failure in ("shell", "solid"):
                builder, shell = BRep_Builder(), TopoDS_Shell()
                builder.MakeShell(shell)
                if failure == "shell":
                    return shell
                solid = TopoDS_Solid()
                builder.MakeSolid(solid)
                builder.Add(solid, shell)
                return solid
            return super().Shape()

    monkeypatch.setattr(BOPAlgo, "BOPAlgo_PaveFiller", Intersections)
    monkeypatch.setattr(BOPAlgo, "BOPAlgo_BOP", Cut)
    result = read_back([plate()], tmp_path)
    assert result.status == "fail"
    assert result.data["could_not_run"] is True
    assert result.data["formats"] == {"step": "unverified", "threemf": "pass"}
    assert result.data["differences"] == ["STEP: geometry could not be checked"]


def test_a_proven_step_difference_does_not_depend_on_the_other_cut(tmp_path, monkeypatch):
    from OCP import BOPAlgo

    class Cut(BOPAlgo.BOPAlgo_BOP):
        def PerformWithFiller(self, filler):
            assert self.Operation() == BOPAlgo.BOPAlgo_CUT
            super().PerformWithFiller(filler)

    monkeypatch.setattr(BOPAlgo, "BOPAlgo_BOP", Cut)
    design = [part("plate", Box(20, 20, 10))]
    changed = [part("plate", Box(20, 20, 10) - Pos(3, 2, 5) * Box(0.1, 0.1, 0.2))]
    step, mesh = files(tmp_path, design)
    write_step(changed, step)
    result = row(design, step, mesh)
    assert result.data["formats"] == {"step": "fail", "threemf": "pass"}


def test_blind_and_through_bores_cannot_trade_places(tmp_path):
    def drilled(x):
        plate = Box(20, 20, 10) - Pos(x, 0, 0) * Cylinder(2, 10)
        return [part("plate", plate - Pos(-x, 0, 3) * Cylinder(2, 4)
                     - Pos(-x, 0, -3) * Cylinder(2, 4))]

    left, right = drilled(-5), drilled(5)
    assert read_back(left, tmp_path).status == "pass"
    said = wrong(left, right, tmp_path)
    assert "STEP: 'plate' is missing a 4.00 mm through hole centered at (-5.00, 0.00, 0.00) mm" in said
    assert len(set(said)) == len(said)
    assert "3MF: 'plate' differs from the design's print mesh" in said


@pytest.mark.parametrize(("method", "file"), [
    ("_has_extra_material", "STEP"), ("_clear_bore", "STEP"), ("print_mesh", "3MF"),
])
def test_an_incomplete_geometric_comparison_cannot_pass(tmp_path, design, monkeypatch,
                                                       method, file):
    def unavailable(*args):
        raise RuntimeError("kernel could not finish")

    step, mesh = files(tmp_path, design)
    monkeypatch.setattr(readback, method, unavailable)
    result = row(design, step, mesh)
    assert result.status == "fail"
    assert result.data["differences"] == [f"{file}: geometry could not be checked"]
    assert result.data["could_not_run"] is True
    assert "kernel could not finish" in result.data["exception"]
    assert "kernel could not finish" not in result.message
    assert "could not finish checking" in result.message
    assert result.data["threemf" if file == "STEP" else "step"]


def test_step_rejects_a_stray_sheet_even_if_solid_and_3mf_match(tmp_path):
    body = part("body", Box(10, 10, 10))
    step, mesh = files(tmp_path, [body])
    # A loose sheet inside the box changes neither volume nor box nor solid count.
    extra = Compound([body.shape, Face.make_rect(1, 1)])
    assert extra.is_valid
    write_step([NamedPart("body", extra, body.color)], step)
    result = row([body], step, mesh)
    assert result.data["formats"] == {"step": "fail", "threemf": "pass"}
    assert "4 open" in result.data["differences"][0]
    assert not result.data.get("could_not_run")
    delivery = readback.check_export([body], tmp_path, {"step": step.name})
    assert delivery.status == "fail" and not delivery.data["could_not_run"]
    assert "sha256" not in delivery.data


@pytest.mark.parametrize("persistent", [False, True])
def test_step_retries_missing_faces_and_withholds_unconfirmed_exports(
    tmp_path, monkeypatch, persistent
):
    from hotend_engine import export

    design = [plate()]
    step, mesh = files(tmp_path, design)
    original = export._tessellate
    attempts = []

    def incomplete(shape, chord, **options):
        if options.get("max_triangles"):
            attempts.append((chord, options["angle"]))
            if persistent or len(attempts) == 1:
                return None
        return original(shape, chord, **options)

    monkeypatch.setattr(export, "_tessellate", incomplete)
    result = row(design, step, mesh)
    assert len(set(attempts)) > 1
    if persistent:
        assert result.data["formats"] == {"step": "unverified", "threemf": "pass"}
        assert result.data["could_not_run"]
        assert "closed surface" in result.message
        delivery = readback.check_export(design, tmp_path, {"step": step.name})
        assert delivery.status == "fail" and delivery.data["could_not_run"]
        assert "sha256" not in delivery.data
    else:
        assert result.status == "pass"
        assert result.data["step"][0]["closed"] is True


def test_a_smaller_hole_is_found(tmp_path, design):
    said = wrong(design, [plate(hole=3.0), lid()], tmp_path)
    assert "STEP: 'plate' is missing a 3.40 mm through hole centered at (15.00, 5.00, 5.00) mm" in said
    assert any(line.startswith("3MF: 'plate' holds ") for line in said)


def test_another_size_is_said_with_both_sizes(tmp_path, design):
    said = wrong(design, [plate(size=(60, 40, 12)), lid()], tmp_path)
    assert "STEP: 'plate' measures 60.00 x 40.00 x 12.00 mm, the design 60.00 x 40.00 x 10.00 mm" in said
    assert "3MF: 'plate' measures 60.00 x 40.00 x 12.00 mm, the design 60.00 x 40.00 x 10.00 mm" in said


def test_a_shifted_part_is_said_as_shifted(tmp_path, design):
    shifted = part("lid", Pos(0, 0.5, 30) * Box(30, 20, 3, align=FLOOR))
    said = wrong(design, [design[0], shifted], tmp_path)
    assert said == ["STEP: 'lid' lies 0.50 mm away from where the design has it",
                    "3MF: 'lid' lies 0.50 mm away from where the design has it"]


def edited(mesh, change):
    """The 3MF with its model text changed by `change`."""
    with zipfile.ZipFile(mesh) as archive:
        entries = {name: archive.read(name) for name in archive.namelist()}
    name = next(entry for entry in entries if entry.endswith(".model"))
    before = entries[name].decode("utf-8")
    after = change(before)
    assert after != before
    entries[name] = after.encode("utf-8")
    with zipfile.ZipFile(mesh, "w", zipfile.ZIP_DEFLATED) as archive:
        for entry, content in entries.items():
            archive.writestr(entry, content)


def test_a_wrong_unit_is_named(tmp_path, design):
    step, mesh = files(tmp_path, design)
    edited(mesh, lambda text: text.replace('unit="millimeter"', 'unit="inch"'))
    said = row(design, step, mesh).data["differences"]
    assert said[0] == "3MF: the file is in the unit inch, not in millimetres"
    assert any("'plate' measures 1524.00 x" in line for line in said)


def test_an_open_surface_is_named(tmp_path, design):
    step, mesh = files(tmp_path, design)
    edited(mesh, lambda text: re.sub(r"<triangle\b[^>]*/>", "", text, count=1))
    result = row(design, step, mesh)
    assert result.data["formats"] == {"step": "pass", "threemf": "fail"}
    assert "3MF: 'plate' is not a closed surface" in result.data["differences"]


@pytest.mark.parametrize("replace", [True, False])
def test_zero_area_triangles_are_reported_even_if_the_rest_is_closed(tmp_path, design, replace):
    step, mesh = files(tmp_path, design)
    flat = '<triangle v1="0" v2="0" v3="0"/>'
    edited(mesh, lambda text: re.sub(r"<triangle\b[^>]*/>",
                                     lambda m: flat if replace else flat + m.group(),
                                     text, count=1))
    result = row(design, step, mesh)
    assert "3MF: the file contains triangles of zero area" in result.data["differences"]
    assert result.data["threemf"][0]["closed"] is (not replace)
    assert result.data["threemf"][1]["closed"] is True


def test_a_duplicate_3mf_part_cannot_hide_behind_the_same_name(tmp_path, design):
    step, mesh = files(tmp_path, design)
    edited(mesh, lambda text: re.sub(r"<item\b[^>]*/>", lambda m: m.group() * 2,
                                     text, count=1))
    assert "3MF: two parts have the same name" in row(design, step, mesh).data["differences"]


@pytest.mark.parametrize("which", ["step", "3mf"])
def test_a_file_that_is_no_model_is_a_difference_not_a_crash(tmp_path, design, which):
    step, mesh = files(tmp_path, design)
    (step if which == "step" else mesh).write_bytes(b"not a model")
    (said,) = row(design, step, mesh).data["differences"]
    assert said.startswith("STEP: " if which == "step" else "3MF: ")


def test_many_differences_are_counted_and_cut(tmp_path):
    design = [part(f"p{i}", Pos(20 * i, 0, 0) * Box(5, 5, 5)) for i in range(12)]
    result = row(design, *files(tmp_path, design[:1]))
    assert len(result.data["differences"]) == 16 and result.data["more_differences"] == 6
    assert "(21 more)" in result.message


def test_a_volume_the_kernel_gets_wrong_is_no_difference(tmp_path, design):
    """A few solids have a wrong volume in the kernel; their files are right."""
    class Wrong:
        def __init__(self, shape):
            self._shape = shape

        def __getattr__(self, name):
            return getattr(self._shape, name)

        def __deepcopy__(self, memo):
            import copy

            return copy.deepcopy(self._shape, memo)

        volume = 30000.0

    step, mesh = files(tmp_path, design)
    result = row([NamedPart("plate", Wrong(design[0].shape), "#4c78a8"), design[1]], step, mesh)
    assert result.status == "pass", result.data["differences"]


# --- holes ----------------------------------------------------------------------------


def test_a_peg_and_a_rounded_corner_are_no_holes():
    peg = Box(40, 40, 5, align=FLOOR) + Pos(0, 0, 5) * Cylinder(4, 10, align=FLOOR)
    assert holes(peg) == []
    pocket = Box(40, 40, 10) - Pos(0, 0, 5) * fillet(
        Box(20, 20, 10).edges().filter_by(Axis.Z), 4)
    assert holes(pocket) == []


def test_a_hole_cut_by_a_slot_is_one_hole():
    tube = Cylinder(10, 40) - Cylinder(5, 40) - Pos(0, 0, 0) * Cylinder(12, 4) + Pos(
        0, 0, 0) * (Cylinder(10, 4) - Cylinder(6, 4))
    (hole,) = [h for h in holes(tube) if h["diameter"] == 10.0]
    assert hole["length"] == 40.0 and hole["through"] is True


@pytest.mark.parametrize("web", [2.0, 0.02])
def test_opposing_blind_pockets_measure_separately_even_with_a_thin_web(web):
    depth = (10 - web) / 2
    offset = (10 - depth) / 2
    pocket = Cylinder(2, depth)
    shape = Box(20, 20, 10) - Pos(0, 0, offset) * pocket - Pos(0, 0, -offset) * pocket
    found = holes(Pos(100, 300, -50) * Rot(20, 35, 50) * shape)
    assert [(h["through"], h["length"]) for h in found] == [(False, depth)] * 2


def test_opposing_bores_of_the_same_depth_have_distinct_locations(tmp_path):
    def bored(z):
        return [part("plate", Box(20, 20, 10) - Pos(0, 0, z) * Cylinder(2, 4))]

    said = wrong(bored(3), bored(-3), tmp_path)
    assert "4.00 mm deep centered at (0.00, 0.00, 3.00) mm" in said[0]
    assert "4.00 mm deep centered at (0.00, 0.00, -3.00) mm" in said[1]


def test_an_open_axis_does_not_mean_the_full_diameter_is_clear():
    shape = (Box(20, 20, 10) - Pos(0, 0, 3) * Cylinder(2, 4)
             - Pos(0, 0, -3) * Cylinder(2, 4) - Cylinder(1, 10))
    assert [(h["diameter"], h["through"]) for h in holes(shape)] == [
        (2.0, True), (4.0, False), (4.0, False)]


def test_holes_do_not_depend_on_how_the_axis_points():
    up = Box(20, 20, 10) - Cylinder(2, 10)
    down = Box(20, 20, 10) - Rot(180, 0, 0) * Cylinder(2, 10)
    assert holes(up) == holes(down)
    assert np.allclose(holes(up)[0]["axis"], [0, 0, 1])


def test_a_mirrored_solid_keeps_its_hole():
    from build123d import Plane, mirror

    shape = Box(30, 20, 10) - Pos(8, 0, 0) * Cylinder(2, 10)
    (hole,) = holes(mirror(shape, about=Plane.YZ))
    assert hole["at"] == [-8.0, 0.0, 0.0] and hole["through"] is True
    assert isinstance(shape.solids()[0], Solid)


# --- through the worker ---------------------------------------------------------------


def test_the_op_reports_one_row_and_no_file(ops):
    job = ops["readback"]
    assert job.returncode == 0 and job.result["status"] == "ok"
    (check,) = job.result["checks"]
    assert check["id"] == CHECK_ID and check["status"] == "pass"
    assert [entry["name"] for entry in check["data"]["step"]] == ["box", "lid"]
    assert not job.result.get("artifacts")
