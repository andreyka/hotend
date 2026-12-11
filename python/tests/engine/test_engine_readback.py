"""The exported files read back (`readback`): what agrees, and every kind of file that does not.

Each wrong file is written by the product's own writers from a model changed on purpose, or
is a good file changed in one place, and is then held against the unchanged design.
"""

from __future__ import annotations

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
    Pos,
    Rot,
    Solid,
    Sphere,
    fillet,
)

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


def test_good_files_match_and_say_what_they_hold(tmp_path, design):
    result = read_back(design, tmp_path)
    assert result.status == "pass"
    assert result.message == ("The STEP and 3MF files were read back and match the design: "
                              "all 2 parts, sizes, volume and holes.")
    step, mesh = result.data["step"], result.data["threemf"]
    assert [entry["name"] for entry in step] == [entry["name"] for entry in mesh] == ["plate", "lid"]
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
    assert said == ["STEP: 'plate' has no 3.40 mm hole where the design has one",
                    "STEP: 'plate' has a 3.40 mm hole the design does not have"]


def test_a_smaller_hole_is_found(tmp_path, design):
    said = wrong(design, [plate(hole=3.0), lid()], tmp_path)
    assert "STEP: 'plate' has no 3.40 mm hole where the design has one" in said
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
    said = row(design, step, mesh).data["differences"]
    assert "3MF: 'plate' is not a closed surface" in said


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
