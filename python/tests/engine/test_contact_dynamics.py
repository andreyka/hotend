"""Test independent transmission evidence on real solids and failure cases."""

from copy import deepcopy

import pytest
from build123d import Pos
from pydantic import ValidationError

from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.checks import dynamics as dyn
from hotend_engine.checks.contact import MeshContact
from hotend_engine.checks.rotor import sample_rotor
from hotend_engine.context import BuildContext
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.contract import parse_motion
from hotend_fit.recipes.spur_train import MOTION, train


def run(shapes, motion):
    parts = [NamedPart(name, shape, "#009900") for name, shape in shapes.items()]
    row, = run_checks(CheckEnv(parts, BuildContext(None, None, None),
                               CheckOptions(only=("motion",)), motion=motion))
    return row


@pytest.fixture(scope="module")
def example():
    shapes = train([(0, 0), (27, 0)], [14, 22], 6, 6, 0.1, 0.2, 2)
    motion = parse_motion(MOTION)
    row = run(shapes, motion)
    assert row.status == "pass", row.message
    return shapes, motion.paths[0].mechanism, row.to_json()["data"]


def test_assumed_input_has_signed_free_output_and_convergence_evidence(example):
    _, _, data = example
    physics = data["physics"]
    assert physics["assumed_speed"] and physics["input_rpm"] == 60
    assert physics["status"] == "consistent"
    assert physics["contact_impulses"][0] > 0
    output, = physics["outputs"]
    assert output["part"] == "driven"
    assert output["simulated_rpm"] == pytest.approx(-60 * 14 / 22, rel=0.01)
    assert output["step_sensitivity"] < 0.01
    assert output["travel_ripple_deg"] > 0
    assert output["travel_ripple_pitches"] == pytest.approx(output["travel_ripple_deg"] * 22 / 360)
    assert output["ripple_step_delta_deg"] >= 0


def test_reverse_high_speed_and_wrong_target_cannot_drive_the_output(example):
    shapes, _, data = example
    spec = deepcopy(MOTION)
    mechanism = spec["paths"][0]["mechanism"]
    mechanism["rpm"] = 120
    mechanism["joints"]["driver"]["travel"] *= -1
    parsed = parse_motion(spec).paths[0].mechanism
    wrong = deepcopy(data)
    wrong["transmissions"][0]["ratio"] = 0.98
    result = dyn.simulate(parsed, shapes, wrong)
    assert not result["assumed_speed"] and result["input_rpm"] == -120
    assert result["status"] == "mismatch"
    output, = result["outputs"]
    assert output["simulated_rpm"] == pytest.approx(120 * 14 / 22, rel=0.01)
    assert output["expected_rpm"] < 0


def test_a_free_wheel_stays_at_rest_even_with_nominal_moves(example):
    shapes, _, data = example
    spec = deepcopy(MOTION)
    mechanism = spec["paths"][0]["mechanism"]
    mechanism["joints"]["driven"]["origin"][0] += 5
    mechanism["links"][0]["offset_mm"] = 5
    separated = {**shapes, "driven": Pos(5, 0, 0) * shapes["driven"]}
    motion = parse_motion(spec)
    # Isolate the physical check. The geometric gate already catches this gap.
    result = dyn.simulate(motion.paths[0].mechanism, separated, data)
    assert result["status"] == "mismatch"
    assert result["contact_impulses"] == [0]
    output, = result["outputs"]
    assert output["expected_rpm"] < 0 and output["simulated_rpm"] == 0
    assert output["stalled_fraction"] == 1
    row = run(separated, motion)
    assert row.status == "fail" and "physics" not in row.data


def test_bounded_solver_warns_instead_of_certifying_unresolved_motion(example, monkeypatch):
    shapes, _, _ = example
    monkeypatch.setattr(dyn, "_MAX_STEPS", 100)
    row = run(shapes, parse_motion(MOTION))
    assert row.status == "warn" and row.severity == "warning"
    assert row.data["physics"]["status"] == "inconclusive"
    assert row.message.startswith("Contact simulation") and "step budget" in row.message


def test_no_trusted_speed_from_a_step_sensitive_solution(example, monkeypatch):
    shapes, mech, data = example
    real = dyn._integrate

    def unstable(*args):
        outputs, counts, residual = real(*args)
        if args[3] == data["physics"]["steps"]:
            outputs[0]["simulated_rpm"] *= 0.8
        return outputs, counts, residual

    monkeypatch.setattr(dyn, "_integrate", unstable)
    result = dyn.simulate(mech, shapes, data)
    assert result["status"] == "inconclusive" and not result["outputs"]
    assert "time step" in result["reason"]


