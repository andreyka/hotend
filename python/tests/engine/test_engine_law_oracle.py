"""Differential check of range evidence and Z3 against independent integer enumeration."""

import operator
import random
from itertools import product

from hotend_engine.checks.design_laws import preflight
from hotend_fit.laws import parse_laws

OPS = {">": operator.gt, "<": operator.lt, "==": operator.eq, "<=": operator.le, ">=": operator.ge}
GRID = list(product(range(1, 7), repeat=2))


def solutions(relations):
    return {(x, y) for x, y in GRID
            if all(OPS[op](a * x + b * y, c) for a, b, op, c in relations)}


def test_count_suggestions_conflicts_and_range_claims_agree_with_enumeration():
    rng = random.Random(1943)
    specs = {name: {"provenance": "style", "unit": "count", "min": 1, "max": 6, "default": 3}
             for name in ("columns", "rows")}
    values = {"columns": 3, "rows": 3}
    seen = set()
    for _ in range(350):
        relations = {f"r{i}": (rng.randint(-3, 3), rng.randint(-3, 3),
                                rng.choice(list(OPS)), rng.randint(-12, 14))
                     for i in range(rng.randint(1, 4))}
        formulas = {key: f"{a} * columns + {b} * rows {op} {c}"
                    for key, (a, b, op, c) in relations.items()}
        valid = solutions(relations.values())
        laws = parse_laws({"require": formulas}, specs)
        checks = preflight(laws, specs, values)
        failed = [c.data for c in checks if c.status == "fail"]
        assert bool(failed) == ((3, 3) not in valid), formulas
        if not failed:
            seen.add("current")
            for check in checks:
                allowed = solutions([relations[check.data["law"]]])
                assert (check.status == "pass") == (len(allowed) == len(GRID)), formulas
                if check.status == "warn":
                    point = values | check.data["witness"]
                    assert (point["columns"], point["rows"]) not in allowed, formulas
        elif valid:
            seen.add("suggestion")
            point = values | failed[0]["suggestion"]
            assert (point["columns"], point["rows"]) in valid, formulas
        else:
            seen.add("conflict")
            assert failed[0]["range"] == "infeasible", formulas
            assert not solutions([relations[key] for key in failed[0]["conflict"]]), formulas
    assert seen == {"current", "suggestion", "conflict"}
