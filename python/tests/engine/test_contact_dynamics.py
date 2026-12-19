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


def _with_crank(shapes, stop, limits=None):
    from build123d import Box

    spec = deepcopy(MOTION)
    mechanism = spec["paths"][0]["mechanism"]
    mechanism["joints"]["crank"] = {"kind": "revolute", "origin": [0, 0, 10],
                                     "axis": [0, 0, -1], "limits": limits}
    mechanism["links"].append({"kind": "shaft", "driver": "driver", "follower": "crank"})
    scene = {**shapes, "crank": Pos(7, 0, 10) * Box(16, 2, 2), "stop": stop}
    return scene, parse_motion(spec)


def test_short_drive_can_clear_while_continued_rotation_hits_a_fixed_stop(example):
    from build123d import Box

    shapes, _, data = example
    assert "turn_probe" not in data["physics"]  # no stationary obstacle
    scene, path = _with_crank(shapes, Pos(0, 12, 10) * Box(2, 2, 2))
    row = run(scene, path)
    assert row.status == "warn" and row.severity == "warning", row.message
    assert "Beyond declared travel" in row.message and "collision" not in row.data
    d = row.to_json()["data"]
    assert d["poses_checked"] == d["samples"]
    assert d["pairs_checked"] == d["samples"] * d["pairs_per_pose"]
    assert d["physics"]["status"] == "consistent"
    probe = d["physics"]["turn_probe"]
    assert probe["method"] == "fixed_obstacle_v1" and "peer_deg" not in probe
    assert probe["status"] == "collision" and probe["parts"] == ["crank", "stop"]
    assert probe["input_deg"] == pytest.approx(90)
    assert probe["part_deg"] == pytest.approx(-90)  # opposite local shaft axis
    assert probe["volume_mm3"] == pytest.approx(8)


def test_solid_clearance_and_shared_budget_for_extra_turns(example, monkeypatch):
    from build123d import Cylinder

    from hotend_engine.checks import motion

    shapes, _, _ = example
    # The surrounding ring overlaps every arm box, but never the solid arm.
    scene, path = _with_crank(shapes, Pos(0, 0, 10) * (Cylinder(20, 2) - Cylinder(17, 4)))
    reserved = (path.paths[0].steps + 1) * 6 + 4  # six pairs and four gear probes
    monkeypatch.setattr(motion, "MAX_PAIR_TESTS", reserved + 1)
    row = run(scene, path)
    assert row.status == "pass", row.message
    probe = row.data["physics"]["turn_probe"]
    assert probe["status"] == "sampled"
    assert probe["pairs_checked"] == probe["solid_intersections"] == 1
    monkeypatch.setattr(motion, "MAX_PAIR_TESTS", reserved)
    row = run(scene, path)
    assert row.status == "pass" and "turn_probe" not in row.data["physics"]


def test_optional_turn_replay_respects_limits_and_redacts_errors(example, monkeypatch):
    from build123d import Box

    from hotend_engine.checks import motion

    shapes, _, _ = example
    scene, path = _with_crank(shapes, Pos(0, 12, 10) * Box(2, 2, 2))
    boxes = {"stop": scene["stop"].bounding_box()}
    budget = {"pairs": 4, "solids": 1}

    def faulty(*args):
        raise RuntimeError("private CAD diagnostic")

    monkeypatch.setattr(motion, "_overlap", faulty)
    poses = [(90, {"crank": -90})]
    _, restricted = _with_crank(shapes, scene["stop"], limits=(-30, 0))
    limited = motion._turn_probe(restricted.paths[0], scene, boxes, poses, ["stop"], budget)
    assert limited["pairs_checked"] == 0
    result = motion._turn_probe(path.paths[0], scene, boxes, poses, ["stop"], budget)
    assert result["status"] == "incomplete"
    assert "private" not in str(result) and "parts" not in result
    assert budget == {"pairs": 3, "solids": 0}
    second = motion._turn_probe(path.paths[0], scene, boxes, poses, ["stop"], budget)
    assert second["pairs_checked"] == 0


@pytest.fixture(scope="module")
def crossed_cranks():
    from build123d import Box, Rot

    from hotend_fit.recipes.bevel_pair import MOTION as BEVEL_MOTION
    from hotend_fit.recipes.bevel_pair import bevel_pair

    pinion, wheel = bevel_pair((0, 0, 0), "+z", "+x", (12, 16), 2, 6, backlash=0.28)
    scene = {
        "pinion": pinion, "wheel": wheel,
        "lever": Pos(0, -10, 20) * Box(2, 22, 2),
        "arm": Pos(20, 0, 0) * Rot(X=67.5) * Pos(0, 0, 10) * Box(2, 2, 22),
    }
    spec = deepcopy(BEVEL_MOTION)
    mechanism = spec["paths"][0]["mechanism"]
    mechanism["joints"].update({
        "lever": {"kind": "revolute", "origin": [0, 0, 20], "axis": [0, 0, -1]},
        "arm": {"kind": "revolute", "origin": [20, 0, 0], "axis": [1, 0, 0]},
    })
    mechanism["links"].extend([
        {"kind": "shaft", "driver": "pinion", "follower": "lever"},
        {"kind": "shaft", "driver": "wheel", "follower": "arm"},
    ])
    return scene, parse_motion(spec)


