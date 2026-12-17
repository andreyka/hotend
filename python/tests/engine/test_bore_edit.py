"""A diameter change must preserve the rest of the part, in its native frame."""

from __future__ import annotations

import math

import pytest
from build123d import (
    Box,
    Compound,
    Cone,
    Cylinder,
    Pos,
    Rot,
    Solid,
    Sphere,
    export_step,
)
from conftest import build_request, prepare_job, run_all
from landlock_exec import landlock_abi

from hotend_engine.checks.preservation import compare_parts
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.readback import holes, read_step
from hotend_engine.source_step import load_source_step


def _same(shape, expected):
    def part(s):
        return NamedPart("block", s, "#012345")

    row, = compare_parts({"block": part(expected)}, [part(shape)])
    assert row.status == "pass", row.data


def _plate(kind, d):
    stock = Box(40, 28, 14) - Pos(-10, 3, 0) * Cylinder(3, 18)
    x, y = 6, -3
    if kind == "blind":
        # Independent recess underneath, with a 1 mm floor.
        return (stock - Pos(x, y, -6) * Cylinder(2, 4)
                - Pos(x, y, 3) * Cylinder(d / 2, 12))
    if kind == "shoulder":
        return stock - Pos(x, y, 0) * Cylinder(d / 2, 18) - Pos(x, y, 6) * Cylinder(6, 6)
    if kind == "mouth":
        return stock - Pos(x, y, 0) * Cylinder(1, 18) - Pos(x, y, 6) * Cylinder(d / 2, 6)
    return stock - Pos(x, y, 0) * Cylinder(d / 2, 18)


@pytest.mark.parametrize("kind", ["through", "blind", "shoulder", "mouth"])
@pytest.mark.parametrize("target", [3.25, 8.75])
def test_round_trip_world_coordinates_and_same_diameter_neighbor(tmp_path, kind, target):
    placement = Pos(78.01234, -41.00767, 19.12345) * Rot(23, 12, -37)
    export_step(placement * _plate(kind, 6), tmp_path / "source.step")
    ctx = BuildContext(None, None, None, _source_brep=load_source_step(tmp_path))
    solid = ctx.source_step()
    pos = placement * Pos(6, -3, 0)
    candidates = [h for h in holes(solid) if h["diameter"] == 6
                  and math.dist(tuple(pos.position), h["center"]) < 7]
    assert len(candidates) == 1
    pick, = candidates
    resized = ctx.resize_bore(
        solid, center=pick["center"], axis=[-v for v in pick["axis"]],
        diameter=pick["diameter"], new_diameter=target)
    assert isinstance(resized, Solid)
    _same(resized, placement * _plate(kind, target))
    _same(solid, ctx.source_step())


def _edit(shape, **overrides):
    selection = {"center": (0, 0, 0), "axis": (0, 0, 1), "diameter": 6, "new_diameter": 9}
    return BuildContext.resize_bore(shape, **(selection | overrides))


@pytest.mark.parametrize("selection", [
    {"diameter": 6.1}, {"center": (0, 0, 7)}, {"center": (0.1, 0, 0)},
    {"axis": (1, 0, 0)}, {"axis": (0, 0, 0)}, {"axis": (0, 1)},
    {"axis": (0, 0, math.inf)}, {"center": (0, 0, math.nan)},
    {"new_diameter": math.inf}, {"new_diameter": -1}, {"diameter": True},
    {"new_diameter": 6}, {"new_diameter": "6"},
])
def test_no_nearest_guess_or_silent_noop(selection):
    with pytest.raises(ValueError):
        _edit((Box(20, 20, 14) - Cylinder(3, 16)).solids()[0], **selection)


def test_do_not_select_an_assembly_or_a_boss():
    with pytest.raises(ValueError, match="one valid Solid"):
        _edit(Compound([Box(20, 20, 14), Pos(30, 0, 0) * Cylinder(3, 14)]))
    with pytest.raises(ValueError, match="No matching"):
        _edit(Cylinder(3, 14).solids()[0])


@pytest.mark.parametrize("case", ["edge", "cross_drill", "slot", "hidden_cavity",
                                   "interrupted", "countersink", "lost_shoulder"])
def test_protect_neighboring_geometry(case):
    part = Box(20, 20, 14) - Cylinder(3, 18)
    args = {}
    if case == "edge":
        args = {"new_diameter": 22}
    elif case == "cross_drill":
        part -= Rot(0, 90, 0) * Cylinder(1, 26)
    elif case == "slot":
        part -= Pos(5, 0, 0) * Box(12, 2, 20)
    elif case == "hidden_cavity":
        part -= Pos(4, 0, 0) * Cylinder(0.3, 3)
    elif case == "interrupted":
        part -= Cylinder(5, 2)
    elif case == "countersink":
        part -= Pos(0, 0, 6) * Cone(3, 5, 2)
        args = {"center": (0, 0, -1)}
    else:
        part -= Pos(0, 0, 6) * Cylinder(4, 2)
        args = {"center": (0, 0, -1)}
    with pytest.raises(ValueError):
        _edit(part.solids()[0], **args)


def test_reject_a_tiny_cavity_swallowed_by_the_cut():
    stock = Box(75, 75, 100) - Cylinder(15, 102) - Pos(20, 0, 0) * Sphere(0.11)
    with pytest.raises(ValueError, match="cavity"):
        _edit(stock.solids()[0], diameter=30, new_diameter=50)


def test_reject_the_middle_wall_of_a_longer_measured_span():
    stock = (Box(30, 25, 20) - Cylinder(3, 22) - Pos(0, 0, 5) * Cylinder(6, 2)
             - Pos(0, 0, -5) * Cylinder(6, 2))
    bore = holes(stock)[0]
    assert bore["length"] == 20 and bore["through"]
    with pytest.raises(ValueError, match="coaxial"):
        _edit(stock.solids()[0], center=bore["center"], axis=bore["axis"],
              diameter=bore["diameter"], new_diameter=8)


def test_sandboxed_sequential_edits_survive_export(tmp_path):
    job = prepare_job(tmp_path / "resize", build_request(
        checks={"enabled": True, "verify_determinism": True}))
    export_step(_plate("shoulder", 6), job / "source.step")
    (job / "model.py").write_text("""
PARAMS = {}
def build(p, ctx):
    first = ctx.resize_bore(ctx.source_step(), center=(6,-3,-2), axis=(0,0,1),
                            diameter=6, new_diameter=8)
    return {"block": ctx.resize_bore(first, center=(-10,3,0), axis=(0,0,-1),
                                      diameter=6, new_diameter=4)}
""")
    built = run_all({"resize": (job, landlock_abi() > 0)})["resize"]
    assert built.returncode == 0, built.stderr
    assert built.result["status"] == "ok", built.result.get("error")
    assert "determinism_s" in built.result["timings"]
    reread = read_step(job / "model.step")["block"]
    assert [h["diameter"] for h in holes(reread)] == [4, 8, 12]
    expected = (Box(40, 28, 14) - Pos(-10, 3, 0) * Cylinder(2, 18)
                - Pos(6, -3, 0) * Cylinder(4, 18) - Pos(6, -3, 6) * Cylinder(6, 6))
    _same(reread, expected)
