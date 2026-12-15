"""Dimensional laws are inert, bounded and exact in the supplied decimal spelling."""

from fractions import Fraction

import pytest

from hotend_fit.laws import Affine, parse_laws

SPECS = {
    "width": {}, "wall": {"unit": "mm"}, "item": {}, "gap": {},
    "slots": {"unit": "count"}, "scale": {"unit": "ratio"},
    "turn": {"unit": "deg"}, "mass": {"unit": "g"},
}


def test_ordered_expansion_into_params_and_independent_requirements():
    laws = parse_laws({
        "derive": {"inside": "width - 2 * wall", "play": "(inside - item) / 2",
                   "extra": "play - gap", "total": "inside + (2 * wall)"},
        "require": {"room": "inside >= item + 2 * gap", "floor": "wall >= 1.2 * mm",
                    "free": "extra > 0 * mm", "also": "total == width"},
    }, SPECS)
    assert list(laws.derived) == ["inside", "play", "extra", "total"]
    assert list(laws.rules) == ["room", "floor", "free", "also"]
    half = Fraction(1, 2)
    assert laws.derived["extra"] == Affine(
        {"width": half, "wall": -1, "item": -half, "gap": -1}, Fraction(0), "mm")
    assert laws.derived["total"].coeffs == {"width": 1}
    assert all(type(v) is Fraction for v in laws.derived["extra"].coeffs.values())
    values = {"width": 13, "wall": 1.2, "gap": Fraction(3, 10), "item": 10, "inside": 500}
    assert laws.derived["inside"].evaluate(values) == Fraction(53, 5)
    assert [r.holds(values) for r in laws.rules.values()] == [True, True, False, True]
    assert not laws.rules["room"].holds({**values, "width": 12.999})
    assert not laws.rules["floor"].holds({**values, "wall": 1.199})
    assert laws.rules["floor"].right.constant == Fraction(6, 5)


def test_unit_constants_signed_factors_and_dimensionless_counts():
    laws = parse_laws({
        "derive": {"pitch": "(-turn) / -4", "span": "slots * 2 * mm",
                   "raw": "width / mm", "net": "+mass - .25 * g"},
        "require": {"a": "pitch <= 90 * deg", "b": "raw / 3 == scale",
                    "c": "slots + scale == 10", "d": "net > 0 * g",
                    "e": "width > span", "f": "mass / 2 < 10 * g"},
    }, SPECS)
    assert [x.unit for x in laws.derived.values()] == ["deg", "mm", "ratio", "g"]
    assert all(r.holds({"turn": 360, "width": 15, "scale": 5, "slots": 5, "mass": 1})
               for r in laws.rules.values())


def test_decimal_tokens_and_float_inputs_have_distinct_exact_meanings():
    source = "  width == 0.1000000000000000000001 * mm  "
    rule = parse_laws({"require": {"target": source}}, SPECS).rules["target"]
    assert rule.text == source and rule.op == "==" and rule.left.unit == rule.right.unit == "mm"
    assert rule.right.constant == Fraction("0.1000000000000000000001")
    assert rule.holds({"width": rule.right.constant})
    assert not rule.holds({"width": 0.1})
    exact = parse_laws({"require": {"sum": "(0.1 + 2e-1) * mm == width"}}, SPECS)
    assert exact.rules["sum"].holds({"width": 0.3})


@pytest.mark.parametrize(("op", "expected"), [
    ("<", [True, False, False]), ("<=", [True, True, False]), ("==", [False, True, False]),
    (">=", [False, True, True]), (">", [False, False, True]),
])
def test_comparisons_use_exact_rational_boundaries(op, expected):
    rule = parse_laws({"require": {"test": f"scale {op} 1 / 3"}}, SPECS).rules["test"]
    assert rule.op == op
    assert [rule.holds({"scale": i}) for i in (0.3333333333333333, Fraction(1, 3), 1)] == expected


