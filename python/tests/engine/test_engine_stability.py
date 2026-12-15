"""Stand stability: the public sample phone (200 g, stated) leaning in a stand built as a
plain plate of round sizes, through the engine; the statics on round numbers alone. A light
stand passes the tap by the edge behind the phone, and still by the edge behind it when the
phone lies back 60 degrees; a short base behind it is NOT met; an upright phone is not tapped; a thing with no stated weight cannot be checked; a stand that
stays up only when printed solid is met on a guess. Invented shapes and numbers only."""

from __future__ import annotations

import json
import math
from types import SimpleNamespace

import numpy as np
import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

from hotend_engine.checks.contract import _thing_mass
from hotend_engine.errors import ModelError
from hotend_engine.model import load_model
from hotend_engine.stability import (
    face,
    footprint,
    inside_by,
    mesh_centre,
    stands,
    to_edge,
)

STAND = '''import math

from build123d import *

PARAMS = %(params)s
CONTRACT = {"name": "stand", "parts": ["stand"], "requirements": [%(requirement)s]}


def build(p, ctx):
    thing = %(thing)s
    pk = thing.reference.pocket("loose", ctx=ctx, name="thing")
    t = math.radians(%(lean)g)
    up = Vector(math.sin(t), 0, math.cos(t))
    front = Vector(-math.cos(t), 0, math.sin(t))
    # The phone's back centre, so that its lowest corner stays 1 mm over the plate.
    origin = Vector(%(x)g, 0, 6 + 65 * math.cos(t))
    pk.place(Location(Plane(origin, x_dir=(0, -1, 0), z_dir=front)))
    return {"stand": Pos(%(base)g / 2, 0, 2.5) * Box(%(base)g, %(width)g, 5)}
'''
PHONE = 'ctx.component("sample_phone")'
BLOCK = 'ctx.thing("block", width="bw", height="bh", depth="bd")'
BLOCK_PARAMS = {name: {"default": value, "provenance": "measured", "label": name}
                for name, value in (("bw", 80.0), ("bh", 130.0), ("bd", 10.0))}
REQUIREMENT = {"id": "stable", "kind": "stability", "reference": "sample_phone",
               "provenance": "guessed"}

CASES = {
    # name: (thing, params, requirement changes, lean degrees, back centre x, base length,
    # plate width)
    # The worked example: 80 deep, centre about 20 mm from the front, 60 from the back.
    "worked": (PHONE, {}, {}, 25.0, 23.8, 80.0, 70.0),
    # The same phone with only 30 mm of base: about 10 mm behind its centre.
    "short": (PHONE, {}, {}, 25.0, 23.8, 30.0, 70.0),
    # Lying back 60 degrees on a long plate: the face points up and forward, the tap still
    # pushes backwards, against the edge at x = 140. On a plate wider than the phone, so
    # that the plate under its back covers the camera area whole (the reference fit refuses
    # a part cover).
    "steep": (PHONE, {}, {}, 60.0, 62.0, 140.0, 100.0),
    # Upright in the middle of the plate: no tap.
    "upright": (PHONE, {}, {}, 0.0, 45.0, 80.0, 70.0),
    # A declared block with no weight: cannot be checked.
    "no_mass": (BLOCK, BLOCK_PARAMS, {"reference": "block"}, 25.0, 23.8, 80.0, 70.0),
}


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("stability")
    specs = {}
    for name, (thing, params, change, tilt, x, base, width) in CASES.items():
        request = build_request(checks={**ASKED_CHECKS})
        request["context"]["material"] = {"id": "pla-basic", "family": "PLA"}
        job = prepare_job(root / name, request)
        model = STAND % {"params": repr(params), "thing": thing, "lean": tilt, "x": x,
                         "base": base, "width": width,
                         "requirement": json.dumps({**REQUIREMENT, **change})}
        (job / "model.py").write_text(model, encoding="utf-8")
        specs[name] = (job, False)
    return run_all(specs)


def _row(result):
    assert result["status"] == "ok", result.get("error")
    return next(c for c in result["checks"]
                if c["id"] == "contract" and c["data"].get("requirement") == "stable")


