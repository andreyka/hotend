"""Design studies and the independent measurement of a built part."""

from itertools import product

import pytest
from conftest import build_request, prepare_job, run_worker

from hotend_engine.errors import ModelError
from hotend_engine.model import law_params, load_model
from hotend_engine.planning import solve_dimensions
from hotend_engine.request import PlanRequest
from hotend_fit.laws import parse_laws

SIZES = """
PARAMS = {
    "width": {"default": 72, "min": 50, "max": 110, "provenance": "style"},
    "wall": {"default": 2, "min": 1, "max": 3, "provenance": "calibrated"},
    "item": {"default": 65, "min": 5, "max": 80, "provenance": "measured"},
}
LAWS = {
    "derive": {"inside": "width - 2 * wall"},
    "tolerances": {"wall": 0.05, "item": 0.2, "width": 0.1},
    "require": {"room": "inside >= item", "outer": "width <= 90 * mm"},
}
"""
BOX = SIZES + """
from build123d import Box
CONTRACT = {"protocol":0, "name":"Insert","parts":["insert"],"requirements":[
    {"kind":"dimension","id":"span","name":"Length","axis":"x","part":"insert",
     "params":["width"],"value":72,"tolerance":0.1,"provenance":"measured"}]}
def build(p, ctx):
    return {"insert": Box(p.width, 20, 10)}
"""


def submit(path, source, request):
    job = prepare_job(path / "job", request)
    (job / "model.py").write_text(source)
    run = run_worker(job)
    assert run.returncode == 0, run.stderr
    return run


def plan(**options):
    return {"op": "plan", "protocol": 0, "sizes_only": True,
            "adjust": ["width"], "goal": "min", **options}


def test_plan_before_code_keeps_room_at_all_eight_tolerance_corners(tmp_path):
    run = submit(tmp_path, SIZES, plan())
    assert run.result["status"] == "ok", run.result
    assert run.result["params"] == {"width": 69.4, "wall": 2, "item": 65}
    assert run.files() == {"model.py", "request.json", "result.json"}
    room, outside = run.checks("design_laws")
    assert room["data"]["worst_offsets"] == {"width": -0.1, "item": 0.2, "wall": 0.05}
    assert outside["data"]["worst_offsets"] == {"width": 0.1}
    for dw, dt, di in product((-0.1, 0.1), (-0.05, 0.05), (-0.2, 0.2)):
        assert run.result["params"]["width"] + dw - 2 * (2 + dt) >= 65 + di - 1e-12
    path = tmp_path / "job" / "model.py"
    with pytest.raises(ModelError):
        load_model(path)
    model = load_model(path, declarations_only=True)
    assert law_params(model, run.result["params"]).inside == pytest.approx(65.4)


def test_plan_maximum_never_executes_the_model(tmp_path):
    run = submit(tmp_path, 'raise RuntimeError("executed")\n' + BOX, plan(goal="max", sizes_only=False))
    assert run.result["status"] == "ok", run.result
    assert run.result["params"]["width"] == 89.9


def test_nominal_fit_cannot_hide_incompatible_tolerances(tmp_path):
    run = submit(tmp_path, SIZES.replace("90 * mm", "69.4 * mm"), plan())
    assert run.result["status"] == "model_error"
    assert run.result["error"]["type"] == "PlanError"
    assert all(word in run.result["error"]["message"] for word in ("room", "outer"))


def test_unselected_and_saved_sliders_cannot_be_silently_adjusted(tmp_path):
    saved = {"wall": {"value": 2.5, "default": 2, "label": "wall", "unit": "mm", "provenance": "style"}}
    file = tmp_path / "model.py"
    file.write_text(SIZES.replace("calibrated", "style"))
    model = load_model(file, declarations_only=True)

    def solve(**kw):
        return solve_dimensions(model, PlanRequest(**plan(**kw)))[0]

    assert solve().width == 69.4
    assert solve(saved_parameters=saved).width == 70.4
    assert solve(adjust=["width", "wall"]).width == 67.4
    with pytest.raises(ValueError, match="saved adjustment"):
        solve(adjust=["width", "wall"], saved_parameters=saved)
    for names in (["item"], ["unknown"], ["width", "width"]):
        with pytest.raises(ValueError):
            solve(adjust=names)
    for params in ({"width": 120}, {"wall": 1}, {"item": 1}, {"width": 65}):
        with pytest.raises(ValueError):
            solve(params=params)


def test_correlated_occurrences_of_one_input_share_one_error():
    spec = {"x": {"unit": "mm"}}
    laws = parse_laws({"tolerances": {"x": 0.2}, "derive": {"y": "2 * x"},
                       "require": {"gap": "y >= x + 3 * mm", "identity": "y == x + x"}}, spec)
    assert not laws.rules["identity"].offsets
    assert laws.rules["gap"].holds({"x": 3.2})
    assert not laws.rules["gap"].holds({"x": 3.19})


