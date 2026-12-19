"""Automatic rotation hints select an actual journal independently of part names."""

import json

import pytest
from build123d import Box, Cylinder, Pos, Rot

from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions


def _probe(shapes, behavior):
    parts = [NamedPart(name, shape, "#009900") for name, shape in shapes.items()]
    options = CheckOptions(only=("fit_pairs",), interface_intent=behavior)
    rows = run_checks(CheckEnv(parts, BuildContext(None, None, None), options))
    row, = [r for r in rows if r.data.get("kind") == "functional_probe"]
    assert row.status == "warn" and row.severity == "warning"
    assert row.data["scope"] == "inferred" and "target_sha256" not in row.data
    return row.data


def _pin(radius, flat):
    pin = Cylinder(radius, 10)
    return pin if flat is None else pin - Pos(flat + 5, 0, 0) * Box(10, 20, 12)


@pytest.mark.parametrize("axis,rotation", [("x", Rot(Y=90)), ("y", Rot(X=-90)), ("z", Rot())])
@pytest.mark.parametrize("pin_flat,bore_flat,drive,repair", [
    (None, None, False, True), (3, None, False, True),
    (3, 3.1, True, False), (3, 4.4, False, False),  # loose D misses only the estimated limit
])
def test_find_the_working_pair_on_translated_and_rotated_solids(
        axis, rotation, pin_flat, bore_flat, drive, repair):
    frame = Pos(14, -9, 4) * rotation * Rot(Z=39)
    shapes = {"a": frame * (Cylinder(8, 6) - _pin(5.2, bore_flat)), "b": frame * _pin(5, pin_flat)}
    data = _probe(shapes, "drive")
    assert data["parts"] == ["b", "a"] and data["measurement"]["axis"] == axis
    assert data["met"] is drive and data["actionable"] is repair
    free = _probe(shapes, "free_rotation")
    assert free["met"] is (bore_flat is None)
    assert free["actionable"] is (bore_flat is not None)


def test_no_repair_suggested_when_the_shared_axis_is_missing_or_ambiguous():
    pin = Cylinder(5, 10)
    wheel = Cylinder(8, 6) - Cylinder(5.2, 10)
    for scene in [{"a": pin, "b": Pos(0, 0, 12) * wheel},
                  {"a": pin, "b": wheel, "c": Pos(25, 0, 0) * pin, "d": Pos(25, 0, 0) * wheel}]:
        data = _probe(scene, "drive")
        assert data["met"] is None and not data["actionable"] and "parts" not in data


@pytest.mark.parametrize("width,drive,repair,spins", [
    (5.2, True, False, False),
    (6.0, False, False, False),  # more than the assumed 10°, still a working stop
    (7.2, False, True, True),    # diagonal fits, no stop anywhere
])
def test_infer_rectangular_shaft_with_no_specification(width, drive, repair, spins):
    pose = Pos(-7, 1, 4) * Rot(X=-90)
    shapes = {"a": pose * (Cylinder(8, 6) - Box(width, width, 10)),
              "b": pose * Pos(0, 0, 2) * Box(5, 5, 12)}
    data = _probe(shapes, "drive")
    m = data["measurement"]
    assert data["parts"] == ["b", "a"] and m["axis"] == "y"
    assert m["rotation_axis"] == {"center": [-7, 1, 4], "axis": "y", "pin": "b", "socket": "a"}
    assert m["drive_profile"] == {"profile": "rectangular", "can_spin": spins}
    assert data["met"] is drive and data["actionable"] is repair
    assert json.loads(data["replay"]["interface_target"])["provenance"] == "guessed"
    free = _probe(shapes, "free_rotation")
    assert free["met"] is spins and free["actionable"] is not spins


def test_inferred_shaft_requires_one_enclosed_and_centered_pair():
    bar = Box(5, 5, 12)
    housing = Box(15, 15, 6) - Box(5.4, 5.4, 12)
    guide = Box(15, 15, 6) - Pos(0, 4, 0) * Box(5.4, 13.4, 12)
    extra = Pos(30, 0, 0)
    for shapes in ({"a": bar, "b": guide}, {"a": Pos(0.1, 0, 0) * bar, "b": housing},
                   {"a": bar, "b": housing, "c": extra * Cylinder(3, 8),
                    "d": extra * (Cylinder(9, 5) - Cylinder(3.2, 9))}):
        data = _probe(shapes, "drive")
        assert data["met"] is None and "parts" not in data and not data["actionable"]
