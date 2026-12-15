"""Dimension guarantees are checked before script execution and independently of CAD."""

import pytest
from conftest import X2D_CONTEXT, build_request, prepare_job, run_worker

from hotend_engine.checks import design_laws
from hotend_engine.checks.design_laws import preflight, propose
from hotend_engine.errors import ModelError
from hotend_engine.model import load_model, merge_params
from hotend_fit.laws import parse_laws
from hotend_fit.sampler import ERROR_CHECKS, _Runner

MODEL = """
from build123d import Box
PARAMS = {
    "width": {"default": 72, "min": 50, "max": 110, "provenance": "style"},
    "wall": {"default": 2, "min": 1, "max": 3, "provenance": "calibrated"},
    "item": {"default": 65, "min": 5, "max": 80, "provenance": "measured"},
}
LAWS = {
    "derive": {"inside": "width - 2 * wall"},
    "require": {"room": "inside >= item", "base": "wall >= 1.2 * mm"},
}
CONTRACT = {"protocol": 0, "name": "Insert", "parts": ["insert"], "requirements": [
    {"kind": "outer_max", "id": "envelope", "part": "insert",
     "size": [70, 20, 10], "provenance": "measured"}]}
def build(p, ctx):
    return {"insert": Box(p.inside, 20, 10)}
"""


def build(path, width, source=MODEL):
    job = prepare_job(path / "job", build_request(params={"width": width},
                                         checks={"enabled": True, "contract": True}))
    (job / "model.py").write_text(source)
    result = run_worker(job)
    assert result.returncode == 0, result.stderr
    return result


def test_rule_suggests_an_edit_that_rebuilds_without_changing_measurements(tmp_path):
    broken = build(tmp_path / "bad", 60, MODEL.replace("from build123d", 'raise Exception("ran")\nfrom build123d'))
    assert broken.result["status"] == "model_error"
    assert broken.result["error"]["type"] == "LawError"
    assert broken.files() == {"model.py", "request.json", "result.json"}
    room, base = broken.checks("design_laws")
    assert base["data"]["range"] == "fixed"
    assert room["data"]["suggestion"] == {"width": 69}
    good = build(tmp_path / "good", room["data"]["suggestion"]["width"])
    assert good.result["status"] == "ok", good.result.get("error")
    assert good.result["params"] == {"width": 69, "wall": 2, "item": 65}
    assert "inside" not in good.result["param_specs"]
    bbox = good.result["parts"][0]["bbox"]
    assert bbox["max"][0] - bbox["min"][0] == pytest.approx(65)
    warning = good.checks("design_laws")[0]
    assert warning["status"] == "warn" and warning["data"]["current_met"]
    assert warning["data"]["witness"] == {"width": 50}
    assert warning["data"]["range"] == "counterexample"


def test_incompatible_enclosure_explains_the_conflict_without_a_fake_fix(tmp_path):
    result = build(tmp_path, 60, MODEL.replace('"base":', '"pack": "width <= 62 * mm", "base":'))
    room = result.checks("design_laws")[0]["data"]
    assert room["range"] == "infeasible"
    assert room["conflict"] == ["pack", "room"]
    assert "suggestion" not in room


def test_passing_rules_cannot_hide_a_wrong_solid(tmp_path):
    source = MODEL.replace('"min": 50', '"min": 69').replace("Box(p.inside", "Box(p.width")
    result = build(tmp_path, 72, source)
    assert result.result["status"] == "check_error"
    row = result.checks("design_laws")[0]
    assert row["status"] == "pass" and row["data"]["range"] == "holds"
    assert any(c["status"] == "fail" for c in result.checks("contract"))


def test_sweep_rejects_bad_sliders_before_geometry(tmp_path):
    source = tmp_path / "model.py"
    source.write_text(MODEL)
    runner = _Runner(source, X2D_CONTEXT, 2.0, 0.8, ERROR_CHECKS)
    assert "build:LawError" in runner.run({"width": 60}, "sweep").failed
    assert runner.run({"width": 72}, "sweep").ok