@pytest.mark.parametrize("text", [
    "width", "wall < width < item", "width != wall", "width is wall", "width in item",
    "(wall > width) == (item > gap)", "width > 0", "width > mass", "turn < 1 * g",
    "width / g > 1", "1 / mm > 1", "width * mm > width", "width + scale > width",
    "width * scale > width", "width / scale < width", "slots * slots == 4",
    "(width - width) * slots == 0 * mm", "width / (slots - slots + 1) == width",
    "width / 0 > width", "width / (3 - 3) > width", "width ** 1 == width",
    "width // 2 == wall", "width % 2 == wall", "True == 1", "1j == 0",
    "0x1 == 1", "float(1) == 1", "1e10000 == 1", "nan == nan", "1e-999999999 == 0",
    "0e999999999 == 0", "1e-50 * 1e-50 == 0", "1e50 * 1e50 == 1", "9" * 400 + " > 2",
    "p.width == width", "open() == width", "width if slots else wall", "foo[0] == width",
    "width >= wall # otherwise", "width >= wall\n", "ｗidth == width", "width == (",
    " " * 6, "1" * 513, "-" * 26 + "1 == 1", " + ".join(["(" + "+".join(["1"] * 7)
                                                         + ")"] * 8) + " == 1",
])
def test_unsafe_nonlinear_mixed_unit_and_excessive_expressions_fail_by_name(text):
    with pytest.raises(ValueError, match="LAWS.require.broken"):
        parse_laws({"require": {"broken": text}}, SPECS)


@pytest.mark.parametrize("derive", [
    {"wall": "1 * mm"}, {"mm": "1"}, {"in": "1"}, {"bad label": "1"},
    {"x": "y", "y": "x"}, {"x": "x"}, {"x": "y", "y": "1"},
    {"test": "width > wall"}, {"x": "width + unknown"}, {"x": "slots", "y": "width / x"},
    {"x": "2", "y": "x * slots"}, {"x": None}, {"x": 1},
    {f"p{i}": "0" for i in range(33)},
])
def test_derived_dimensions_are_ordered_and_cannot_shadow_parameters(derive):
    with pytest.raises(ValueError):
        parse_laws({"derive": derive, "require": {"ok": "width >= wall"}}, SPECS)


@pytest.mark.parametrize("literal", [
    None, [], {}, {"derive": {}}, {"require": {}}, {"require": ["x"]}, {"require": {"x": 0}},
    {"require": {"x": "1 < 2"}, "something": {}}, {"require": {"x": "1 < 2"}, "derive": None},
    {"require": {f"p{i}": "1 < 2" for i in range(33)}}, {"require": {"bad label": "1 < 2"}},
])
def test_wrong_shape_or_missing_requirements(literal):
    with pytest.raises(ValueError):
        parse_laws(literal, SPECS)


@pytest.mark.parametrize("name", ["items", "keys", "get", "values", "update", "copy"])
def test_derived_dimensions_cannot_hide_attributes_of_the_build_parameters(name):
    with pytest.raises(ValueError, match="mapping method"):
        parse_laws({"derive": {name: "wall"}, "require": {"ok": "width >= wall"}}, SPECS)


@pytest.mark.parametrize("name", ["mm", "g", "deg"])
def test_unit_constants_cannot_be_parameters(name):
    with pytest.raises(ValueError, match="reserved"):
        parse_laws({"require": {"ok": "1 < 2"}}, {name: {}})


@pytest.mark.parametrize("value", [None, True, "2", float("inf"), float("nan"), 2**300])
def test_evaluation_rejects_missing_or_invalid_inputs(value):
    rule = parse_laws({"require": {"ok": "width > 2 * mm"}}, SPECS).rules["ok"]
    with pytest.raises(ValueError, match="missing"):
        rule.holds({})
    with pytest.raises(ValueError):
        rule.holds({"width": value})