def test_radial_gap_derivatives_agree_with_finite_differences(example):
    shapes, mech, _ = example
    a, b = (mech.joints[name] for name in ("driver", "driven"))
    contact = MeshContact(sample_rotor(shapes["driver"], a.origin, a.axis, 14, 1.5),
                          sample_rotor(shapes["driven"], b.origin, b.axis, 22, 1.5), a, b)
    x, y, h = 0.1375, -0.0823, 1e-7
    _, ga, gb = contact.gap(x, y)
    for dx, dy, g in [(h, 0, ga), (0, h, gb)]:
        delta = contact.gap(x + dx, y + dy)[0] - contact.gap(x - dx, y - dy)[0]
        assert delta / (2 * h) == pytest.approx(g, abs=1e-5)


@pytest.mark.parametrize("rpm", [True, -1, 0, "60", 10001, float("inf"), float("nan")])
def test_invalid_speed_rejected(rpm):
    spec = deepcopy(MOTION)
    spec["paths"][0]["mechanism"]["rpm"] = rpm
    with pytest.raises(ValidationError):
        parse_motion(spec)


def test_speed_needs_a_gear_pair():
    path = {"id": "slide", "steps": 4, "mechanism": {
        "joints": {"panel": {"kind": "prismatic", "axis": [1, 0, 0], "travel": 1}}, "rpm": 60}}
    with pytest.raises(ValidationError, match="geared transmission"):
        parse_motion({"paths": [path]})


def test_a_nominal_speed_with_only_startup_contact_is_inconclusive(example, monkeypatch):
    shapes, mech, data = example
    real = dyn._integrate

    def coast(*args):
        outputs, _, residual = real(*args)
        return outputs, [0], residual

    monkeypatch.setattr(dyn, "_integrate", coast)
    result = dyn.simulate(mech, shapes, data)
    assert result["status"] == "inconclusive" and not result["outputs"]
    assert "coasted" in result["reason"]


def test_a_single_impulse_must_not_pass_through_a_tooth(example, monkeypatch):
    shapes, mech, data = example
    monkeypatch.setattr(MeshContact, "gap", lambda self, a, b: (-0.1, 1, 1))
    result = dyn.simulate(mech, shapes, data)
    assert result["status"] == "inconclusive" and "quarter pitch" in result["reason"]


def test_contact_is_checked_on_both_sides_of_the_driving_flank(example):
    shapes, mech, data = example
    probe, = data["physics"]["solid_contacts"]
    assert probe["confirmed"] and probe["backed_off_mm3"] <= 0.001 < probe["advanced_mm3"]
    assert probe["probe_deg"] == pytest.approx(3.6 / 14)
    result = dyn.simulate(mech, shapes, data, overlap=lambda a, b: 0)
    assert result["status"] == "inconclusive" and "full solids" in result["reason"]
    assert not result["outputs"] and not result["solid_contacts"][0]["confirmed"]


def test_limiting_the_travel_prevents_a_full_turn_claim(example):
    shapes, _, data = example
    spec = deepcopy(MOTION)
    spec["paths"][0]["mechanism"]["joints"]["driven"]["limits"] = [-90, 0]
    mech = parse_motion(spec).paths[0].mechanism
    result = dyn.simulate(mech, shapes, data)
    assert result["status"] == "inconclusive" and "limits" in result["reason"]


def test_optional_contact_checks_cannot_exceed_the_pair_budget(example, monkeypatch):
    from hotend_engine.checks import motion

    shapes, _, _ = example
    monkeypatch.setattr(motion, "MAX_PAIR_TESTS", MOTION["paths"][0]["steps"] + 3)
    row = run(shapes, parse_motion(MOTION))
    assert row.status == "warn" and "pair budget" in row.message


def test_equal_mean_rates_can_have_distinct_departures_from_uniform_travel():
    import math

    def ripple(degrees):
        return dyn._ripple_deg([math.radians(x) for x in degrees])

    # The second trajectory loses and regains angle over the same turn.
    assert ripple([350, 360, 370, 380, 390]) == pytest.approx(0)
    assert ripple([350, 358, 370, 383, 390]) == pytest.approx(5)
    assert ripple([-350, -358, -370, -383, -390]) == pytest.approx(5)
    # A uniform speed, even a complete stall, has no ripple.
    assert ripple([0, 0, 0]) == 0
    assert ripple([0, 35, 70, 105]) == pytest.approx(0)
