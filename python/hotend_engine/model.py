"""Loading and running a model script (docs/PROTOCOL.md section 2).

Guarantees:
- `PARAMS` is read from the source as a literal and validated before any of the script runs,
  so a script with bad parameters never executes.
- Request values are merged over the defaults and nothing is clamped: an unknown, non-numeric
  or out-of-range value raises ModelError naming the parameter.
- Every failure caused by the script is a ModelError with the line in the script and a
  traceback that contains only the script's own frames.
- What the script prints is captured and returned, never written to the worker's stdout.
- `CONTRACT`, `ASSEMBLY`, `MOTION`, `PRINT`, `TEST_PIECES` and `USE`, when a script has them, are read
  the same way as `PARAMS` (literals, never executed) and validated strictly against
  `hotend_fit.contract` before any of the script runs; a declaration that does not validate
  is a ModelError that names the bad field. `check_declared_parts` then holds them against
  the parts `build` returned, `check_use_grips` refuses a USE that says grips beside a loose
  pocket for what it holds, and `check_use_holds` holds USE's `holds` against the
  references and components the build used.
"""

from __future__ import annotations

import ast
import contextlib
import inspect
import io
import math
import re
import traceback
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .context import BuildContext
from .errors import ModelError

NAME_RE = re.compile(r"[a-z][a-z0-9_]{0,31}\Z")
# `web`: the number was found on the web and recorded as a research note of the project;
# the spec names the note in `source`. Hotend shows such a number with its page and asks
# the maker to confirm it (docs/WEB_RESEARCH.md).
PROVENANCES = ("measured", "standard", "calibrated", "guessed", "style", "web")
UNITS = ("mm", "deg", "count", "ratio", "g")
SPEC_KEYS = ("default", "min", "max", "unit", "label", "provenance", "source")
NOTE_ID_RE = re.compile(r"r[0-9]{1,6}\Z")
MAX_PARAMS = 64
MAX_PARTS = 64
MAX_SOURCE_BYTES = 512 * 1024
STDOUT_LIMIT = 16_000


class Params(dict):
    """Parameter values by name; `p["width"]` and `p.width` both work."""

    def __getattr__(self, name: str) -> Any:
        try:
            return self[name]
        except KeyError:
            raise AttributeError(
                f"no parameter named {name!r}; PARAMS defines: {', '.join(self) or 'nothing'}"
            ) from None


@dataclass
class LoadedModel:
    path: Path
    filename: str
    source: str
    code: Any
    param_specs: dict[str, dict]
    params_line: int | None
    build_line: int | None
    # Validated declarations (hotend_fit.contract objects), None when the script has none.
    contract: Any = None
    assembly: Any = None
    motion: Any = None
    laws: Any = None
    print_hints: Any = None
    test_pieces: Any = None
    use: Any = None
    declaration_lines: dict[str, int] = field(default_factory=dict)


class StdoutCapture:
    """Collects the script's prints, keeping at most STDOUT_LIMIT bytes."""

    def __init__(self) -> None:
        self._buffer = io.StringIO()

    @contextlib.contextmanager
    def capturing(self):
        with contextlib.redirect_stdout(self._buffer):
            yield

    def text(self) -> tuple[str, bool]:
        raw = self._buffer.getvalue().encode("utf-8", errors="replace")
        if len(raw) <= STDOUT_LIMIT:
            return raw.decode("utf-8", errors="replace"), False
        return raw[:STDOUT_LIMIT].decode("utf-8", errors="ignore"), True


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _source_line(source: str, line: int | None) -> str:
    lines = source.splitlines()
    if line is None or not 1 <= line <= len(lines):
        return ""
    return lines[line - 1].strip()


def _rule_error(model: LoadedModel | None, type_: str, message: str, line: int | None,
                filename: str = "", source: str = "") -> ModelError:
    filename = model.filename if model else filename
    source = model.source if model else source
    trace = ""
    if line is not None:
        trace = f'  File "{filename}", line {line}\n    {_source_line(source, line)}\n'
    return ModelError(type_, message, line, f"{trace}{type_}: {message}")


