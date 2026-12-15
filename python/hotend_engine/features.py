"""Inspect and replace named Python source nodes without importing a model.

The index describes the original bytes. An edit returns a candidate in memory
only. The normal build still owns execution, measurements and verification.
Dependencies are hints for the designer, never a reason to skip a check.
"""

from __future__ import annotations

import ast
import hashlib
import re
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

from .context import resolve_inside
from .errors import ModelError
from .model import MAX_SOURCE_BYTES, NAME_RE, parse_model, read_source
from .request import FeatureEdit

_HELPER = r"[a-z_][a-z0-9_]{0,63}"
_ARG = r"[A-Za-z_][A-Za-z0-9_]{0,63}"
_MAX_ITEMS = 192
_MAX_DEPS = 64
_MAX_SIGNATURE = 256


def _error(message: str) -> ModelError:
    return ModelError("FeatureError", message)


def _signature(fn: ast.FunctionDef) -> str:
    """Argument names only. Annotations, defaults and the body stay local."""
    args = fn.args
    names = [arg.arg for arg in args.posonlyargs]
    if names:
        names.append("/")
    names.extend(arg.arg for arg in args.args)
    if args.vararg:
        names.append("*" + args.vararg.arg)
    elif args.kwonlyargs:
        names.append("*")
    names.extend(arg.arg for arg in args.kwonlyargs)
    if args.kwarg:
        names.append("**" + args.kwarg.arg)
    signature = f"{fn.name}({', '.join(names)})"
    if len(signature) > _MAX_SIGNATURE or any(
        name not in ("*", "/") and not re.fullmatch(_ARG, name.lstrip("*")) for name in names
    ):
        return ""
    return signature


def _helper(node: ast.stmt) -> bool:
    return (isinstance(node, ast.FunctionDef) and node.name != "build"
            and bool(re.fullmatch(_HELPER, node.name)) and not node.decorator_list
            and not node.type_params and bool(_signature(node))
            and not any(isinstance(n, (ast.Global, ast.Nonlocal)) for n in ast.walk(node)))


def _param_read(node: ast.AST) -> str | None:
    """Match p.width, p["width"] or p.get("width") when the key is literal."""
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
        if node.func.attr != "get" or not node.args or not isinstance(node.args[0], ast.Constant):
            return None
        owner, key = node.func.value, node.args[0].value
    elif isinstance(node, ast.Subscript) and isinstance(node.slice, ast.Constant):
        owner, key = node.value, node.slice.value
    elif isinstance(node, ast.Attribute) and not hasattr(dict, node.attr):
        owner, key = node.value, node.attr
    else:
        return None
    if (isinstance(owner, ast.Name) and owner.id == "p" and isinstance(key, str)
            and NAME_RE.fullmatch(key) and isinstance(getattr(node, "ctx", ast.Load()), ast.Load)):
        return key
    return None


def _dependencies(fn: ast.FunctionDef, helpers: set[str]) -> set[str]:
    result = set()
    for child in ast.walk(fn):
        if (isinstance(child, ast.Call) and isinstance(child.func, ast.Name)
                and child.func.id in helpers):
            result.add(child.func.id)
        if name := _param_read(child):
            result.add("p." + name)
    return result


class _Bindings(ast.NodeVisitor):
    """Count potential module bindings, including names in conditional blocks."""

    def __init__(self, tree: ast.Module):
        self.counts: Counter[str] = Counter()
        self.last_star = 0
        self.visit(tree)
        for node in ast.walk(tree):
            if isinstance(node, ast.Global):
                self.counts.update(node.names)

    def visit_FunctionDef(self, node):
        self.counts[node.name] += 1
        # Named expressions in defaults or decorators also bind in this scope.
        self.visit(node.args)
        for decorator in node.decorator_list:
            self.visit(decorator)

    visit_AsyncFunctionDef = visit_FunctionDef

    def visit_ClassDef(self, node):
        self.counts[node.name] += 1

    def visit_Name(self, node):
        if isinstance(node.ctx, (ast.Store, ast.Del)):
            self.counts[node.id] += 1

    def visit_alias(self, node):
        if node.name == "*":
            self.last_star = node.lineno
        else:
            self.counts[node.asname or node.name.split(".")[0]] += 1

    def visit_ExceptHandler(self, node):
        if node.name:
            self.counts[node.name] += 1
        self.generic_visit(node)

    visit_MatchAs = visit_MatchStar = visit_ExceptHandler

    def visit_MatchMapping(self, node):
        if node.rest:
            self.counts[node.rest] += 1
        self.generic_visit(node)

    def require_unique(self, name: str, node: ast.stmt):
        if self.counts[name] != 1 or node.lineno < self.last_star:
            raise _error(f"{name} could be rebound. Use a complete script instead.")


@dataclass(frozen=True)
class _Node:
    kind: str
    name: str
    node: ast.FunctionDef | ast.Dict
    dependencies: set[str]


def _fields(node: ast.Dict) -> dict:
    values = {}
    for key, value in zip(node.keys, node.values, strict=True):
        if not isinstance(key, ast.Constant) or not isinstance(key.value, str) or key.value in values:
            raise _error("Feature edits need distinct literal dict keys.")
        values[key.value] = value
    return values


