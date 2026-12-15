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
    if rule.offsets:
        target.append([(key, str(value)) for key, value in sorted(rule.offsets.items())])
    return hashlib.sha256(json.dumps(target, separators=(",", ":")).encode()).hexdigest()


def _variable(spec: dict) -> bool:
    return (spec["provenance"] == "style" and "min" in spec and "max" in spec
            and spec["min"] < spec["max"])


def _slopes(rule: Rule, specs: dict) -> dict[str, Fraction]:
    """Net changes in left minus right, allowing only the editable inputs."""
    return {n: weight for n in _names(rule) if _variable(specs[n])
            and (weight := rule.left.coeffs.get(n, 0) - rule.right.coeffs.get(n, 0))}


def _range(rule: Rule, specs: dict, values: dict) -> tuple[str, dict]:
    low, high = {}, {}
    for name, weight in _slopes(rule, specs).items():
        a, b = specs[name]["min"], specs[name]["max"]
        low[name], high[name] = (a, b) if weight > 0 else (b, a)
    if not low:
        varies = any(_variable(specs[n]) for n in _names(rule))
        return ("holds" if varies and rule.holds(values) else "fixed"), {}
    for extreme in (low, high):
        if not rule.holds({**values, **extreme}):
            return "counterexample", extreme
    return "holds", {}


def _direct(laws: Laws, specs: dict, values: dict,
            objective: tuple[str, str] | None) -> tuple[str, dict, list[str]] | None:
    """Accept an optimum proved by a single bound. Leave all other searches to Z3."""
    trial = values.copy()
    if objective:
        target, direction = objective
        spec = specs[target]
        endpoint = spec[direction]
        trial[target] = int(endpoint) if spec["unit"] == "count" else float(endpoint)
        if trial[target] != endpoint:
            return None
        if laws.accepts(trial):
            # The best permitted endpoint with every other control untouched.
            changes = {target: trial[target]} if values[target] != trial[target] else {}
            return "feasible", changes, []

    for key, rule in laws.rules.items():
        if rule.holds(trial):
            continue
        slopes = _slopes(rule, specs)
        if not slopes:
            # An exact contradiction independent of all allowed adjustments.
            return "infeasible", {}, [key]
        if len(slopes) != 1 or rule.op in ("<", ">"):
            return None
        (name, weight), = slopes.items()
        if objective and name != target:
            return None
        # Only this control can satisfy the failing rule. Its closed boundary
        # is the nearest possible repair (or the best possible objective).
        edge = (Fraction(str(trial[name]))
                + (rule.right.evaluate(trial) - rule.left.evaluate(trial)) / weight)
        spec = specs[name]
        if not Fraction(str(spec["min"])) <= edge <= Fraction(str(spec["max"])):
            return None
        value = int(edge) if spec["unit"] == "count" else float(edge)
        if Fraction(str(value)) != edge or float(value) != value:
            return None
        if laws.accepts({**values, name: value}):
            changes = {name: value} if values[name] != value else {}
            return "feasible", changes, []
        return None
    # Exact arithmetic may pass even though a derived CAD input lost precision.
    return None