def validate_param_specs(raw: Any) -> dict[str, dict]:
    """Check a literal PARAMS value and return the specs with `unit` and `label` filled in.

    Raises ValueError with a message that names the parameter and the rule it broke.
    """
    if not isinstance(raw, dict):
        raise ValueError("PARAMS must be a dict of parameter specs")  # noqa: TRY004
    if len(raw) > MAX_PARAMS:
        raise ValueError(f"PARAMS has {len(raw)} parameters; the limit is {MAX_PARAMS}")
    specs: dict[str, dict] = {}
    for name, spec in raw.items():
        if not isinstance(name, str) or not NAME_RE.match(name):
            raise ValueError(
                f"parameter name {name!r} is not allowed; use lower-case letters, digits and "
                "underscores, starting with a letter, at most 32 characters"
            )
        if not isinstance(spec, dict):
            raise ValueError(  # noqa: TRY004 - one exception type for every broken rule
                f"parameter {name!r}: the spec must be a dict, got {spec!r}"
            )
        unknown = [key for key in spec if key not in SPEC_KEYS]
        if unknown:
            raise ValueError(
                f"parameter {name!r}: unknown key(s) {', '.join(map(repr, unknown))}; "
                f"allowed keys are {', '.join(SPEC_KEYS)}"
            )
        if "default" not in spec:
            raise ValueError(f"parameter {name!r}: 'default' is required")
        for key in ("default", "min", "max"):
            if key in spec and not _is_number(spec[key]):
                raise ValueError(f"parameter {name!r}: {key!r} must be a number, got {spec[key]!r}")
        low, high, default = spec.get("min"), spec.get("max"), spec["default"]
        if low is not None and high is not None and low > high:
            raise ValueError(f"parameter {name!r}: min {low} is greater than max {high}")
        if (low is not None and default < low) or (high is not None and default > high):
            raise ValueError(
                f"parameter {name!r}: default {default} is outside its range "
                f"[{'-inf' if low is None else low}, {'inf' if high is None else high}]"
            )
        provenance = spec.get("provenance")
        if provenance not in PROVENANCES:
            raise ValueError(
                f"parameter {name!r}: 'provenance' must be one of {', '.join(PROVENANCES)}, "
                f"got {provenance!r}"
            )
        source = spec.get("source")
        if provenance == "web":
            if not isinstance(source, str) or not NOTE_ID_RE.match(source):
                raise ValueError(
                    f"parameter {name!r}: a 'web' parameter needs 'source', the id of the "
                    f"research note the number was recorded under (like 'r1'), got {source!r}; "
                    "record the number with record_source first"
                )
        elif source is not None:
            raise ValueError(
                f"parameter {name!r}: 'source' goes only with the provenance 'web', "
                f"not with {provenance!r}"
            )
        unit = spec.get("unit", "mm")
        if unit not in UNITS:
            raise ValueError(
                f"parameter {name!r}: 'unit' must be one of {', '.join(UNITS)}, got {unit!r}"
            )
        if unit == "count" and any(
            float(spec[key]) != int(spec[key]) for key in ("default", "min", "max") if key in spec
        ):
            raise ValueError(f"parameter {name!r}: a 'count' parameter needs whole numbers")
        label = spec.get("label", name)
        if not isinstance(label, str) or not 1 <= len(label) <= 80:
            raise ValueError(f"parameter {name!r}: 'label' must be text of 1 to 80 characters")
        specs[name] = {**spec, "unit": unit, "label": label}
    return specs


def build_params(specs: dict[str, dict], request: Any) -> Params:
    """Carry an active size into a compatible rewrite. An explicit edit takes priority.

    Keep this decision identical in the worker and the isolated script process. If a
    tighter range now excludes an inherited value, report the conflict instead of clamping.
    """
    inherited = {
        name: old.value for name, old in request.saved_parameters.items()
        if (spec := specs.get(name)) is not None
        and spec["unit"] == old.unit and spec["default"] == old.default
        and spec["provenance"] == old.provenance and spec["label"] == old.label
        and spec.get("source") == old.source
    }
    return merge_params(specs, {**inherited, **request.params})