def _nodes(tree: ast.Module) -> list[_Node]:
    bindings = _Bindings(tree)
    helpers = {node.name for node in tree.body if _helper(node)}
    nodes = []
    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and (node.name in helpers or node.name == "build"):
            bindings.require_unique(node.name, node)
            if node.name != "build":
                nodes.append(_Node("function", node.name, node, _dependencies(node, helpers)))
            continue
        if isinstance(node, ast.Assign) and len(node.targets) == 1:
            target = node.targets[0]
        elif isinstance(node, ast.AnnAssign):
            target = node.target
        else:
            continue
        if not isinstance(target, ast.Name) or target.id not in ("PARAMS", "CONTRACT"):
            continue
        bindings.require_unique(target.id, node)
        # The model parser has already validated the literal declarations.
        for nested in ast.walk(node.value):
            if isinstance(nested, ast.Dict):
                _fields(nested)
        fields = _fields(node.value)
        if target.id == "PARAMS":
            for name, spec in fields.items():
                nodes.append(_Node("parameter", name, spec, set()))
        elif "requirements" in fields:
            for entry in fields["requirements"].elts:
                requirement = ast.literal_eval(entry)
                deps = {"p." + name for name in requirement.get("params", [])}
                nodes.append(_Node("requirement", requirement["id"], entry, deps))
    if len(nodes) > _MAX_ITEMS or any(len(n.dependencies) > _MAX_DEPS for n in nodes):
        raise _error("Too many features or dependencies. Use a complete script instead.")
    return nodes


def _item(source: bytes, lines: list[int], feature: _Node) -> dict:
    """CPython AST columns count UTF-8 bytes. Offsets exclude trailing newline."""
    node = feature.node
    start = lines[node.lineno - 1] + node.col_offset
    end = lines[node.end_lineno - 1] + node.end_col_offset
    return {
        "kind": feature.kind, "name": feature.name, "start": start, "end": end,
        "sha256": hashlib.sha256(source[start:end]).hexdigest(),
        "signature": _signature(node) if isinstance(node, ast.FunctionDef) else "",
        "dependencies": sorted(feature.dependencies),
    }


def _index(path: Path, raw: bytes):
    _, tree = parse_model(path, raw)
    lines = [0, *(m.end() for m in re.finditer(rb"\r\n?|\n", raw))]
    return {(node.kind, node.name): (_item(raw, lines, node), node.node) for node in _nodes(tree)}


def _annotation(fn: ast.FunctionDef) -> str:
    return ast.dump(fn.returns) if fn.returns is not None else ""


def _replacement(original: ast.FunctionDef | ast.Dict, edit: FeatureEdit, restored: bytes | None) -> bytes:
    value = edit.value
    if edit.kind == "function":
        if restored is None and not isinstance(value, str):
            raise _error("Give a single function definition.")
        text = restored.decode() if restored is not None else value
        tree = ast.parse(text)
        if len(tree.body) != 1 or not _helper(tree.body[0]):
            raise _error("Give one plain helper function without decorators or global declarations.")
        fn = tree.body[0]
        if (fn.name != edit.name or ast.dump(fn.args) != ast.dump(original.args)
                or _annotation(fn) != _annotation(original)):
            raise _error("Keep the original function name, argument list, defaults and annotations.")
        return ast.get_source_segment(text, fn).encode()
    if restored is not None:
        value = ast.literal_eval(restored.decode())
    if not isinstance(value, dict):
        raise _error("Give the entire parameter spec or requirement as an object.")
    if edit.kind == "requirement" and (value.get("id") != edit.name
            or value.get("kind") != ast.literal_eval(original)["kind"]):
        raise _error("Keep the original requirement id and kind.")
    return restored if restored is not None else repr(value).encode()


def edit_features(path: Path, edits: tuple[FeatureEdit, ...]) -> dict:
    """Check every precondition against one snapshot, then reparse the complete candidate."""
    try:
        source = read_source(path)
        index = _index(path, source)
        code = None
        if edits:
            code = _apply(path, source, index, edits).decode()
        return {"source_sha256": hashlib.sha256(source).hexdigest(),
                "items": [item for item, _ in index.values()], "code": code}
    except ModelError as exc:
        # The feature inventory does not send the original source in a traceback either.
        if exc.type == "FeatureError":
            raise
        help_text = {
            "ParamsError": "Check parameter defaults, limits, units and sources.",
            "ContractError": "Check requirement ids, fields, part names and sources.",
            "SyntaxError": "Check the Python syntax of the edited function.",
            "ModelTooLarge": "The model exceeds the source size limit.",
            "ModelNotFound": "The requested version has no readable model source.",
        }
        raise ModelError(exc.type, help_text.get(exc.type, "Check the model declarations and their links."),
                         exc.line) from None
    except (SyntaxError, RecursionError, ValueError, OverflowError, TypeError):
        raise _error("Invalid or overly complex feature. Check syntax and literal values.") from None


def _apply(path, source, index, edits) -> bytes:
    previous = None
    pending = {}
    for edit in edits:
        key = (edit.kind, edit.name)
        if key not in index or key in pending:
            raise _error("Choose each feature once from the current index.")
        item, original = index[key]
        if item["sha256"] != edit.sha256:
            raise _error("Feature changed. Inspect the current version before editing.")
        restored = None
        if edit.value is None:
            if previous is None:
                old_path = resolve_inside(path.parent, "restore.py", "restore")
                old = read_source(old_path)
                previous = _index(old_path, old)
            if key not in previous:
                raise _error("That feature is absent from the selected version.")
            old_item, _ = previous[key]
            restored = old[old_item["start"]:old_item["end"]]
        pending[key] = (item["start"], item["end"], _replacement(original, edit, restored))

    growth = sum(len(value) - (end - start) for start, end, value in pending.values())
    if len(source) + growth > MAX_SOURCE_BYTES:
        raise _error("The edited model would exceed the size limit.")
    candidate = source
    for start, end, replacement in sorted(pending.values(), reverse=True):
        candidate = candidate[:start] + replacement + candidate[end:]
    if candidate == source:
        raise _error("This edit would leave the model unchanged.")
    if _index(path, candidate).keys() != index.keys():
        raise _error("The edit changed the set of features.")
    return candidate