def test_the_worked_example_passes_the_tap_by_the_edge_behind(jobs):
    row = _row(jobs["worked"].result)
    assert row["data"]["reference"] == "sample_phone"
    found = row["data"]["stability"]
    assert row["status"] == "pass" and row["data"]["met"] is True, row["message"]
    assert found["holds_at"] == ["0.2", "1"] and not found["one_fill"]
    assert found["mass_g"] == 200.0 and found["mass_from"] == "component sample_phone"
    assert found["mass_provenance"] == "guessed"  # the sample states it as likely
    assert found["lean_deg"] == pytest.approx(25.0, abs=0.01)
    assert found["lean_direction"] == pytest.approx([1.0, 0.0], abs=1e-6)
    sparse = found["fills"]["0.2"]
    assert sparse["inside_mm"] == pytest.approx(20.0, abs=0.5)
    assert sparse["back_mm"] == pytest.approx(60.0, abs=0.5)
    assert sparse["tap_nm"] == pytest.approx(0.067, abs=0.002)
    assert sparse["weight_nm"] > 1.5 * sparse["tap_nm"] and sparse["tip_deg"] > 15
    assert "The thresholds are guesses: 15 degrees" in row["message"]
    assert "a 1 N tap at the thing's centre, into its face" in row["message"]


def test_a_phone_lying_back_60_degrees_is_still_pushed_backwards(jobs):
    row = _row(jobs["steep"].result)
    found = row["data"]["stability"]
    assert row["data"]["met"] is True, row["message"]
    assert found["lean_deg"] == pytest.approx(60.0, abs=0.01)
    assert found["lean_direction"] == pytest.approx([1.0, 0.0], abs=1e-6)
    for fill in found["fills"].values():
        assert fill["tap_checked"]
        # The edge behind (x = 140), not the front edge (x = 0).
        assert fill["back_mm"] == pytest.approx(140.0 - fill["centre"][0], abs=0.01)


def test_a_short_base_behind_the_phone_is_not_met(jobs):
    row = _row(jobs["short"].result)
    found = row["data"]["stability"]
    assert row["status"] == "warn" and row["data"]["met"] is False, row["message"]
    assert "is NOT met: it tips with 'sample_phone' on it" in row["message"]
    assert found["holds_at"] == []
    assert all(fill["tips_at_tap"] for fill in found["fills"].values())


def test_an_upright_phone_is_not_tapped(jobs):
    row = _row(jobs["upright"].result)
    found = row["data"]["stability"]
    assert row["data"]["met"] is True and found["lean_direction"] is None
    assert found["not_tapped"] == "upright"
    assert not any(fill["tap_checked"] for fill in found["fills"].values())
    assert "the tap is not checked: its face stands 0 degrees from upright" in row["message"]


def test_a_thing_with_no_stated_weight_cannot_be_checked(jobs):
    row = _row(jobs["no_mass"].result)
    assert row["status"] == "skipped" and row["data"]["met"] is None
    assert row["data"]["stability"]["cannot"].startswith("the weight of 'block' is not known")


# --- the statics on round numbers ---------------------------------------------------------

SQUARE = footprint(np.array([[0, -35, 0], [80, -35, 0], [80, 35, 0], [0, 35, 0],
                             [40, 0, 5.0]]), 0.0)
GUESSES = {"tip_min_deg": 15.0, "tap_n": 1.0, "tap_factor": 1.5}