def merge_params(specs: dict[str, dict], given: dict[str, Any]) -> Params:
    """Defaults overlaid with the request's values. Raises ValueError naming a bad parameter."""
    values = Params()
    for name in given:
        if name not in specs:
            raise ValueError(
                f"unknown parameter {name!r}; the model defines: {', '.join(specs) or 'none'}"
            )
    for name, spec in specs.items():
        value = given.get(name, spec["default"])
        if not _is_number(value):
            raise ValueError(f"parameter {name!r} must be a number, got {value!r}")
        low, high = spec.get("min"), spec.get("max")
        if (low is not None and value < low) or (high is not None and value > high):
            raise ValueError(
                f"parameter {name!r} = {value} is outside its allowed range "
                f"[{'-inf' if low is None else low}, {'inf' if high is None else high}]"
            )
        if spec["unit"] == "count":
            if float(value) != int(value):
                raise ValueError(f"parameter {name!r} is a count and must be whole, got {value}")
            values[name] = int(value)
        else:
            values[name] = float(value)
    return values


def load_model(path: Path, *, declarations_only: bool = False) -> LoadedModel:
    """Read, parse and statically validate a model script without running it."""
    return parse_model(path, read_source(path), declarations_only=declarations_only)[0]


def read_source(path: Path) -> bytes:
    """Keep original bytes, including the line endings used by a feature edit."""
    try:
        with path.open("rb") as source:
            return source.read(MAX_SOURCE_BYTES + 1)
    except OSError as exc:
        raise ModelError("ModelNotFound", f"cannot read the model script {path.name}: {exc}") from exc


def parse_model(path: Path, raw: bytes, *, declarations_only: bool = False) -> tuple[LoadedModel, ast.Module]:
    """The same static checks for a stored script and an in-memory candidate."""
    filename = path.name
    if len(raw) > MAX_SOURCE_BYTES:
        raise ModelError("ModelTooLarge", f"the model script is larger than {MAX_SOURCE_BYTES} bytes")
    try:
        source = raw.decode("utf-8")
        tree = ast.parse(source, filename=filename)
        code = compile(tree, filename, "exec")
    except (SyntaxError, UnicodeDecodeError, ValueError) as exc:
        line = getattr(exc, "lineno", None)
        message = getattr(exc, "msg", None) or str(exc)
        text = (getattr(exc, "text", None) or "").rstrip("\n")
        trace = f'  File "{filename}", line {line}\n    {text.strip()}\n' if line else ""
        raise ModelError(
            "SyntaxError", message, line, f"{trace}{type(exc).__name__}: {message}"
        ) from exc

    def rule(type_: str, message: str, line: int | None) -> ModelError:
        return _rule_error(None, type_, message, line, filename, source)

    assignments = [
        node
        for node in tree.body
        if (isinstance(node, ast.Assign)
            and any(isinstance(t, ast.Name) and t.id == "PARAMS" for t in node.targets))
        or (isinstance(node, ast.AnnAssign)
            and isinstance(node.target, ast.Name) and node.target.id == "PARAMS")
    ]
    if not assignments:
        raise rule(
            "ParamsError",
            "the model script must define PARAMS = {...} at the top level (it may be empty)",
            None,
        )
    if len(assignments) > 1:
        raise rule("ParamsError", "PARAMS is assigned more than once", assignments[1].lineno)
    node = assignments[0]
    try:
        literal = ast.literal_eval(node.value) if node.value is not None else None
    except (ValueError, TypeError, SyntaxError, MemoryError, RecursionError):
        raise rule(
            "ParamsError",
            "PARAMS must be a literal dict: numbers and strings only, no names, expressions "
            "or function calls",
            node.lineno,
        ) from None
    try:
        specs = validate_param_specs(literal)
    except ValueError as exc:
        raise rule("ParamsError", str(exc), node.lineno) from None

    builds = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "build"]
    if not builds and not declarations_only:
        raise rule(
            "BuildMissing", "the model script must define a top-level function build(p, ctx)", None
        )
    loaded = LoadedModel(path, filename, source, code, specs, node.lineno, builds[-1].lineno if builds else 0)
    _load_declarations(loaded, tree)
    return loaded, tree


