"""Keep simple design decisions independent of the optional solve at run time."""

import builtins
import sys

import pytest

from hotend_engine.checks.design_laws import preflight, propose
from hotend_engine.model import merge_params
from hotend_fit.laws import parse_laws


def slider(value, unit="mm", source="style"):
    return {"default": value, "min": 0, "max": 20, "unit": unit, "provenance": source}


@pytest.fixture
def no_solver_import(monkeypatch):
    """An eager import here would hide the cost of starting a fresh worker."""
    original = builtins.__import__

    def check(name, *args, **kwargs):
        if name == "z3":
            pytest.fail("a direct bound should not import Z3")
        return original(name, *args, **kwargs)

    monkeypatch.setattr(builtins, "__import__", check)


def test_endpoint_and_fixed_targets_do_not_need_search(no_solver_import):
    specs = {"wall": slider(3), "item": slider(6, source="measured")}
    values = merge_params(specs, {})
    laws = parse_laws({"require": {"room": "wall >= 1 * mm"}}, specs)
    row, = preflight(laws, specs, values)
    assert row.status == "warn" and row.data["witness"] == {"wall": 0}
    assert propose(laws, specs, values, objective=("wall", "max")) == ("feasible", {"wall": 20}, [])
    fixed = parse_laws({"require": {"room": "item + wall <= wall + 4 * mm"}}, specs)
    assert propose(fixed, specs, values) == ("infeasible", {}, ["room"])


@pytest.mark.parametrize(("goal", "expected"), [
    (None, 12.2),
    (("width", "min"), 12.2),
    (("width", "max"), 18.9),
])
def test_closed_edges_replay_worst_offsets_without_search(no_solver_import, goal, expected):
    specs = {"width": slider(10), "wall": slider(2, source="calibrated"),
             "item": slider(8, source="measured")}
    laws = parse_laws({
        "derive": {"inside": "width - 2 * wall"},
        "tolerances": {"width": 0.1, "wall": 0.05},
        "require": {"fits": "item <= inside", "outside": "width <= 19 * mm"},
    }, specs)
    values = merge_params(specs, {})
    status, updates, conflict = propose(laws, specs, values, objective=goal)
    assert (status, updates, conflict) == ("feasible", {"width": expected}, [])
    assert laws.accepts({**values, **updates})
    assert values == {"width": 10, "wall": 2, "item": 8}


def test_integer_edits_stay_integral_without_search(no_solver_import):
    specs = {"cells": slider(3, "count")}
    values = merge_params(specs, {})
    laws = parse_laws({"require": {"fit": "2 * cells == 8"}}, specs)
    updates = propose(laws, specs, values)[1]
    assert updates == {"cells": 4} and type(updates["cells"]) is int


@pytest.mark.parametrize("rules", [
    {"fit": "2 * cells == 7"},
    {"fit": "cells + spares >= 9"},
    {"fit": "cells >= 7", "over": "cells <= 6"},
    {"fit": "cells > 5"},
])
def test_absent_solver_does_not_guess_a_joint_or_strict_solution(monkeypatch, rules):
    monkeypatch.setitem(sys.modules, "z3", None)
    specs = {"cells": slider(3, "count"), "spares": slider(2, "count")}
    laws = parse_laws({"require": rules}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == ("unknown", {}, [])


def test_exact_edge_is_rejected_if_derived_cad_inputs_would_round_wrong(monkeypatch):
    monkeypatch.setitem(sys.modules, "z3", None)
    specs = {"width": slider(7)}
    laws = parse_laws({"derive": {"pitch": "width / 3"},
                       "require": {"space": "width >= 8 * mm", "fit": "3 * pitch == width"}}, specs)
    assert not laws.accepts({"width": 8})
    assert propose(laws, specs, merge_params(specs, {})) == ("unknown", {}, [])


def test_moving_a_different_control_may_improve_the_objective():
    specs = {"width": slider(10), "wall": slider(2)}
    laws = parse_laws({"require": {"gap": "width - 2 * wall >= 7 * mm", "skin": "wall >= 1 * mm"}}, specs)
    status, updates, _ = propose(laws, specs, merge_params(specs, {}), objective=("width", "min"))
    assert status == "feasible" and updates == {"width": 9, "wall": 1}



def test_direct_count_must_survive_numeric_replay():
    specs = {"cells": {**slider(3, "count"), "max": 2**54}}
    laws = parse_laws({"require": {"fit": "cells == 9007199254740993"}}, specs)
    assert propose(laws, specs, merge_params(specs, {})) == ("unknown", {}, [])


def test_unrepresentable_endpoint_does_not_mask_an_interior_solution():
    specs = {"width": {**slider(1), "max": 1e100}}
    laws = parse_laws({"require": {"cap": "width <= 12 * mm"}}, specs)
    answer = propose(laws, specs, merge_params(specs, {}), objective=("width", "max"))
    assert answer == ("feasible", {"width": 12}, [])
