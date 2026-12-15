"""Check declared dimensions in the worker, before executing model code.

For one affine predicate the extrema on an independent slider box are exact,
including integral count endpoints. Joint repair is a different question. Use
bounded SMT on the conjunction, then recheck a proposed edit in the same exact
decimal semantics the next build uses. No inference about a solid happens here.
"""

from __future__ import annotations

import hashlib
import json
import logging
import math
import operator
from fractions import Fraction
from time import monotonic

from hotend_fit.laws import Affine, Laws, Rule

from .base import ERROR, FAIL, PASS, WARN, WARNING, CheckResult

_MOVES = {"<": operator.lt, "<=": operator.le, "==": operator.eq,
          ">=": operator.ge, ">": operator.gt}
_TIMEOUT_MS = 1000


def _names(rule: Rule) -> list[str]:
    return sorted(rule.left.coeffs.keys() | rule.right.coeffs.keys())


def _digest(laws: Laws, name: str, specs: dict) -> str:
    # Bind the expanded arithmetic, including the units and type of each input.
    # The source label and spelling alone cannot detect edits to a derivation.
    def terms(side: Affine):
        return [side.unit, str(side.constant),
                [(k, specs[k]["unit"], str(v)) for k, v in sorted(side.coeffs.items())]]

    rule = laws.rules[name]
    formulas = [(d, terms(laws.derived[d])) for d in laws.dependencies[name]]
    target = [terms(rule.left), rule.op, terms(rule.right), formulas]
    return hashlib.sha256(json.dumps(target, separators=(",", ":")).encode()).hexdigest()


def _variable(spec: dict) -> bool:
    return (spec["provenance"] == "style" and "min" in spec and "max" in spec
            and spec["min"] < spec["max"])


def _range(rule: Rule, specs: dict, values: dict) -> tuple[str, dict]:
    low, high = {}, {}
    for name in _names(rule):
        spec = specs[name]
        if not _variable(spec):
            continue
        weight = rule.left.coeffs.get(name, 0) - rule.right.coeffs.get(name, 0)
        if weight:
            a, b = spec["min"], spec["max"]
            low[name], high[name] = (a, b) if weight > 0 else (b, a)
    if not low:
        varies = any(_variable(specs[n]) for n in _names(rule))
        return ("holds" if varies and rule.holds(values) else "fixed"), {}
    for extreme in (low, high):
        if not rule.holds({**values, **extreme}):
            return "counterexample", extreme
    return "holds", {}


def _nearer(laws: Laws, specs: dict, values: dict, changes: dict, deadline: float) -> dict:
    """Pull a feasible point toward the original design, one coordinate at a time.

    Linear constraints cut each axis to an interval. Try the original value, then
    the nearest limiting boundary, then a simple decimal inside a strict bound.
    Only retain fully replayed improvements. This is not a global optimum.
    """
    trial = {**values, **changes}
    for name in changes:
        if monotonic() >= deadline:
            break
        original = values[name]
        keep = trial[name]
        trial[name] = original
        if laws.accepts(trial):
            continue
        direction = 1 if keep > original else -1
        origin = Fraction(str(original))
        distance = Fraction(0)
        for rule in laws.rules.values():
            if rule.holds(trial):
                continue
            slope = rule.left.coeffs.get(name, 0) - rule.right.coeffs.get(name, 0)
            if slope:
                delta = (rule.right.evaluate(trial) - rule.left.evaluate(trial)) / slope
                distance = max(distance, direction * delta)
        edge = origin + direction * distance
        unit = specs[name]["unit"]
        scale = {"count": 1, "ratio": 1000}.get(unit, 100)
        inside = direction * (math.floor(direction * edge * scale) + 1)
        trial[name] = keep
        for candidate in (edge, Fraction(inside, scale)):
            if unit == "count" and candidate.denominator != 1:
                continue
            new = int(candidate) if unit == "count" else float(candidate)
            if (min(original, keep) <= new <= max(original, keep)
                    and laws.accepts({**trial, name: new})):
                trial[name] = new
                break
    return {k: trial[k] for k in changes if trial[k] != values[k]}