# name in the script -> (attribute of LoadedModel, error type, parser in hotend_fit.contract)
_DECLARATIONS = {
    "CONTRACT": ("contract", "ContractError", "parse_contract"),
    "ASSEMBLY": ("assembly", "AssemblyError", "parse_assembly"),
    "MOTION": ("motion", "MotionError", "parse_motion"),
    "LAWS": ("laws", "LawError", "parse_laws"),
    "PRINT": ("print_hints", "PrintError", "parse_print"),
    "TEST_PIECES": ("test_pieces", "TestPiecesError", "parse_test_pieces"),
    "USE": ("use", "UseError", "parse_use"),
}


def _load_declarations(model: LoadedModel, tree: ast.Module) -> None:
    """Read CONTRACT, ASSEMBLY, MOTION, PRINT, TEST_PIECES and USE from the source as literals and
    validate them."""
    for name, (attribute, error_type, parser) in _DECLARATIONS.items():
        nodes = [
            node for node in tree.body
            if (isinstance(node, ast.Assign)
                and any(isinstance(t, ast.Name) and t.id == name for t in node.targets))
            or (isinstance(node, ast.AnnAssign)
                and isinstance(node.target, ast.Name) and node.target.id == name)
        ]
        if not nodes:
            continue
        if len(nodes) > 1:
            raise _rule_error(model, error_type, f"{name} is assigned more than once",
                              nodes[1].lineno)
        node = nodes[0]
        if name in ("MOTION", "LAWS"):
            # literal_eval silently keeps only the last duplicate key. A path
            # must describe the same motion a reader sees in the script.
            for item in ast.walk(node):
                if isinstance(item, ast.Set):
                    raise _rule_error(model, error_type, f"{name} needs ordered lists", item.lineno)
                if isinstance(item, ast.Dict):
                    keys = [k.value for k in item.keys
                            if isinstance(k, ast.Constant) and isinstance(k.value, str)]
                    if len(set(keys)) != len(item.keys):
                        raise _rule_error(model, error_type, f"{name} needs unique text keys",
                                          item.lineno)
        try:
            literal = ast.literal_eval(node.value) if node.value is not None else None
        except (ValueError, TypeError, SyntaxError, MemoryError, RecursionError):
            raise _rule_error(
                model, error_type,
                f"{name} must be a literal dict: numbers, text and lists only, no names, "
                "expressions or function calls",
                node.lineno,
            ) from None
        try:
            from pydantic import ValidationError

            from hotend_fit import contract as declarations
        except ImportError:
            raise _rule_error(
                model, error_type,
                f"{name} needs the hotend_fit package, which is not installed in this engine",
                node.lineno,
            ) from None
        try:
            if name == "LAWS":
                from hotend_fit.laws import parse_laws
                parsed = parse_laws(literal, model.param_specs)
            else:
                parsed = getattr(declarations, parser)(literal)
                if name == "CONTRACT":
                    for req in parsed.requirements:
                        if (req.kind == "stability" and req.mass is not None
                                and model.param_specs.get(req.mass, {}).get("unit") != "g"):
                            raise ValueError(
                                f"stability {req.id} needs a mass parameter in grams (unit g)"
                            )
        except ValidationError as exc:
            raise _rule_error(
                model, error_type,
                f"{name} is not valid: {declarations.describe_errors(exc)}", node.lineno,
            ) from None
        except (ValueError, RecursionError, OverflowError) as exc:
            raise _rule_error(model, error_type, str(exc)[:500], node.lineno) from None
        setattr(model, attribute, parsed)
        model.declaration_lines[name] = node.lineno
    if model.test_pieces is not None:
        _check_tests_named(model)
    if model.use is not None:
        _check_use_ties(model)