@pytest.mark.parametrize("replacement", [
    '"room": "inside >= item", "room": "inside >= 0 * mm"',
    '"room": "inside >= 1 * deg"',
    '"room": "wall * width > 2"',
    '"room": str(1)',
])
def test_ambiguous_and_unsupported_rules_are_model_errors(tmp_path, replacement):
    source = tmp_path / "model.py"
    source.write_text(MODEL.replace('"room": "inside >= item"', replacement))
    with pytest.raises(ModelError) as caught:
        load_model(source)
    assert caught.value.type == "LawError"


def row(expr, unit="mm", *, low=1, high=10, provenance="style", derived=None):
    spec = {"default": 3, "unit": unit, "provenance": provenance, "min": low}
    if high is not None:
        spec["max"] = high
    specs = {"size": spec}
    laws = parse_laws({"derive": derived or {}, "require": {"test": expr}}, specs)
    return preflight(laws, specs, merge_params(specs, {}))[0].to_json()


def test_discrete_counts_and_decimal_equality_are_not_relaxed_or_rounded():
    assert row("2 * size == 7", "count")["data"]["range"] == "infeasible"
    change = row("2 * size == 8", "count")["data"]["suggestion"]["size"]
    assert type(change) is int and change == 4
    assert row("10 * size == 30 * mm")["data"]["current_met"]
    assert row("size == 4.123456789 * mm")["data"]["suggestion"] == {"size": 4.123456789}
    assert row("3 * size == 10 * mm")["data"]["range"] == "unknown"


@pytest.mark.parametrize("provenance", ["calibrated", "measured", "web", "standard", "guessed"])
def test_never_change_reference_inputs_or_unbounded_sliders(provenance):
    assert row("size > 6 * mm", provenance=provenance)["data"]["range"] == "infeasible"
    assert row("size > 6 * mm", high=None)["data"]["range"] == "infeasible"


def test_timeout_never_relaxes_a_rule_or_reports_impossibility(monkeypatch):
    monkeypatch.setattr(design_laws, "_TIMEOUT_MS", 0)
    failure = row("size > 6 * mm")
    assert failure["status"] == "fail" and failure["data"]["range"] == "unknown"
    assert "suggestion" not in failure["data"]
    assert row("size >= 1 * mm")["data"]["range"] == "holds"


def test_rule_identity_follows_derived_math():
    def target(expr):
        return row("inside >= 1 * mm", derived={"inside": expr})["data"]["target_sha256"]

    assert target("2 * size") == target("size + size")
    assert target("2 * size") != target("3 * size")


def test_cad_rounding_cannot_turn_a_strict_boundary_into_a_pass():
    loss = row("inside < size", derived={"inside": "size - 1e-20 * mm"})
    assert loss["status"] == "fail" and loss["data"]["cad_precision"] is False
    assert loss["data"]["left"] == loss["data"]["right"]
    assert loss["data"]["left_exact"] != loss["data"]["right_exact"]
    assert "suggestion" not in loss["data"]
    equality = row("size == 3.00000000000000000001 * mm")
    assert equality["status"] == "fail" and "(3.0 == 3.0" not in equality["message"]


def test_intermediate_dimensions_are_protected_when_changes_cancel_out():
    direct = row("opening >= 1 * mm", derived={"inside": "size", "opening": "inside"})
    shifted = row("opening >= 1 * mm",
                  derived={"inside": "size - 1 * mm", "opening": "inside + 1 * mm"})
    assert direct["data"]["target_sha256"] != shifted["data"]["target_sha256"]


def test_joint_solver_replays_all_rules_and_changes_only_the_necessary_sliders():
    specs = {key: {"min": 1e-6, "max": 25, "unit": "mm", "default": 3, "provenance": "style"}
             for key in ("width", "height", "depth")}
    laws = parse_laws({"require": {"wide": "width >= 8 * mm", "tall": "height >= 6 * mm",
                                   "short": "depth == 3 * mm"}}, specs)
    values = merge_params(specs, {})
    first, second, fixed = preflight(laws, specs, values)
    assert fixed.status == "warn"
    repair = first.data["suggestion"]
    assert repair == second.data["suggestion"]
    assert set(repair) == {"width", "height"}
    assert laws.accepts({**values, **repair})


@pytest.mark.parametrize(("expr", "value"), [
    ("size <= 2 * mm", 2), ("size < 2 * mm", 1.99), ("size > 4 * mm", 4.01),
])
def test_suggestions_prefer_a_nearby_replayable_limit(expr, value):
    assert row(expr)["data"]["suggestion"] == {"size": value}


