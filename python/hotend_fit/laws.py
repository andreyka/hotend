"""Exact, unit-checked dimensional formulas for a model's literal LAWS declaration.

Names refer to PARAMS and earlier derived dimensions. Parsing produces affine
forms in the original parameters. No model code runs. The formulas constrain
dimensions, and checking the resulting geometry remains a separate step.
"""

from __future__ import annotations

import ast
import keyword
import math
import operator
import re
from dataclasses import dataclass, field, replace
from fractions import Fraction

_UNITS = ("mm", "g", "deg")
_COMPARISONS = {ast.Lt: "<", ast.LtE: "<=", ast.Eq: "==", ast.GtE: ">=", ast.Gt: ">"}
_COMPARE = {"<": operator.lt, "<=": operator.le, "==": operator.eq,
            ">=": operator.ge, ">": operator.gt}
_NAME = re.compile(r"[a-z][a-z0-9_]{0,31}")
_DECIMAL = re.compile(r"(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE]([+-]?[0-9]+))?")
_MAX_BITS = 256


def _bounded(value: Fraction) -> Fraction:
    if max(value.numerator.bit_length(), value.denominator.bit_length()) > _MAX_BITS:
        raise ValueError(f"fraction exceeds {_MAX_BITS} bits")
    return value


def _number(name: str, value: object) -> Fraction:
    if type(value) is Fraction:
        return _bounded(value)
    if type(value) is int:
        if value.bit_length() > _MAX_BITS:
            raise ValueError(f"parameter {name} exceeds {_MAX_BITS} bits")
    elif type(value) is not float or not math.isfinite(value):
        raise ValueError(f"expected a finite numeric value for parameter {name}")
    return _bounded(Fraction(str(value)))


@dataclass(frozen=True)
class Affine:
    """A constant plus a weighted sum of original PARAMS, in one unit."""

    coeffs: dict[str, Fraction]
    constant: Fraction
    unit: str

    def evaluate(self, values: dict) -> Fraction:
        result = self.constant
        for name, weight in self.coeffs.items():
            if name not in values:
                raise ValueError(f"missing value for parameter {name}")
            result += weight * _number(name, values[name])
        return result


@dataclass(frozen=True)
class Rule:
    """One comparison of like dimensions, with the original text for display."""

    left: Affine
    right: Affine
    op: str
    text: str
    # Additive deviations in PARAMS units at the adverse corner of this inequality.
    offsets: dict[str, Fraction] = field(default_factory=dict)

    def holds(self, values: dict) -> bool:
        return _COMPARE[self.op](self.left.evaluate(values), self.right.evaluate(values))


@dataclass(frozen=True)
class Laws:
    """Dimension rules for a model. Ask read_docs for "dimension rules" for a complete recipe.

    Declare LAWS next to PARAMS. The optional derive dict names dimensions calculated
    from parameters and earlier dimensions, available to build as p.name. The required
    require dict names comparisons between expressions in matching units.

    LAWS = {"derive": {"inside": "width - 2 * wall"},
            "require": {"room": "inside >= 24 * mm"}}

    Each rule has one comparison (< <= == >= >). Use + and - with like units and
    multiply or divide by literal constants only. Use mm, deg and g for unit constants.
    Optional tolerances map input names to independent +/- deviations in their own
    units. For example, add "tolerances": {"width": 0.1, "wall": 0.05} to LAWS.
    The tightest combined limit governs each rule, even when nominal settings fit.
    Use plan_design with adjust=["width"] and goal="min" to find the narrowest choice.
    Counts and ratios are dimensionless. These checks cover the declared arithmetic.
    Check the geometry separately.
    """

    derived: dict[str, Affine]
    rules: dict[str, Rule]
    cad_rules: dict[str, Rule]
    dependencies: dict[str, tuple[str, ...]]

    def dimensions(self, values: dict) -> dict:
        """Compute the actual numeric inputs to build, rounding each result only once."""
        computed = dict(values)
        for name, expression in self.derived.items():
            value = expression.evaluate(values)
            computed[name] = (int(value) if value.denominator == 1 and expression.unit == "ratio"
                              else float(value))
        return computed

    def accepts(self, values: dict) -> bool:
        """Recheck both the exact formula and the dimensions exposed to the CAD script."""
        if not all(rule.holds(values) for rule in self.rules.values()):
            return False
        computed = self.dimensions(values)
        return all(rule.holds(computed) for rule in self.cad_rules.values())


def _scale(value: Affine, factor: Fraction, unit: str) -> Affine:
    coeffs = {k: _bounded(v * factor) for k, v in value.coeffs.items()} if factor else {}
    return Affine(coeffs, _bounded(value.constant * factor), unit)


def _same_unit(left: Affine, right: Affine) -> None:
    if left.unit != right.unit:
        raise ValueError(f"unit mismatch between {left.unit} and {right.unit}")