def propose(laws: Laws, specs: dict, values: dict, *,
            objective: tuple[str, str] | None = None) -> tuple[str, dict, list[str]]:
    """Plan slider changes from validated specs and active values without building CAD.

    First minimize how many sliders move, then the sum of distances as fractions
    of their individual ranges. Among equally close repairs, prefer a smaller
    largest movement. An optional (slider, "min" or "max") takes priority over
    those preferences. The solver sees only typed coefficients and generated
    symbols. Measurements and unbounded inputs stay fixed.

    "feasible" returns only changed settings, replayed using the numbers a build
    receives. "infeasible" requires a conflict in the original exact constraints.
    Unfinished search or unrepresentable solutions return "unknown".
    """
    target = None
    if objective is not None:
        target, direction = objective
        if direction not in ("min", "max") or target not in specs or not _variable(specs[target]):
            raise ValueError("objective needs a bounded style parameter and 'min' or 'max'")
    elif laws.accepts(values):
        return "feasible", {}, []
    if _TIMEOUT_MS <= 0:
        return "unknown", {}, []
    deadline = monotonic() + _TIMEOUT_MS / 1000
    try:
        direct = _direct(laws, specs, values, objective)
    except (ArithmeticError, ValueError):
        # An endpoint may exceed the decimal limits while an interior value fits.
        direct = None
    if direct is not None:
        return direct
    try:
        import z3
    except (ImportError, OSError):
        return "unknown", {}, []

    try:
        ctx = z3.Context()
        solver = z3.Optimize(ctx=ctx)
        # A rounded CAD value can depend on a parameter whose contributions
        # cancel out in the expanded rule. Keep that dependency for retries.
        inputs = {key: set(_names(rule)) for key, rule in laws.rules.items()}
        for key, dependencies in inputs.items():
            for derived in laws.dependencies.get(key, ()):
                dependencies.update(laws.derived[derived].coeffs)
        names = set().union(*inputs.values())
        sliders = [n for n in specs if (n in names or n == target) and _variable(specs[n])]

        def real(n):
            # Z3 numerals must also work for inputs printed with a base-10 exponent.
            return z3.RealVal(str(Fraction(str(n))), ctx=ctx)

        vars_, moved, distances, grid = {}, [], [], {}
        peak = z3.Real("peak", ctx=ctx)
        for i, name in enumerate(sliders):
            spec = specs[name]
            constructor = z3.Int if spec["unit"] == "count" else z3.Real
            x = constructor(f"x{i}", ctx=ctx)
            solver.add(x >= real(spec["min"]), x <= real(spec["max"]))
            vars_[name] = x
            original = real(values[name])
            if name != target:
                span = Fraction(str(spec["max"])) - Fraction(str(spec["min"]))
                distance = z3.Abs(x - original) * real(1 / span)
                moved.append(z3.If(x == original, 0, 1))
                distances.append(distance)
                solver.add(peak >= distance)
            if spec["unit"] != "count":
                scale = 1000 if spec["unit"] == "ratio" else 100
                grid[name] = z3.Or(x == original, z3.IsInt(x * scale))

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

        goals = []
        if target is not None:
            primary = vars_[target] if direction == "min" else -vars_[target]
            goals.append((primary, solver.minimize(primary)))
        if moved:
            count = z3.Sum(moved)
            total = z3.Sum(distances)
            goals.extend((cost, solver.minimize(cost)) for cost in (count, total, peak))

        def solve():
            remaining = int(1000 * (deadline - monotonic()))
            if remaining <= 0:
                return z3.unknown
            solver.set(timeout=remaining, rlimit=250_000)
            return solver.check()

        def replay(model):
            changes = {}
            for name, x in vars_.items():
                value = model.eval(x, model_completion=True)
                new = value.as_long() if z3.is_int_value(value) else float(value.as_fraction())
                spec = specs[name]
                if (not math.isfinite(new) or not spec["min"] <= new <= spec["max"]
                        or (spec["unit"] == "count" and float(new) != new)):
                    return None, [{name}]
                if new != values[name]:
                    changes[name] = new
            trial = {**values, **changes}
            if laws.accepts(trial):
                return changes, []
            computed = laws.dimensions(trial)
            failed = [inputs[key] for key, rule in laws.rules.items()
                      if not rule.holds(trial) or (key in laws.cad_rules
                                                  and not laws.cad_rules[key].holds(computed))]
            return None, failed

        # Only the first solve contains the original constraints. A practical
        # decimal grid or replay rejection can never prove infeasibility.
        best = None
        for attempt in range(5):
            status = solve()
            if attempt == 0 and status == z3.unsat:
                return "infeasible", {}, sorted(tags[str(tag)] for tag in solver.unsat_core())
            if status != z3.sat or not sliders:
                break
            model = solver.model()
            changes, failed = replay(model)
            if changes is not None:
                if attempt or all(goal.lower().eq(model.eval(cost)) for cost, goal in goals):
                    return "feasible", changes, []
                # An open interval can have an infimum but no nearest real point.
                # Keep a replayed interior model for intervals narrower than the grid.
                best = changes
                if target is None:
                    solver.add(count <= len(best))
                elif goals[0][1].lower().eq(model.eval(primary)):
                    solver.add(primary == model.eval(primary))
            for affected in failed:
                # Exclude this combination for the failed rule, not just the whole
                # model. Moving unrelated sliders cannot fix the same rounded input.
                relevant = [x for key, x in vars_.items() if key in affected]
                if not relevant:
                    return "unknown", {}, []
                solver.add(z3.Or(*(x != model.eval(x) for x in relevant)))
            # A separate equality may need more decimal places. Apply the
            # practical grid only to strict limits and failed replay inputs.
            nearby = {n for r in laws.rules.values() if r.op in ("<", ">") for n in _names(r)}
            nearby.update(*failed)
            solver.add(*(step for n, step in grid.items() if n in nearby))
        return ("feasible", best, []) if best is not None else ("unknown", {}, [])
    except (z3.Z3Exception, OverflowError, ValueError, ArithmeticError):
        logging.getLogger(__name__).warning("Dimension solver did not finish", exc_info=True)
        return "unknown", {}, []