def piece_question_id(around: str) -> str:
    """The id of the question a device feature asks (`<component>_<feature>`, at most 32
    characters, as `hotend_fit.components.Component.questions` writes it)."""
    return around.replace(".", "_", 1)[:32]


def _check_tests_named(model: LoadedModel) -> None:
    """Every name in a TEST_PIECES entry's `tests` is a size of PARAMS, a requirement of
    CONTRACT or, for a piece `around` a device feature, that feature's question."""
    requirements = {r.id for r in model.contract.requirements} if model.contract else set()
    for name, piece in model.test_pieces.pieces.items():
        known = set(model.param_specs) | requirements
        if piece.around is not None:
            known.add(piece_question_id(piece.around))
        unknown = [entry for entry in piece.tests or () if entry not in known]
        if unknown:
            raise _rule_error(
                model, "TestPiecesError",
                f"TEST_PIECES {name!r} tests {', '.join(map(repr, unknown))}, which is neither "
                "a size in PARAMS nor a requirement of CONTRACT",
                model.declaration_lines.get("TEST_PIECES"),
            )


# The provenances of a size a measurement by the maker settles.
MEASURABLE = ("guessed", "web", "measured")


def _use_error(model: LoadedModel, message: str) -> ModelError:
    return _rule_error(model, "UseError", message, model.declaration_lines.get("USE"))


def _check_use_ties(model: LoadedModel) -> None:
    """The use contract's ties within the script: every proof names a requirement of CONTRACT
    (and an aspect its kind has), a piece of TEST_PIECES or a measurable size of PARAMS, and
    every caveat handled by a characteristic of this USE. These depend on the script alone, so
    they are model errors on every build."""
    from hotend_fit.contract import USE_ASPECTS

    use = model.use
    if use.needs and use.is_contract:
        raise _use_error(model, "USE lists both needs and characteristics; write "
                                "characteristics only")
    requirements = {r.id: r for r in model.contract.requirements} if model.contract else {}
    pieces = set(model.test_pieces.pieces) if model.test_pieces else set()
    for item in use.characteristics:
        proof, at = item.proof, f"USE characteristic {item.id}"
        if proof.requirement is not None:
            requirement = requirements.get(proof.requirement)
            if requirement is None:
                raise _use_error(model, f"{at}: proof requirement {proof.requirement} is not a "
                                        "requirement of CONTRACT")
            if item.part and requirement.parts_named() and item.part not in requirement.parts_named():
                raise _use_error(model, f"{at}: proof requirement {proof.requirement} measures a "
                                        f"different part from {item.part}")
            if requirement.kind == "dimension" and requirement.axis is None:
                raise _use_error(model, f"{at}: requirement {proof.requirement} is of kind "
                                        "dimension, which nothing measures; prove it by a check, "
                                        "a test piece or a measurement")
            if proof.aspect is not None:
                aspects = USE_ASPECTS.get(requirement.kind, ())
                if proof.aspect not in aspects:
                    raise _use_error(model, (
                        f"{at}: requirement {proof.requirement} is of kind {requirement.kind}, "
                        f"which has no aspect {proof.aspect}; "
                        + (f"its aspects are {', '.join(aspects)}" if aspects
                           else "prove it by the requirement itself")))
                if proof.aspect == "hold" and requirement.fit_class != "hold":
                    raise _use_error(model, (
                        f"{at}: aspect hold reads a requirement with fit_class hold; "
                        f"{proof.requirement} has {requirement.fit_class or 'none'}"))
        elif proof.test_piece is not None and proof.test_piece not in pieces:
            raise _use_error(model, f"{at}: proof test_piece {proof.test_piece} is not a piece of "
                                    "TEST_PIECES")
        elif proof.measure is not None:
            spec = model.param_specs.get(proof.measure)
            if spec is None:
                raise _use_error(model, f"{at}: proof measure {proof.measure} is not a parameter "
                                        "of PARAMS")
            provenance = spec.get("provenance")
            if provenance == "style":
                raise _use_error(model, f"{at}: parameter {proof.measure} is a style choice; a "
                                        "measurement proves only a guessed, web or measured "
                                        "size")
            if provenance not in MEASURABLE:
                raise _use_error(model, (
                    f"{at}: parameter {proof.measure} is {provenance}, which a measurement by "
                    "the maker does not settle; a measurement proves only a guessed, web or "
                    "measured size"))
    ids = {item.id for item in use.characteristics}
    for caveat in use.caveats:
        if caveat.handled_by is not None and caveat.handled_by not in ids:
            raise _use_error(model, f"USE caveat {caveat.id}: handled_by {caveat.handled_by} is "
                                    "not a characteristic of this USE")


