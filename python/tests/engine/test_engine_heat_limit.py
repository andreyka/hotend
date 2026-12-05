"""The heat limit through the engine: a block of round sizes whose stand keeps its shape where
it is used, built in four materials and places. Met on a guess indoors (assumed, so said as
an assumption), met at an equal figure, NOT met in a car (a warning: the version is kept),
and TPU not checkable. Invented shapes and numbers only."""

from __future__ import annotations

import json

import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

BLOCK = '''from build123d import *

PARAMS = {}
CONTRACT = {"name": "stand", "parts": ["stand"], "requirements": [%s]}
USE = {"kind": "stand", "characteristics": [
    {"id": "takes_heat", "what": "Keeps its shape where it is used", "feature": "block",
     "proof": {"requirement": "heat"}}]}


def build(p, ctx):
    return {"stand": Box(40, 30, 10)}
'''

CASES = {
    # name: (material id, family, place, place_from)
    "pla_indoors": ("pla-basic", "PLA", "indoors", "assumed"),
    "abs_dashboard": ("abs-basic", "ABS", "car_dashboard", "said"),
    "pla_car": ("pla-basic", "PLA", "car_cabin", "said"),
    "tpu": ("tpu-95a", "TPU", "indoors", "said"),
    "pla_window": ("pla-basic", "PLA", "sunny_window", "said"),
}


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("heat_limit")
    specs = {}
    for name, (material, family, place, place_from) in CASES.items():
        request = build_request(checks={**ASKED_CHECKS})
        request["context"]["material"] = {"id": material, "family": family}
        job = prepare_job(root / name, request)
        heat = {"id": "heat", "kind": "heat_limit", "place": place, "place_from": place_from,
                "provenance": "guessed"}
        (job / "model.py").write_text(BLOCK % json.dumps(heat), encoding="utf-8")
        specs[name] = (job, False)
    return run_all(specs)


def _parts(result):
    row = next(c for c in result["checks"] if c["id"] == "contract")
    takes = next(r for r in result["use_brief"]["characteristics"] if r["id"] == "takes_heat")
    return row, takes, {c["id"]: c for c in result["use_brief"]["caveats"]}


def test_met_indoors_rests_on_guesses_and_says_the_assumed_place(jobs):
    result = jobs["pla_indoors"].result
    assert result["status"] == "ok", result.get("error")
    row, takes, caveats = _parts(result)
    assert row["status"] == "pass" and row["data"]["met"] is True
    heat = row["data"]["heat"]
    assert (heat["family"], heat["limit_c"], heat["place_peak_c"]) == ("PLA", 50, 30)
    assert heat["limit_source"] is None and heat["place_from"] == "assumed"
    assert "a guess:" in row["message"] and "(assumed)" in row["message"]
    assert takes["state"] == "on_guess"
    assert takes["next"] == "tell the maker that indoors is assumed; they can name another place"
    assert caveats["place_heat"]["answer"] == "accepted"
    assert caveats["place_heat"]["what"] == "Where it is used: indoors"
    assert result["questions"] == []


def test_an_equal_figure_counts_as_met(jobs):
    row, takes, caveats = _parts(jobs["abs_dashboard"].result)
    assert row["data"]["heat"]["limit_c"] == row["data"]["heat"]["place_peak_c"] == 90
    assert row["data"]["met"] is True and takes["state"] == "on_guess"
    assert "place_heat" not in caveats


def test_not_met_in_a_car_warns_and_keeps_the_version(jobs):
    result = jobs["pla_car"].result
    assert result["status"] == "ok", result.get("error")
    row, takes, _ = _parts(result)
    assert row["data"]["met"] is False and row["status"] == "warn"
    assert "is NOT met" in row["message"] and "does NOT keep its shape in a car" in row["message"]
    assert takes["state"] == "not_met"
    assert takes["next"].startswith("choose a material that takes the heat in a car")


def test_pla_behind_a_sunny_window_is_not_met(jobs):
    row, takes, _ = _parts(jobs["pla_window"].result)
    heat = row["data"]["heat"]
    assert (heat["limit_c"], heat["place_peak_c"]) == (50, 55)
    assert row["data"]["met"] is False and row["status"] == "warn"
    assert "does NOT keep its shape behind a sunny window" in row["message"]
    assert takes["state"] == "not_met"


def test_tpu_cannot_be_checked_with_its_reason(jobs):
    row, takes, _ = _parts(jobs["tpu"].result)
    assert row["data"]["met"] is None and row["status"] == "skipped"
    assert "limit_c" not in row["data"]["heat"]
    assert takes["state"] == "cannot_check"
    assert takes["next"].startswith("TPU is soft at room temperature")