def _setting(values: dict, specs: dict) -> str:
    return ", ".join(f"{n}={v} {specs[n]['unit']}" for n, v in values.items())


def preflight(laws: Laws, specs: dict, values: dict) -> list[CheckResult]:
    """Return evidence for each expression, with fixed inputs held at their current values."""
    computed = laws.dimensions(values)
    repair, suggestion, conflict = None, {}, []
    rows = []
    for name, rule in laws.rules.items():
        left, right = rule.left.evaluate(values), rule.right.evaluate(values)
        arithmetic = _MOVES[rule.op](left, right)
        cad = laws.cad_rules.get(name)
        cad_met = cad.holds(computed) if cad is not None else arithmetic
        lost = arithmetic and not cad_met
        met = arithmetic and cad_met
        if not met and repair is None:
            repair, suggestion, conflict = propose(laws, specs, values)
        unit = rule.left.unit
        status, witness = _range(rule, specs, values)
        data = {"law": name, "expression": rule.text, "unit": unit,
                "left": float(left), "right": float(right), "current_met": met,
                "left_exact": str(left), "right_exact": str(right),
                "params": _names(rule), "target_sha256": _digest(laws, name, specs),
                "scope": "dimension_expression", "range": status,
                "range_scope": "exact_arithmetic", "arithmetic_met": arithmetic,
                "varying": [n for n in _names(rule) if _variable(specs[n])]}
        if cad is not None:
            data["cad_inputs_met"] = cad_met
            data["cad_inputs_scope"] = "nominal"
        level = PASS
        message = f"{name}: {rule.text}. "
        if rule.offsets:
            offsets = {k: float(v) for k, v in sorted(rule.offsets.items())}
            data["worst_offsets"] = offsets
            assumed = ", ".join(f"{k} {v:+} {specs[k]['unit']}" for k, v in offsets.items())
            message += f"Worst case with assumed tolerances ({assumed}), arithmetic only. "
            if cad is not None:
                outcome = "pass" if cad_met else "fail"
                message += f"Nominal CAD inputs {outcome} at the current settings. "
        if lost:
            level = FAIL
            data.update(cad_precision=False, range="unknown")
            message += "The exact formula holds, but rounding a derived CAD input breaks this rule. "
            if suggestion:
                data["suggestion"] = suggestion
                message += f"Try {_setting(suggestion, specs)}. Rules checked, geometry still unbuilt."
            else:
                message += "Adjust the inputs or formula."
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
            message += "The exact formula holds across the slider ranges with other inputs fixed."
        else:
            message += "Holds with the current fixed inputs."
        if met and cad is not None and not rule.offsets and status != "fixed":
            message += " Nominal CAD inputs were checked for rounding only at the current settings."
        rows.append(CheckResult("design_laws", level, WARNING if level == WARN else ERROR,
                                message, data=data))
    return rows