def _add(left: Affine, right: Affine, sign: int) -> Affine:
    _same_unit(left, right)
    coeffs = left.coeffs.copy()
    for name, weight in right.coeffs.items():
        total = _bounded(coeffs.get(name, Fraction(0)) + sign * weight)
        if total:
            coeffs[name] = total
        else:
            coeffs.pop(name, None)
    return Affine(coeffs, _bounded(left.constant + sign * right.constant), left.unit)


def _literal(source: str, node: ast.Constant) -> Affine:
    if (type(node.value) not in (int, float)
            or (type(node.value) is float and not math.isfinite(node.value))):
        raise ValueError("expected a finite decimal number")
    # Read the spelling, since the AST float may already have rounded it.
    token = ast.get_source_segment(source, node).replace("_", "")
    match = _DECIMAL.fullmatch(token)
    if not match:
        raise ValueError("use decimal numbers only")
    # Bound before constructing a power of ten, even for a token such as 0e999999999.
    if abs(int(match[1] or "0")) > _MAX_BITS:
        raise ValueError("decimal exponent is too large")
    return Affine({}, _bounded(Fraction(token)), "ratio")


def _expression(source: str, node: ast.expr, names: dict[str, Affine]) -> tuple[Affine, bool]:
    """Return the affine form and whether it consists only of literal constants.

    Track the latter separately so cancellation cannot make a parameter-dependent
    term an allowed divisor or multiplier.
    """
    if isinstance(node, ast.Name):
        if node.id in _UNITS:
            return Affine({}, Fraction(1), node.id), True
        if node.id not in names:
            raise ValueError(f"unknown name {node.id!r}, use a parameter or an earlier derive")
        return names[node.id], False
    if isinstance(node, ast.Constant):
        return _literal(source, node), True
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
        value, literal = _expression(source, node.operand, names)
        return (_scale(value, Fraction(-1), value.unit) if isinstance(node.op, ast.USub)
                else value), literal
    if (not isinstance(node, ast.BinOp)
            or not isinstance(node.op, (ast.Add, ast.Sub, ast.Mult, ast.Div))):
        raise ValueError("use only names, decimal numbers, parentheses and + - * /")  # noqa: TRY004
    left, a = _expression(source, node.left, names)
    right, b = _expression(source, node.right, names)
    if isinstance(node.op, (ast.Add, ast.Sub)):
        return _add(left, right, 1 if isinstance(node.op, ast.Add) else -1), a and b
    if isinstance(node.op, ast.Div):
        if not b:
            raise ValueError("division requires a literal constant divisor")
        if not right.constant:
            raise ValueError("division by zero")
        if right.unit != "ratio":
            _same_unit(left, right)
        unit = left.unit if right.unit == "ratio" else "ratio"
        return _scale(left, 1 / right.constant, unit), a and b
    if not (a or b):
        raise ValueError("multiplication requires a literal constant factor")
    if left.unit != "ratio" and right.unit != "ratio":
        raise ValueError(f"unsupported product of units {left.unit} and {right.unit}")
    unit = right.unit if left.unit == "ratio" else left.unit
    value, factor = (left, right.constant) if b else (right, left.constant)
    return _scale(value, factor, unit), a and b


def _parse(text: str, names: dict[str, Affine], *, rule: bool,
           references: set[str] | None = None) -> Rule | Affine:
    if not isinstance(text, str) or not 1 <= len(text) <= 512:
        raise ValueError("expected an expression of 1 to 512 characters")
    if not re.fullmatch(r"[a-zA-Z0-9_. +*/()<>=-]+", text):
        raise ValueError("use a single line of plain ASCII arithmetic")
    source = text.strip()
    try:
        node = ast.parse(source, mode="eval").body
    except (SyntaxError, RecursionError, ValueError) as exc:
        raise ValueError("invalid expression syntax") from exc
    pending = [(node, 1)]
    count = 0
    while pending:
        item, depth = pending.pop()
        count += 1
        if references is not None and isinstance(item, ast.Name):
            references.add(item.id)
        if count > 128 or depth > 24:
            raise ValueError("expression exceeds 128 syntax nodes or depth 24")
        pending.extend((child, depth + 1) for child in ast.iter_child_nodes(item))
    if not rule:
        return _expression(source, node, names)[0]
    if (not isinstance(node, ast.Compare) or len(node.ops) != 1
            or type(node.ops[0]) not in _COMPARISONS):
        raise ValueError("expected one comparison using < <= == >= >")
    left = _expression(source, node.left, names)[0]
    right = _expression(source, node.comparators[0], names)[0]
    _same_unit(left, right)
    return Rule(left, right, _COMPARISONS[type(node.ops[0])], text)