def slider(low, current, high, unit="mm", provenance="style"):
    return {"min": low, "max": high, "default": current, "unit": unit, "provenance": provenance}


@pytest.mark.parametrize("edge", ["edge", "rim"])
@pytest.mark.parametrize("strict", [False, True])
def test_adjustment_is_invariant_to_labels_and_prefers_smaller_relative_movement(edge, strict):
    specs = {"span": slider(20, 105, 250, provenance="measured"),
             edge: slider(2, 10, 12), "pitch": slider(8, 10, 12)}
    comparison = "<" if strict else "<="
    laws = parse_laws({"require": {"length": f"{edge} + 10 * pitch {comparison} span"}}, specs)
    values = merge_params(specs, {})
    # Changing the edge to 5 consumes half its usable travel. Moving pitch just
    # 0.5 uses one eighth. Neither adjusting the measured span nor renaming a
    # variable should affect that choice.
    expected = {"pitch": 9.49 if strict else 9.5}
    assert propose(laws, specs, values) == ("feasible", expected, [])
    assert preflight(laws, specs, values)[0].data["suggestion"] == expected
    assert laws.accepts(merge_params(specs, expected))
    assert propose(laws, specs, values | expected) == ("feasible", {}, [])
    assert values == {"span": 105, edge: 10, "pitch": 10}