@pytest.mark.parametrize("key,delta,expr", [
    ("x", 0.2, "x == 3 * mm"), ("count", 1, "count >= 1"),
    ("x", -1, "x >= 1 * mm"), ("x", True, "x >= 1 * mm"),
    ("missing", 1, "x >= 1 * mm"), ("x", 1, "x >= x"),
])
def test_invalid_or_unused_error_bounds_fail_closed(key, delta, expr):
    with pytest.raises(ValueError):
        parse_laws({"tolerances": {key: delta}, "require": {"test": expr}},
                   {"x": {"unit": "mm"}, "count": {"unit": "count"}})


def test_solid_extent_catches_a_disconnected_width_even_below_report_precision(tmp_path):
    def build(path, expr):
        run = submit(tmp_path / path, BOX.replace("Box(p.width", "Box(" + expr),
                     build_request(checks={"enabled": True, "contract": True}))
        assert run.checks("design_laws")[0]["data"]["current_met"]
        return run

    good = build("good", "p.width + 0.1")
    assert good.result["status"] == "ok", good.result
    bad = build("bad", "72.10000001")
    assert bad.result["status"] == "check_error"
    row, = bad.checks("contract")
    assert row["status"] == "fail" and row["data"]["axis"] == "x"
    assert float(row["data"]["actual_decimal"]) > 72.1


def test_an_unspecified_dimension_is_still_unverified(tmp_path):
    run = submit(tmp_path, BOX.replace('"axis":"x",', ""),
                 build_request(checks={"enabled": True, "contract": True}))
    row, = run.checks("contract")
    assert row["data"].get("met") is None and "actual" not in row["data"]


def test_use_cannot_borrow_a_measurement_of_another_part(tmp_path):
    file = tmp_path / "model.py"
    file.write_text(BOX.replace('["insert"]', '["insert", "cap"]') + """
USE = {"kind":"other","purpose":"A protective cap", "characteristics":[
    {"id":"length","feature":"span","part":"cap","what":"The cap spans the gap",
     "proof":{"requirement":"span"}}]}
""")
    with pytest.raises(ModelError, match="different part"):
        load_model(file)


LAYOUT = """
PARAMS = {}
CONTRACT = {"name":"Spaced panels","parts":["base","cover"], "requirements":[
    {"kind":"position","id":"foot","part":"base","axis":"z","bound":"min","value":-3,"provenance":"measured"},
    {"kind":"dimension","id":"height","part":"base","name":"height","axis":"z","value":6,"provenance":"measured"},
    {"kind":"offset","id":"space","between":["base","cover"],"axis":"z",
     "bounds":["max","min"],"value":2,"provenance":"guessed"},
    {"kind":"position","id":"seat","part":"cover","axis":"z","bound":"min","value":5,"provenance":"measured"},
    {"kind":"wall_min","id":"rim","part":"cover","value":1,"provenance":"guessed"}]}
raise RuntimeError("model must never run")
"""


@pytest.mark.parametrize(("seat", "expected"), [(5, "pass"), (5.4, "warn"), (5.4000001, "conflict")])
def test_fixed_layout_closes_signed_stack_with_decimal_tolerance_and_no_geometry(tmp_path, seat, expected):
    source = LAYOUT.replace('"value":5', f'"value":{seat}')
    run = submit(tmp_path, source, plan(adjust=[], goal="nearest"))
    assert run.files() == {"model.py", "request.json", "result.json"}
    if expected == "conflict":
        assert run.result["status"] == "model_error"
        text = run.result["error"]["message"]
        assert "Incompatible" in text and all(s in text for s in ("foot", "seat", "height", "space"))
        return
    assert run.result["status"] == "ok", run.result
    (row,) = run.checks("layout")
    assert row["status"] == expected
    assert row["data"] == {"targets": ["foot", "height", "space", "seat"],
                           "nominal": expected == "pass", "excluded": 1}
    assert "Arithmetic only" in row["message"]


def test_layout_centers_are_midpoints_and_never_collapse_a_solid(tmp_path):
    # base.center is 0, so a negative center pitch puts the cover below its own lower bound.
    source = LAYOUT.replace('"max","min"', '"center","center"').replace('"value":2', '"value":-2')
    run = submit(tmp_path, source, plan(adjust=[], goal="nearest"))
    assert "Incompatible" in run.result["error"]["message"]


@pytest.mark.parametrize(("source", "opts"), [
    (SIZES, {}), (LAYOUT, {"sizes_only": False}), (LAYOUT, {"goal": "min"}),
    (LAYOUT, {"params": {"width": 1}}), ('PARAMS={}\nCONTRACT={"name":"empty","parts":["p"]}', {}),
])
def test_layout_rejects_inapplicable_or_ambiguous_studies(tmp_path, source, opts):
    run = submit(tmp_path, source, {**plan(adjust=[], goal="nearest"), **opts})
    assert run.result["status"] == "model_error"
