"""Automatic rotation hints select an actual journal independently of part names."""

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