def test_continued_turn_hits_only_with_both_perpendicular_cranks_in_motion(crossed_cranks):
    from build123d import Axis

    from hotend_engine.checks import motion

    scene, path = crossed_cranks
    row = run(scene, path)
    assert row.status == "warn" and row.severity == "warning", row.message
    assert "Beyond declared travel" in row.message and "fixed" not in row.message
    data = row.to_json()["data"]
    assert "collision" not in data and data["poses_checked"] == data["samples"] == 5
    assert data["pairs_checked"] == 5 * 6 and data["physics"]["status"] == "consistent"
    probe = data["physics"]["turn_probe"]
    assert probe["method"] == "moving_pair_v1" and probe["status"] == "collision"
    assert probe["parts"] == ["lever", "arm"]
    assert probe["input_deg"] == pytest.approx(90)
    assert probe["part_deg"] == pytest.approx(-90)
    assert probe["peer_deg"] == pytest.approx(-67.5, abs=2)
    assert probe["volume_mm3"] > 0.001
    # Each part clears the other's original pose. Only their simultaneous replay hits.
    a, b = scene["lever"], scene["arm"]
    moved_a = a.rotate(Axis((0, 0, 20), (0, 0, -1)), probe["part_deg"])
    moved_b = b.rotate(Axis((20, 0, 0), (1, 0, 0)), probe["peer_deg"])
    assert motion._overlap(a, moved_b) == motion._overlap(moved_a, b) == 0
    assert motion._overlap(moved_a, moved_b) == pytest.approx(probe["volume_mm3"], abs=1e-3)


def test_cross_shaft_candidates_require_simulated_motion_and_skip_mesh_and_couplings():
    from hotend_engine.checks.motion import _turn_candidates

    spec = deepcopy(MOTION)
    mechanism = spec["paths"][0]["mechanism"]
    for name, parent in (("crank", "driver"), ("grip", "crank"), ("lever", "driven")):
        mechanism["joints"][name] = {**mechanism["joints"][parent], "travel": None}
        mechanism["links"].append({"kind": "shaft", "driver": parent, "follower": name})
    mechanism["joints"]["lever"]["limits"] = [-300, 0]
    mechanism["joints"]["separate"] = dict(mechanism["joints"]["driver"])
    path, = parse_motion(spec).paths
    angles = {"driver": 450, "crank": 450, "grip": 450, "driven": -285, "lever": -285}
    # A second turn of the faster shaft can still present a new relative pose.
    pairs = list(_turn_candidates(path, [(450, angles)], []))
    assert pairs == [(0, "crank", "lever"), (0, "grip", "lever"),
                     (0, "crank", "driven"), (0, "grip", "driven"), (0, "lever", "driver")]
    for angle in (-301, -5, 50):
        rejected = {"crank": 450, "lever": angle}
        assert not list(_turn_candidates(path, [(450, rejected)], []))


def test_fixed_obstacles_and_moving_peers_share_the_same_replay_budget(crossed_cranks):
    from build123d import Box

    from hotend_engine.checks.motion import _turn_probe

    scene, path = crossed_cranks
    fixed = {f"stop_{i}": Pos(i * 5, 40, 20) * Box(1, 1, 1) for i in range(12)}
    boxes = {name: shape.bounding_box() for name, shape in fixed.items()}
    poses = [(90, {"lever": -90, "arm": -67.5})]
    budget = {"pairs": 2, "solids": 1}
    result = _turn_probe(path.paths[0], {**scene, **fixed}, boxes, poses, list(fixed), budget)
    assert result["status"] == "collision" and result["parts"] == ["lever", "arm"]
    assert result["pairs_checked"] == 2 and result["moving_pairs_checked"] == 1
    assert result["solid_intersections"] == 1 and budget == {"pairs": 0, "solids": 0}


def test_fixed_collision_after_moving_comparison_keeps_fixed_evidence(crossed_cranks):
    from build123d import Box

    from hotend_engine.checks.motion import _turn_probe

    scene, path = crossed_cranks
    fixed = {"far": Pos(0, 40, 20) * Box(1, 1, 1), "stop": Pos(10, 0, 20) * Box(1, 1, 1)}
    boxes = {name: shape.bounding_box() for name, shape in fixed.items()}
    poses = [(90, {"lever": -90, "arm": -40})]
    budget = {"pairs": 3, "solids": 2}
    result = _turn_probe(path.paths[0], {**scene, **fixed}, boxes, poses, list(fixed), budget)
    assert result["status"] == "collision" and result["parts"] == ["lever", "stop"]
    assert result["pairs_checked"] == 3 and result["moving_pairs_checked"] == 1
    assert result["method"] == "fixed_obstacle_v1" and "peer_deg" not in result