def test_change_fewer_controls_even_when_two_much_smaller_adjustments_exist():
    specs = {"base": slider(0, 9, 10), "left": slider(0, 0, 1000), "right": slider(0, 0, 1000)}
    laws = parse_laws({"require": {"a": "base + left >= 10 * mm", "b": "base + right >= 10 * mm"}}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == ("feasible", {"base": 10}, [])


def test_joint_repair_minimizes_total_relative_movement_then_the_largest_one():
    specs = {"a": slider(1, 1, 5), "b": slider(1, 1, 6)}
    laws = parse_laws({"require": {"fit": "a + b >= 9 * mm"}}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == ("feasible", {"a": 3, "b": 6}, [])
    specs["a"]["max"] = 6
    assert propose(laws, specs, merge_params(specs, {})) == ("feasible", {"a": 4.5, "b": 4.5}, [])


@pytest.mark.parametrize(("goal", "expected"), [
    (("pitch", "max"), {"edge": 2, "pitch": 10.3}),
    (("pitch", "min"), {"pitch": 8}),
    (("edge", "max"), {"edge": 12, "pitch": 9.3}),
    (("spares", "min"), {"spares": 1}),
])
def test_planning_optimizes_the_goal_then_minimizes_disturbance_even_from_a_valid_design(goal, expected):
    specs = {"span": slider(20, 105, 250, provenance="measured"), "edge": slider(2, 10, 12),
             "pitch": slider(8, 9.5, 12), "spares": slider(1, 4, 8, unit="count")}
    laws = parse_laws({"require": {"fit": "edge + 10 * pitch <= span"}}, specs)
    values = merge_params(specs, {})
    status, changes, conflicts = propose(laws, specs, values, objective=goal)
    assert (status, changes, conflicts) == ("feasible", expected, [])
    assert laws.accepts(merge_params(specs, changes))
    assert propose(laws, specs, values | changes, objective=goal) == ("feasible", {}, [])


@pytest.mark.parametrize("goal", [("span", "min"), ("depth", "max"), ("pitch", "low"), ("unknown", "min")])
def test_planning_rejects_non_style_or_unbounded_or_invalid_goals(goal):
    specs = {"span": slider(20, 105, 250, provenance="measured"), "pitch": slider(8, 10, 12),
             "depth": {"default": 7, "unit": "mm", "provenance": "style"}}
    laws = parse_laws({"require": {"fit": "pitch < span"}}, specs)
    with pytest.raises(ValueError, match="bounded style parameter"):
        propose(laws, specs, merge_params(specs, {}), objective=goal)


def test_strict_goal_and_narrow_interval_keep_exact_constraints():
    specs = {"width": slider(2, 4, 12)}
    values = merge_params(specs, {})
    laws = parse_laws({"require": {"room": "width < 10 * mm"}}, specs)
    assert propose(laws, specs, values, objective=("width", "max")) == ("feasible", {"width": 9.99}, [])
    narrow = parse_laws({"require": {"small": "width > 4.00001 * mm", "big": "width < 4.00002 * mm"}}, specs)
    status, changes, conflicts = propose(narrow, specs, values)
    assert status == "feasible" and not conflicts
    assert 4.00001 < changes["width"] < 4.00002
    assert narrow.accepts(merge_params(specs, changes))


def test_exact_formula_range_does_not_guarantee_rounded_cad_inputs():
    specs = {"width": slider(50, 75, 100)}
    laws = parse_laws({"derive": {"pitch": "width / 3"}, "require": {"fit": "3 * pitch == width"}}, specs)
    good, = preflight(laws, specs, {"width": 75})
    assert good.data["range"] == "holds" and good.data["range_scope"] == "exact_arithmetic"
    assert good.data["arithmetic_met"] and good.data["cad_inputs_met"]
    assert "exact formula" in good.message and "only at the current settings" in good.message
    bad, = preflight(laws, specs, {"width": 76})
    assert bad.status == "fail" and bad.data["arithmetic_met"] and not bad.data["current_met"]
    assert not bad.data["cad_inputs_met"] and bad.data["cad_precision"] is False
    assert bad.data["suggestion"] == {"width": 75.99}
    assert laws.accepts(merge_params(specs, bad.data["suggestion"]))
    specs["width"]["provenance"] = "measured"
    assert propose(laws, specs, {"width": 76}) == ("unknown", {}, [])


def test_assumed_worst_offsets_bind_proof_and_adjust_only_nominal_styles():
    specs = {"width": slider(40, 52, 60), "wall": slider(1, 2, 3, provenance="calibrated"),
             "item": slider(30, 48, 60, provenance="measured")}
    values = merge_params(specs, {})

    def check(tolerances):
        laws = parse_laws({"derive": {"inside": "width - 2 * wall"},
                           "require": {"room": "inside >= item"}, "tolerances": tolerances}, specs)
        return preflight(laws, specs, values)[0]

    evidence = check({"width": 0.1, "wall": 0.05, "item": 0.05})
    assert evidence.status == "fail" and evidence.data["expression"] == "inside >= item"
    assert evidence.data["worst_offsets"] == {"width": -0.1, "wall": 0.05, "item": 0.05}
    assert "assumed tolerances" in evidence.message and "wall +0.05 mm" in evidence.message
    assert evidence.data["cad_inputs_scope"] == "nominal" and evidence.data["cad_inputs_met"]
    assert "arithmetic only" in evidence.message and "Nominal CAD inputs pass" in evidence.message
    assert (evidence.data["left"], evidence.data["right"]) == (47.8, 48.05)
    assert evidence.data["suggestion"] == {"width": 52.25}
    other = check({"width": 0.2, "item": 0.05})
    assert other.data["left"] == evidence.data["left"]
    assert other.data["target_sha256"] != evidence.data["target_sha256"]
    reversed_order = check({"wall": 0.05, "item": 0.05, "width": 0.1})
    assert reversed_order.data["target_sha256"] == evidence.data["target_sha256"]


def test_exact_input_does_not_force_an_arbitrary_change_at_a_separate_strict_limit():
    specs = {"width": slider(1, 3, 12), "depth": slider(1, 3, 12)}
    laws = parse_laws({"require": {"fit": "width == 4.123456789 * mm", "room": "depth > 6 * mm"}}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == (
        "feasible", {"width": 4.123456789, "depth": 6.01}, [])


def test_cad_precision_retry_cannot_be_spent_on_unrelated_cheaper_sliders():
    specs = {"width": slider(50, 76, 100), "height": slider(0, 50, 1000)}
    laws = parse_laws({"derive": {"pitch": "width / 3"},
                       "require": {"fit": "3 * pitch == width", "height_min": "height >= 1 * mm"}}, specs)
    values = merge_params(specs, {})
    assert propose(laws, specs, values) == ("feasible", {"width": 75.99}, [])


def test_joint_search_includes_sliders_after_the_first_dozen():
    specs = {f"gap{i}": slider(0, 0, 10) for i in range(16)}
    specs["last"] = slider(0, 0, 20)
    laws = parse_laws({"require": {"space": " + ".join(specs) + " >= 10 * mm"}}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == ("feasible", {"last": 10}, [])
