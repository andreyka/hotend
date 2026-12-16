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

# The core sends unfenced maker text. Recognize explicit lists only. A list can
# wrap before the next heading, including in a sentence naming both lists.
_HEADING = re.compile(
    r"(?i)\b(allowed imports:|allowed builtins:|allows\s+imports\s+from\b|"
    r"(?:and\s+(?:the\s+following\s+)?)?builtins\s+only:)"
)
# Match the core and engine source limit without importing a CAD worker here.
_MAX_SOURCE_BYTES = 512 * 1024

# Suggestions are conditional. Rewriting the AST could change evaluation order,
# iterator consumption, shadowing, or the types an operation returns.
_HINTS = {
    "reversed": "For a sliceable sequence, iterate over seq[::-1].",
    "enumerate": "For enumerate, track the index starting at the same offset.",
    "zip": "For ordinary zip on sequences, walk matching indices up to the shortest length.",
    "sorted": "For a list, sort a copy in place with the same key and direction.",
    "map": "For a single input, a generator expression can apply a function lazily.",
    "filter": "Use a generator expression with the same filtering condition.",
    "getattr": "For a required, fixed attribute, use direct attribute access.",
    "print": "Remove optional debug output.",
}


def _names(text: str, *, imports: bool, directive: bool) -> frozenset[str] | None:
    # Stop at a sentence boundary. A period within a dotted name is not a
    # boundary: never silently broaden a submodule to its parent package.
    body = re.split(r"[.;](?=\s|$)", text.strip(), maxsplit=1)[0]
    names = set()
    for line in body.splitlines():
        line = re.sub(r"^[-*]\s+", "", line.strip())
        line = re.sub(r"`(\w+)`", r"\1", line)
        items = set(re.split(r"[,\s]+", line.strip(", \t"))) - {"and"}
        if not items or not all(name.isascii() and name.isidentifier() for name in items):
            break
        # In prose or on subsequent lines, avoid absorbing an instruction.
        # Keep the original directive syntax allowing space-separated imports.
        if (imports and (names or not directive)
                and any(len(part.split()) > 1 for part in re.split(r",|\band\b", line))):
            break
        if not imports and names and not items <= vars(builtins).keys():
            break
        if items == {"none"} and not names:
            return frozenset()
        names.update(items)
    return frozenset(names) if names else None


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
        fields = _HEADING.split(text)
        lists = {}
        for heading, value in zip(fields[1::2], fields[2::2]):
            key = "imports" if "imports" in heading.lower() else "builtins"
            directive = heading.lower().startswith("allowed ")
            names = _names(value, imports=key == "imports", directive=directive)
            # Explicit directives take precedence over a sentence in the message.
            if names is not None and (directive or key not in lists):
                lists[key] = names
        if not lists:
            return None
        return cls(lists.get("imports"), lists.get("builtins"))

    def conflict(self, code: object) -> str | None:
        if not isinstance(code, str) or len(code) > _MAX_SOURCE_BYTES:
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
        hints = []
        if self.functions is not None:
            missing = (references - declared - self.functions) & set(vars(builtins))
            if missing:
                errors.append("builtins " + ", ".join(sorted(missing)[:6]))
                hints = [hint for name, hint in _HINTS.items() if name in missing][:3]
        if not errors:
            return None
        return " ".join([
            "Export target excludes " + " and ".join(errors)[:260] + ".",
            *hints,
            "Use supported equivalents without changing the geometry or parameters.",
        ])