def test_the_footprint_and_the_distances():
    assert len(SQUARE) == 4
    assert inside_by(np.array([20.0, 0.0]), SQUARE) == pytest.approx(20.0)
    assert inside_by(np.array([-5.0, 0.0]), SQUARE) == pytest.approx(-5.0)
    assert to_edge(np.array([20.0, 0.0]), np.array([1.0, 0.0]), SQUARE) == pytest.approx(60.0)
    assert to_edge(np.array([-5.0, 0.0]), np.array([1.0, 0.0]), SQUARE) is None
    cube = np.array([[x, y, z] for x in (0, 2) for y in (0, 2) for z in (0, 2)], float)
    faces = np.array([[0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
                      [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5]])
    assert mesh_centre(cube, faces) == pytest.approx([1.0, 1.0, 1.0])


PHONE_SIZE = np.array([75.0, 150.0, 8.0])  # width, height, thickness along its own axes
FACE = {"flat_share": 0.5, "near_deg": 5.0}


def _placed(degrees: float, landscape: bool = False) -> np.ndarray:
    """The rotation of a phone lying back `degrees` from upright, its face toward -x."""
    t = math.radians(degrees)
    up, front = np.array([math.sin(t), 0, math.cos(t)]), np.array([-math.cos(t), 0, math.sin(t)])
    across = np.array([0.0, -1.0, 0.0])
    if landscape:  # its long side across, its width up
        return np.column_stack([up, -across, front])
    return np.column_stack([across, up, front])


def test_a_tap_pushes_into_the_face_on_a_steep_and_on_a_low_stand():
    for degrees in (25.0, 60.0, 80.0):
        tilt, toward, why = face(_placed(degrees), PHONE_SIZE, **FACE)
        assert tilt == pytest.approx(degrees) and why is None
        assert toward == pytest.approx([1.0, 0.0])  # backwards, never toward the user
    # Its face normal taken the other way round gives the same push.
    flipped = _placed(60.0) * np.array([1.0, 1.0, -1.0])
    assert face(flipped, PHONE_SIZE, **FACE)[1] == pytest.approx([1.0, 0.0])
    # Landscape: the thickness is still the thinnest axis.
    tilt, toward, _ = face(_placed(60.0, landscape=True), PHONE_SIZE[[1, 0, 2]], **FACE)
    assert tilt == pytest.approx(60.0) and toward == pytest.approx([1.0, 0.0])


def test_no_tap_upright_flat_or_without_a_face():
    assert face(_placed(4.0), PHONE_SIZE, **FACE)[1:] == (None, "upright")
    assert face(np.eye(3), PHONE_SIZE, **FACE)[1:] == (None, "flat")  # lying on the table
    assert face(_placed(86.0), PHONE_SIZE, **FACE)[1:] == (None, "flat")
    cube = face(_placed(25.0), np.array([40.0, 40.0, 40.0]), **FACE)
    assert cube == (None, None, "no_face")
    # Half as thick as wide is the edge of flat.
    assert face(_placed(25.0), np.array([40.0, 80.0, 20.0]), **FACE)[2] is None
    assert face(_placed(25.0), np.array([40.0, 80.0, 21.0]), **FACE)[2] == "no_face"


def test_the_worked_example_by_hand_and_one_fill_only():
    # 40 g of stand and a 200 g phone, centre 20 mm in from the front, 60 from the back.
    row = stands(40.0, np.array([20.0, 0, 10]), 200.0, np.array([20.0, 0, 75]), 0.0, SQUARE,
                 np.array([1.0, 0.0]), **GUESSES)
    assert row["tap_nm"] == pytest.approx(0.075)
    assert row["weight_nm"] == pytest.approx(0.24 * 9.81 * 0.06)
    assert row["stands"] and not row["tips_at_tap"]
    # A heavy foot behind the thing: sparse it leans 14.8 degrees, solid 32.6.
    sparse = stands(20.0, np.array([60.0, 0, 5]), 200.0, np.array([10.0, 0, 60]), 0.0, SQUARE,
                    np.array([1.0, 0.0]), **GUESSES)
    solid = stands(100.0, np.array([60.0, 0, 5]), 200.0, np.array([10.0, 0, 60]), 0.0, SQUARE,
                   np.array([1.0, 0.0]), **GUESSES)
    assert sparse["tips_at_angle"] and not sparse["stands"]
    assert solid["stands"] and solid["tip_deg"] == pytest.approx(32.6, abs=0.1)


def test_one_fill_only_is_met_on_a_guess_in_the_use_contract():
    from types import SimpleNamespace

    from hotend_engine import use_contract

    found = {"holds_at": ["1"], "one_fill": True, "mass_provenance": "measured", "fills": {}}
    rows = [{"id": "contract", "status": "warn", "data": {
        "kind": "requirement", "requirement": "stable", "met": True, "stability": found}}]
    answer = use_contract._stability(rows, SimpleNamespace(id="stable", reference="phone"))
    assert answer.met is True
    assert answer.guesses == ("it stays up at 1 of solid only: the print's fill decides it",)
    assert answer.next == "print it solid, or widen or weight the base"
    cannot = use_contract._stability([{**rows[0], "data": {**rows[0]["data"], "met": None,
                                                           "stability": {"cannot": "no weight"}}}],
                                     SimpleNamespace(id="stable", reference="phone"))
    assert cannot.cannot == "no weight"


def test_sweep_uses_the_measured_mass_at_each_setting(tmp_path):
    from conftest import run_worker

    specs = {**BLOCK_PARAMS, "load": {"default": 200.0, "min": 1.0, "max": 500.0,
                                     "unit": "g", "label": "Mass", "provenance": "measured"}}
    requirement = {**REQUIREMENT, "reference": "block", "mass": "load", "params": ["load"]}
    source = STAND % {"params": repr(specs), "thing": BLOCK, "lean": 25.0, "x": 23.8,
                      "base": 80.0, "width": 70.0, "requirement": json.dumps(requirement)}
    request = build_request()
    request["context"]["material"] = {"id": "pla-basic", "family": "PLA"}
    job = prepare_job(tmp_path / "mass_sweep", {
        "protocol": 0, "op": "sweep", "model_path": "model.py", "params": {},
        "context": request["context"], "limits": {"wall_seconds": 240},
        "settings": [{"load": 1.0}, {"load": 200.0}],
    })
    (job / "model.py").write_text(source, encoding="utf-8")
    result = run_worker(job).result
    assert result["status"] == "ok", result.get("error")
    light, loaded = result["sweep"]["samples"]
    rows = [next(r for r in sample["requirements"] if r["id"] == "stable")
            for sample in (light, loaded)]
    assert [r["met"] for r in rows] == [False, True], rows


@pytest.mark.parametrize("unit", ["mm", "count", "deg", "ratio", None, "g"])
def test_stability_requires_grams_in_the_declared_mass_parameter(tmp_path, unit):
    spec = {"default": 75, "provenance": "measured"}
    if unit is not None:
        spec["unit"] = unit
    requirement = {**REQUIREMENT, "mass": "load", "params": ["load"]}
    model = STAND % {"params": repr({"load": spec}), "thing": PHONE, "lean": 25.0,
                     "x": 23.8, "base": 80.0, "width": 70.0, "requirement": repr(requirement)}
    path = tmp_path / "model.py"
    path.write_text(model)
    if unit == "g":
        assert load_model(path).contract.requirements[0].mass == "load"
    else:
        with pytest.raises(ModelError) as caught:
            load_model(path)
        assert caught.value.type == "ContractError"
        assert "stability stable needs a mass parameter in grams" in caught.value.message


@pytest.mark.parametrize(("value", "unit"), [(75, "mm"), (75, "count"), (75, None), (-1, "g"),
                                             (0, "g"), (True, "g"), ("75", "g"), (10**400, "g"),
                                             (math.inf, "g"), (math.nan, "g"), (75, "g")])
def test_stability_rechecks_parameter_and_component_mass_at_runtime(value, unit):
    datum = SimpleNamespace(value=value, unit=unit, proven=True, provenance="measured")
    pocket = SimpleNamespace(reference=SimpleNamespace(name="device"))
    component = SimpleNamespace(id="device", reference=pocket.reference, envelope={"mass": datum})
    env = SimpleNamespace(
        params={"load": value}, param_specs={"load": {"unit": unit, "provenance": "measured"}},
        ctx=SimpleNamespace(fit=SimpleNamespace(components={"device": component})))
    for mass, source in (("load", "parameter load"), (None, "component device")):
        result = _thing_mass(env, SimpleNamespace(mass=mass), pocket)
        if value == 75 and unit == "g":
            assert result == (75.0, source, "measured")
        else:
            assert result[0] is None
    # The component must never silently override an invalid user-specified mass.
    datum.unit, datum.value = "g", 200.0
    env.param_specs["load"]["unit"] = "mm"
    assert _thing_mass(env, SimpleNamespace(mass="load"), pocket)[0] is None
