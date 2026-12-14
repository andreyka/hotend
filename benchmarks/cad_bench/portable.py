"""Package a saved Hotend model as CAD-bench final.py without running the model.

Only self-contained Build123D builds are portable. The verifier supplies no Hotend
context, project files or fit library. It allows build123d, math and numpy imports
and a small set of builtins. Keep the resulting script inside the verifier.
"""

from __future__ import annotations

import ast
import math
import re


def _parameters(tree: ast.Module, saved: dict) -> dict:
    """Use the active version values, preserving Hotend's declaration order and types."""
    declarations = []
    for node in tree.body:
        if isinstance(node, (ast.Assign, ast.AnnAssign)):
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            if any(isinstance(t, ast.Name) and t.id == "PARAMS" for t in targets):
                declarations.append(node.value)
    if len(declarations) != 1:
        raise ValueError("Expected one literal PARAMS declaration")
    specs = ast.literal_eval(declarations[0])
    if (
        not isinstance(specs, dict)
        or not isinstance(saved, dict)
        or saved.keys() - specs.keys()
    ):
        raise ValueError("Saved parameters do not match PARAMS")
    values = {}
    for name, spec in specs.items():
        if not isinstance(name, str) or not re.fullmatch(r"[a-z][a-z0-9_]{0,31}", name):
            raise ValueError("Invalid parameter name")
        if not isinstance(spec, dict) or "default" not in spec:
            raise ValueError(f"Missing parameter default for {name}")
        value = saved.get(name, spec["default"])
        if type(value) not in (int, float) or not math.isfinite(value):
            raise ValueError(f"Invalid parameter value for {name}")
        if spec.get("unit") == "count":
            if int(value) != value:
                raise ValueError(f"Non-integral count for {name}")
            values[name] = int(value)
        else:
            values[name] = float(value)
    return values


class _ParamReads(ast.NodeTransformer):
    """Emulate Params.__getattr__ without class definitions in the restricted verifier."""

    def __init__(self, values: dict):
        # Params inherits normal dictionary methods before falling back to its keys.
        self.keys = values.keys() - set(dir(dict))

    def visit_Attribute(self, node: ast.Attribute) -> ast.expr:
        self.generic_visit(node)
        if not isinstance(node.ctx, ast.Load) or node.attr not in self.keys:
            return node
        # The parameter object may be passed to helpers under any name. Check its
        # identity at runtime so a same-named CAD attribute stays a CAD attribute.
        # The lambda also ensures the receiver is evaluated exactly once.
        expr = ast.parse(
            f"(lambda v: v[{node.attr!r}] if v is _hotend_params else v.{node.attr})",
            mode="eval",
        ).body
        return ast.Call(func=expr, args=[node.value], keywords=[])


# The upstream verifier does not expose isinstance, getattr or __build_class__.
# Like hotend_engine.parts, unwrap BuildPart and read solids in world coordinates.
# A Compound groups separate bodies without fusing, orienting or packing them.
_SUBMIT = """
import build123d as _hotend_b3d


def _hotend_collect(result):
    match result:
        case dict():
            parts = result.values()
        case _:
            parts = [result]
    bodies = []
    for shape in parts:
        match shape:
            case _hotend_b3d.BuildPart():
                shape = shape.part
        solids = shape.solids()
        assert solids, "Part contains no solid"
        bodies.extend(solids)
    assert bodies, "Build returned no parts"
    return bodies[0] if len(bodies) == 1 else _hotend_b3d.Compound(bodies)


part = _hotend_collect(build(_hotend_params, None))
"""


def render(source: str, params: dict) -> str:
    """Render model.py and the decoded versions.params_json as a standalone submission.

    Only the parameter access protocol and the top-level return convention change.
    No candidate imports, CAD operations or callbacks run during conversion.
    """
    if not isinstance(source, str) or len(source.encode("utf-8")) > 512 * 1024:
        raise ValueError("Expected a Hotend source script of at most 512 KiB")
    try:
        tree = ast.parse(source, feature_version=(3, 11))
        if not any(
            isinstance(n, ast.FunctionDef) and n.name == "build" for n in tree.body
        ):
            raise ValueError("Missing build(p, ctx)")
        if any(
            isinstance(n, ast.Name) and n.id.startswith("_hotend_")
            for n in ast.walk(tree)
        ):
            raise ValueError("The adapter reserves the _hotend_ prefix")
        values = _parameters(tree, params)
        program = ast.unparse(_ParamReads(values).visit(tree))
    except (SyntaxError, TypeError, RecursionError, OverflowError) as exc:
        raise ValueError("Cannot package this model for Python 3.11") from exc
    return f"{program}\n\n_hotend_params = {values!r}\n{_SUBMIT}"