def _name(name: str) -> None:
    if not isinstance(name, str) or not _NAME.fullmatch(name) or keyword.iskeyword(name):
        raise ValueError("use a lower-case identifier of at most 32 characters")
    if name in _UNITS:
        raise ValueError(f"{name} is reserved as a unit constant")


def _robust(rule: Rule, tolerances: dict[str, Fraction]) -> Rule:
    """Eliminate bounded independent errors exactly for a linear inequality.

    Each occurrence of an input shares the same deviation. Choose its sign
    from the coefficient in the expanded difference, never from its name.
    The resulting predicate is over nominal choices and can be solved jointly.
    """
    offsets = {}
    for name, deviation in tolerances.items():
        weight = rule.left.coeffs.get(name, 0) - rule.right.coeffs.get(name, 0)
        if weight:
            if rule.op == "==":
                raise ValueError("exact equality cannot survive this tolerance, use paired limits")
            positive = (weight > 0) == (rule.op in ("<", "<="))
            offsets[name] = deviation if positive else -deviation
    if not offsets:
        return rule

    def shift(side):
        delta = sum(side.coeffs.get(k, 0) * x for k, x in offsets.items())
        return replace(side, constant=_bounded(side.constant + delta))

    return replace(rule, left=shift(rule.left), right=shift(rule.right), offsets=offsets)


def parse_laws(literal: dict, specs: dict) -> Laws:
    """Validate LAWS against parameter specs, raising ValueError on the first error.

    derive maps names to arithmetic expressions. require maps rule IDs to single
    comparisons. Literals, count and ratio are dimensionless. Use expressions
    like 1.2 * mm, 30 * deg or 50 * g to specify a physical dimension.
    """
    if not isinstance(literal, dict) or literal.keys() - {"derive", "require", "tolerances"}:
        raise ValueError("LAWS must be a dict with only derive, require and tolerances")
    derive, require = literal.get("derive", {}), literal.get("require")
    if not isinstance(derive, dict) or len(derive) > 32:
        raise ValueError("LAWS.derive must be a dict of at most 32 formulas")
    if not isinstance(require, dict) or not 1 <= len(require) <= 32:
        raise ValueError("LAWS.require must be a dict of 1 to 32 comparisons")
    if not isinstance(specs, dict) or len(specs) > 64:
        raise ValueError("PARAMS must be a dict of at most 64 parameters")

    names = {}
    for name, spec in specs.items():
        _name(name)
        unit = spec.get("unit", "mm") if isinstance(spec, dict) else None
        if unit not in (*_UNITS, "ratio", "count"):
            raise ValueError(f"unsupported unit for parameter {name}")
        names[name] = Affine({name: Fraction(1)}, Fraction(0), "ratio" if unit == "count" else unit)

    tolerances = literal.get("tolerances", {})
    if not isinstance(tolerances, dict) or not tolerances.keys() <= specs.keys():
        raise ValueError("LAWS.tolerances must map PARAMS names to symmetric deviations")
    deviations = {}
    for key, value in tolerances.items():
        if specs[key].get("unit") == "count" or _number(key, value) <= 0:
            raise ValueError(f"LAWS.tolerances.{key} needs a positive deviation on a non-count input")
        deviations[key] = _number(key, value)

    derived, rules, cad_rules, dependencies = {}, {}, {}, {}
    cad_names = names.copy()
    ancestors: dict[str, set[str]] = {}

    def referenced(refs):
        return {d for key in refs for d in ancestors.get(key, ())}

    for name, text in derive.items():
        _name(name)
        if name in names:
            raise ValueError(f"LAWS.derive.{name} shadows a parameter")
        if hasattr(dict, name):
            raise ValueError(f"LAWS.derive.{name} shadows a parameter mapping method")
        try:
            refs = set()
            value = _parse(text, names, rule=False, references=refs)
            ancestors[name] = referenced(refs) | {name}
            cad_names[name] = Affine({name: Fraction(1)}, Fraction(0), value.unit)
        except ValueError as exc:
            raise ValueError(f"LAWS.derive.{name}: {exc}") from exc
        names[name] = derived[name] = value
    for name, text in require.items():
        _name(name)
        try:
            refs = set()
            rules[name] = _robust(_parse(text, names, rule=True, references=refs), deviations)
            dependencies[name] = tuple(sorted(referenced(refs)))
            # The same parser, retaining the actual CAD inputs as separate variables.
            if dependencies[name]:
                cad_rules[name] = _parse(text, cad_names, rule=True)
        except ValueError as exc:
            raise ValueError(f"LAWS.require.{name}: {exc}") from exc
    unused = set(deviations).difference(*(r.offsets for r in rules.values()))
    if unused:
        raise ValueError(f"LAWS.tolerances does not affect any rule for {min(unused)}")
    return Laws(derived, rules, cad_rules, dependencies)
