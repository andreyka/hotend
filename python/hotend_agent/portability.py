"""Static compatibility hints for a maker's explicitly restricted Python target.

The target has no effect on execution permissions. Hotend's normal sandbox,
model validation, gateway checks and the destination's own tests still apply.
"""

from __future__ import annotations

import ast
import builtins
import re
import symtable
from dataclasses import dataclass

# One directive per line or a sentence specifying both lists. Keep identifiers
# case-sensitive. Do not infer an environment from mentions of a package.
_LINE = re.compile(r"(?im)^allowed (imports|builtins):[ \t]*([a-z0-9_, \t]+)\.?[ \t]*$")
_BOTH = re.compile(
    r"(?i)\ballows imports from ([\w, ]{1,300}?) and (?:the following )?builtins only:"
    r" ([\w, ]{1,1200})\."
)


def _names(text: str) -> frozenset[str] | None:
    items = frozenset(re.split(r"[,\s]+", text.strip())) - {"and"}
    if items == {"none"}:
        return frozenset()
    if not items or not all(name.isascii() and name.isidentifier() for name in items):
        return None
    return items


def _references(table: symtable.SymbolTable) -> set[str]:
    names = {s.get_name() for s in table.get_symbols() if s.is_referenced() and s.is_global()}
    for child in table.get_children():
        names.update(_references(child))
    return names


@dataclass(frozen=True)
class SourceTarget:
    imports: frozenset[str] | None
    functions: frozenset[str] | None

    @classmethod
    def parse(cls, text: object) -> SourceTarget | None:
        if not isinstance(text, str):
            return None
        lists = {key.lower(): _names(value) for key, value in _LINE.findall(text)}
        if both := _BOTH.search(" ".join(text.split())):
            lists.setdefault("imports", _names(both[1]))
            lists.setdefault("builtins", _names(both[2]))
        if all(value is None for value in lists.values()):
            return None
        return cls(lists.get("imports"), lists.get("builtins"))

    def conflict(self, code: object) -> str | None:
        if not isinstance(code, str) or len(code) > 200_000:
            return None
        try:
            tree = ast.parse(code)
            symbols = symtable.symtable(code, "<design>", "exec")
            references = _references(symbols)
        except (SyntaxError, ValueError, RecursionError, OverflowError):
            # The engine provides the authoritative source diagnostic.
            return None
        declared = {s.get_name() for s in symbols.get_symbols() if s.is_imported()
                    or s.is_assigned() or s.is_namespace()}
        errors = []
        if self.imports is not None:
            modules = set()
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    modules.update(alias.name.split(".")[0] for alias in node.names)
                elif isinstance(node, ast.ImportFrom):
                    modules.add("relative import" if node.level else (node.module or "").split(".")[0])
            if missing := modules - self.imports:
                errors.append("imports " + ", ".join(sorted(missing)[:6]))
        if self.functions is not None:
            missing = (references - declared - self.functions) & set(vars(builtins))
            if missing:
                errors.append("builtins " + ", ".join(sorted(missing)[:6]))
        if not errors:
            return None
        return ("Export target excludes " + " and ".join(errors)[:260]
                + ". Use supported equivalents without changing the geometry or parameters.")
