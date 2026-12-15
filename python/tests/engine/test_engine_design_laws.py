"""Dimension guarantees are checked before script execution and independently of CAD."""

import pytest
from conftest import X2D_CONTEXT, build_request, prepare_job, run_worker

from hotend_engine.checks import design_laws
from hotend_engine.checks.design_laws import preflight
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
