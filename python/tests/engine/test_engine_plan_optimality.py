"""Compare dimension proposals to exhaustive search, independently of the rule evaluator."""

import operator
import random
from fractions import Fraction
from itertools import product

from hotend_engine.checks.design_laws import propose
from hotend_fit.laws import parse_laws

OPS = {"<": operator.lt, ">": operator.gt, "<=": operator.le, ">=": operator.ge, "==": operator.eq}
SPECS = {name: {"min": low, "max": high, "unit": "count", "provenance": "style"}
         for name, low, high in [("x", 0, 4), ("y", 1, 6), ("z", 1, 4)]}
GRID = list(product(*(range(s["min"], s["max"] + 1) for s in SPECS.values())))


def rank(point, start, goal):
    target = goal[0] if goal else None
    primary = point[target] * (1 if goal[1] == "min" else -1) if goal else 0
    movement = [Fraction(abs(point[key] - start[key]), s["max"] - s["min"])
                for key, s in SPECS.items() if key != target]
    return primary, sum(v > 0 for v in movement), sum(movement), max(movement)


def test_three_sliders_match_exhaustive_search_with_and_without_a_goal():
    rng = random.Random(6312)
    seen = set()
    for _ in range(300):
        start = dict(zip(SPECS, rng.choice(GRID), strict=True))
        rules = [(rng.randint(-3, 3), rng.randint(-3, 3), rng.randint(-3, 3),
                  rng.choice(list(OPS)), rng.randint(-10, 22)) for _ in range(rng.randint(1, 3))]
        formulas = {f"r{i}": f"{a}*x+{b}*y+{c}*z {op} {k}"
                    for i, (a, b, c, op, k) in enumerate(rules)}
        laws = parse_laws({"require": formulas}, SPECS)
        goal = rng.choice([None, None, None, ("x", "min"), ("z", "max")])
        valid = [dict(zip(SPECS, (x, y, z), strict=True)) for x, y, z in GRID
                 if all(OPS[op](a*x + b*y + c*z, k) for a, b, c, op, k in rules)]
        status, changes, conflicts = propose(laws, SPECS, start, objective=goal)
        if not valid:
            assert status == "infeasible" and conflicts and not changes, formulas
            seen.add("conflict")
            continue
        actual = start | changes
        assert status == "feasible" and actual in valid and not conflicts, formulas
        assert all(type(v) is int and v != start[key] for key, v in changes.items())
        assert rank(actual, start, goal) == min(rank(point, start, goal) for point in valid), (
            formulas, start, goal, actual)
        seen.add("repair" if changes else "unchanged")
    assert seen == {"conflict", "repair", "unchanged"}


def test_adverse_offsets_match_all_corners_including_shared_and_opposing_terms():
    rng = random.Random(20261214)
    names = "abcde"
    specs = {name: {"unit": "mm"} for name in names}
    bounds = dict(zip(names, (0.1, 0.3, 0.15, 0.25, 0.05), strict=True))
    errors = [(-Fraction(str(d)), Fraction(str(d))) for d in bounds.values()]
    for trial in range(256):
        centers = [rng.randrange(20, 300) for _ in names]
        weights = [rng.choice([-5, -4, -3, -2, -1, 1, 2, 3, 4, 5]) for _ in names]
        cut = sum(a * b for a, b in zip(centers, weights)) + rng.randrange(-12, 13) / 2
        sign = ("<", "<=", ">", ">=")[trial % 4]
        # Repeated inputs on both sides must share the same manufacturing error.
        lhs = " + ".join(f"({w} * {n})" for n, w in zip(names, weights))
        laws = parse_laws({"derive": {"shifted": lhs + " + a + b"}, "tolerances": bounds,
                           "require": {"gap": f"shifted {sign} {cut} * mm + a + b"}}, specs)
        corners = []
        for delta in product(*errors):
            actual = sum(w * (value + offset) for w, value, offset in zip(weights, centers, delta))
            corners.append(OPS[sign](actual, cut))
        assert laws.rules["gap"].holds(dict(zip(names, centers))) == all(corners), trial