def check_use_parts(model: LoadedModel, part_names: list[str]) -> None:
    """Raise ModelError when a characteristic of USE names a part `build` did not return."""
    if model.use is None:
        return
    for item in model.use.characteristics:
        if item.part is not None and item.part not in part_names:
            raise _use_error(model, f"USE characteristic {item.id}: part {item.part} is not a "
                                    "part build returns")


REQUIRE_USE_TEXT = (
    "Declare USE with at least one characteristic: what the part must do, what in the model "
    "delivers it, and how that is proven (read_docs \"use contract\")")


def check_use_required(model: LoadedModel, family: str) -> None:
    """On a write by the assistant (the request's `checks.require_use`): USE must be the use
    contract with at least one characteristic, and a kind with a card must declare everything
    the card requires (`hotend_fit.kinds.missing`). Raises ModelError."""
    use = model.use
    if use is None or not use.characteristics:
        raise _rule_error(model, "UseError", REQUIRE_USE_TEXT,
                          model.declaration_lines.get("USE") or model.params_line)
    from hotend_fit.kinds import card_error

    requirements = {r.id: r for r in model.contract.requirements} if model.contract else {}
    message = card_error(use, family, requirements)
    if message:
        raise _use_error(model, message)


def check_declared_parts(model: LoadedModel, part_names: list[str]) -> None:
    """Raise ModelError when CONTRACT, ASSEMBLY, MOTION, PRINT or TEST_PIECES names a part `build`
    did not return."""
    declared = (
        ("CONTRACT", "ContractError", model.contract.parts if model.contract else ()),
        ("ASSEMBLY", "AssemblyError", model.assembly.parts_named() if model.assembly else ()),
        ("MOTION", "MotionError", model.motion.parts_named() if model.motion else ()),
        ("PRINT", "PrintError", tuple(model.print_hints.parts) if model.print_hints else ()),
        ("TEST_PIECES", "TestPiecesError",
         tuple(piece.part for piece in model.test_pieces.pieces.values())
         if model.test_pieces else ()),
    )
    for name, error_type, named in declared:
        missing = [part for part in named if part not in part_names]
        if missing:
            raise _rule_error(
                model, error_type,
                f"{name} names part(s) {', '.join(map(repr, missing))}, but build returned "
                f"{', '.join(map(repr, part_names))}",
                model.declaration_lines.get(name),
            )


def check_use_holds(model: LoadedModel, used: set[str]) -> None:
    """Raise ModelError when USE `holds` names neither a reference nor a component the build
    used (`used`: the references with a pocket and the components the build took)."""
    holds = model.use.holds if model.use is not None else None
    if holds is not None and holds not in used:
        raise _rule_error(
            model, "UseError",
            f"USE holds {holds}, which is neither a reference nor a component the build used",
            model.declaration_lines.get("USE"),
        )