def _repair(laws: Laws, specs: dict, values: dict) -> tuple[str, dict, list[str]]:
    """Compute a feasible set of slider edits or identify a conflicting subset.

    The solver only sees typed coefficients and generated symbols. It never
    receives a model script, user-provided solver syntax or a command line.
    """
    try:
        import z3
    except (ImportError, OSError):
        return "unknown", {}, []

    try:
        ctx = z3.Context()
        solver = z3.Solver(ctx=ctx)
        deadline = monotonic() + _TIMEOUT_MS / 1000
        names = {name for rule in laws.rules.values() for name in _names(rule)}
        sliders = sorted(n for n in names if _variable(specs[n]))

        def real(n):
            # Z3 numerals must also work for inputs printed with a base-10 exponent.
            return z3.RealVal(str(Fraction(str(n))), ctx=ctx)

        vars_ = {}
        for i, name in enumerate(sliders):
            spec = specs[name]
            constructor = z3.Int if spec["unit"] == "count" else z3.Real
            x = constructor(f"x{i}", ctx=ctx)
            solver.add(x >= real(spec["min"]), x <= real(spec["max"]))
            vars_[name] = x

        def expr(side: Affine):
            out = real(side.constant)
            for name, factor in side.coeffs.items():
                x = vars_[name] if name in vars_ else real(values[name])
                out = out + real(factor) * x
            return out

        tags = {}
        for i, (name, rule) in enumerate(laws.rules.items()):
            tag = z3.Bool(f"r{i}", ctx=ctx)
            tags[str(tag)] = name
            solver.assert_and_track(_MOVES[rule.op](expr(rule.left), expr(rule.right)), tag)

        def solve(*extra):
            remaining = int(1000 * (deadline - monotonic()))
            if remaining <= 0:
                return z3.unknown
            solver.set(timeout=remaining, rlimit=250_000)
            return solver.check(*extra)

        status = solve()
        if status == z3.unsat:
            return "infeasible", {}, sorted(tags[str(tag)] for tag in solver.unsat_core())
        if status != z3.sat:
            return "unknown", {}, []

        # Prefer a single slider change over an arbitrary new layout. Never
        # round a rational proposal and present it without checking the result.
        def candidate():
            model = solver.model()
            changes = {}
            for name, x in vars_.items():
                value = model.eval(x, model_completion=True)
                new = value.as_long() if z3.is_int_value(value) else float(value.as_fraction())
                spec = specs[name]
                if not math.isfinite(new) or not spec["min"] <= new <= spec["max"]:
                    return {}
                if new != values[name]:
                    changes[name] = new
            trial = {**values, **changes}
            return changes if laws.accepts(trial) else {}

        best = candidate()
        if len(best) != 1:
            keep = {key: x == real(values[key]) for key, x in vars_.items()}
            for changed in sliders[:12]:
                status = solve(*(k for name, k in keep.items() if name != changed))
                if status == z3.unknown:
                    break
                if status == z3.sat and (one := candidate()):
                    best = one
                    break
        best = _nearer(laws, specs, values, best, deadline)
        return ("feasible" if best else "unknown"), best, []
    except (z3.Z3Exception, OverflowError, ValueError, ArithmeticError):
        logging.getLogger(__name__).warning("Dimension solver did not finish", exc_info=True)
        return "unknown", {}, []


def _setting(values: dict, specs: dict) -> str:
    return ", ".join(f"{n}={v} {specs[n]['unit']}" for n, v in values.items())


def preflight(laws: Laws, specs: dict, values: dict) -> list[CheckResult]:
    """Return evidence for each expression, with fixed inputs held at their current values."""
    computed = laws.dimensions(values)
    failed = any(not rule.holds(values) for rule in laws.rules.values())
    repair, suggestion, conflict = _repair(laws, specs, values) if failed else ("", {}, [])
    rows = []
    for name, rule in laws.rules.items():
        left, right = rule.left.evaluate(values), rule.right.evaluate(values)
        arithmetic = rule.holds(values)
        cad = laws.cad_rules.get(name)
        lost = arithmetic and cad is not None and not cad.holds(computed)
        met = arithmetic and not lost
        unit = rule.left.unit
        status, witness = _range(rule, specs, values)
        data = {"law": name, "expression": rule.text, "unit": unit,
                "left": float(left), "right": float(right), "current_met": met,
                "left_exact": str(left), "right_exact": str(right),
                "params": _names(rule), "target_sha256": _digest(laws, name, specs),
                "scope": "dimension_expression", "range": status,
                "varying": [n for n in _names(rule) if _variable(specs[n])]}
        level = PASS
        message = f"{name}: {rule.text}. "
        if lost:
            level = FAIL
            data.update(cad_precision=False, range="unknown")
            message += "Rounding a derived CAD input breaks this rule. Adjust the inputs or formula."
        elif not met:
            level = FAIL
            a, b = str(float(left)), str(float(right))
            if a == b and left != right:
                a, b = str(left), str(right)
            message += f"Current values fail ({a} {rule.op} {b} {unit}). "
            data["range"] = "counterexample" if repair == "feasible" else repair
            data["witness"] = {n: values[n] for n in data["params"]}
            if suggestion:
                data["suggestion"] = suggestion
                message += f"Try {_setting(suggestion, specs)}. Rules checked, geometry still unbuilt."
            elif conflict:
                data["conflict"] = conflict
                message += ("No permitted slider combination satisfies "
                            + ", ".join(conflict) + " with the fixed inputs.")
            else:
                message += "No verified slider suggestion is available."
        elif witness:
            level = WARN
            data["witness"] = witness
            message += f"Fits the rule now. Some settings fail, including {_setting(witness, specs)}."
        elif status == "holds":
            message += "Holds throughout the declared design slider ranges with other inputs fixed."
        else:
            message += "Holds with the current fixed inputs."
        rows.append(CheckResult("design_laws", level, WARNING if level == WARN else ERROR,
                                message, data=data))
    return rows