def check_use_grips(model: LoadedModel, pockets: list) -> None:
    """Raise ModelError when USE says the part grips its thing (`needs` lists `grips`) but a
    pocket for `holds` has a fit that holds nothing in (`loose` or `cradle`): a contradiction
    within one script. Only the version that has it is refused."""
    use = model.use
    if use is None or use.holds is None or "grips" not in use.needs:
        return
    for pocket in pockets:
        if pocket.reference.name == use.holds and pocket.fit in ("loose", "cradle"):
            raise _rule_error(
                model, "UseError",
                "a holding fit never resolves to the loose class: USE says grips, so pocket "
                f"{pocket.name} for {use.holds} needs fit \"hold\", not {pocket.fit}",
                model.declaration_lines.get("USE"),
            )


def _script_error(model: LoadedModel, exc: BaseException) -> ModelError:
    """ModelError for an exception raised while running the script, trimmed to its frames."""
    frames = [f for f in traceback.extract_tb(exc.__traceback__) if f.filename == model.filename]
    lines = []
    for frame in frames:
        lines.append(f'  File "{model.filename}", line {frame.lineno}, in {frame.name}\n')
        text = _source_line(model.source, frame.lineno)
        if text:
            lines.append(f"    {text}\n")
    line = frames[-1].lineno if frames else None
    if isinstance(exc, SyntaxError) and exc.filename == model.filename:
        line = exc.lineno
    message = str(exc) or type(exc).__name__
    summary = "".join(traceback.format_exception_only(type(exc), exc)).strip()
    return ModelError(
        type(exc).__name__,
        message[:4000],
        line,
        ("Traceback (model script frames only):\n" + "".join(lines) if lines else "")
        + summary[:4000],
    )


def law_params(model: LoadedModel, params: Params) -> Params:
    """Use the same dimensions for CAD and the rules. Never persist a derived slider."""
    if model.laws is None:
        return Params(params)
    try:
        computed = Params(model.laws.dimensions(params))
        for name, rule in model.laws.rules.items():
            if not rule.holds(params):
                raise ValueError(f"Dimension rule {name} failed: {rule.text}")
            cad = model.laws.cad_rules.get(name)
            if cad and not cad.holds(computed):
                raise ValueError(f"Rounding a derived CAD input breaks {name}: {rule.text}")
    except (ValueError, ArithmeticError) as error:
        raise _rule_error(model, "LawError", str(error), model.declaration_lines["LAWS"]) from None
    return computed


def run_build(
    model: LoadedModel, params: Params, ctx: BuildContext, capture: StdoutCapture
) -> Any:
    """Execute the script and call build(p, ctx). Returns whatever build returned."""
    # Sweep and sampler builds also take this path before any script executes.
    computed = law_params(model, params)
    namespace: dict[str, Any] = {"__name__": "hotend_model", "__file__": model.filename}
    set_params = getattr(getattr(ctx, "fit", None), "set_params", None)
    if callable(set_params):
        # `ctx.thing` reads the sizes of a declared thing from these, by parameter name.
        set_params(params, model.param_specs)
    try:
        with capture.capturing():
            exec(model.code, namespace)  # noqa: S102 - running the model is this module's job
            build = namespace.get("build")
            if not callable(build):
                raise _rule_error(
                    model, "BuildMissing", "build is not a function", model.build_line
                )
            try:
                inspect.signature(build).bind(params, ctx)
            except TypeError:
                raise _rule_error(
                    model,
                    "BuildSignature",
                    "build must accept exactly two arguments: build(p, ctx)",
                    model.build_line,
                ) from None
            return build(computed, ctx)
    except ModelError:
        raise
    except KeyboardInterrupt:
        raise
    except BaseException as exc:  # SystemExit and friends are model errors too
        raise _script_error(model, exc) from exc


def rule_error(model: LoadedModel, type_: str, message: str, line: int | None = None) -> ModelError:
    """A ModelError for a broken rule, pointing at `line` (default: the build function)."""
    return _rule_error(model, type_, message, model.build_line if line is None else line)
