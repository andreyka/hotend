"""The `docs` op: search the signatures and docstrings of the installed CAD libraries.

The index is built by importing build123d, bd_warehouse and (when installed) hotend_fit and
reading their public classes, functions and methods, so every excerpt matches the pinned
versions exactly. Nothing is cached on disk; building the index takes about as long as
importing the libraries.

Recipes. Each module of `hotend_fit.recipes` is a short model script (PARAMS, build) and is
one entry of kind `recipe`, named `hotend_fit.recipes.<name>`: its `doc` is the module's
docstring followed by the script's code (the docstring left out), so an answer carries code
that builds at its defaults in PLA and PETG. Only the docstring is searched, not the code,
and the words of the recipe's name and of its `Tags:` line count as name words, so "keyhole"
or "magnet pocket" finds the recipe and an API question is not answered with recipes. A
recipe is cut at MAX_RECIPE_DOC_CHARS, so its whole script, USE included, is shown.

Kind cards. Each card of `hotend_fit.kinds` is one entry of kind `kind`, named
`hotend_fit.kinds.<kind>`, whose name words are "kind" and the kind, so `read_docs "kind case"`
finds it first; its `doc` is the card in plain words (`hotend_fit.kinds.card_text`), cut at
MAX_KIND_DOC_CHARS.

Guides. The query "portable" finds compact build123d examples. These are operations
to embed in a model script, independent of the optional hotend_fit package.
"""

from __future__ import annotations

import importlib
import importlib.metadata
import importlib.util
import inspect
import math
import pkgutil
import re
from dataclasses import dataclass

PACKAGES = ("build123d", "bd_warehouse", "hotend_fit")
DISTRIBUTIONS = {"build123d": "build123d", "bd_warehouse": "bd-warehouse",
                 "hotend_fit": "hotend-python"}
MAX_DOC_CHARS = 1600
# A kind card is read whole: what a USE of the kind must declare does not fit the cut of an
# API entry. The core shows a kind entry up to the same length (gateway/render.rs).
MAX_KIND_DOC_CHARS = 3000
# A recipe is read whole too: its docstring and its whole script, whose USE answers its kind's
# card (characteristics and caveats). The core shows a recipe entry up to the same length.
MAX_RECIPE_DOC_CHARS = 5400
# A name that has a query word only in another form than typed, while another entry is named
# for that word, counts this much of a name match (search). A design choice: half is enough
# to put `Hole` before `Face.make_holes` for "make a hole" and moves nothing else on the
# test queries (tests/engine/test_engine_geometry.py).
STEM_ONLY = 0.5
# The verbs a request starts with ("add a hole", "create a box"). When another word of the
# query names an entry, a name match on the leading verb counts STEM_ONLY of its weight, so
# `Hole` comes before `add`. A design choice, kept to these two: "make" is left out because
# `Face.make_holes` answers "make a hole" second.
LEAD_VERBS = ("add", "create")
# Preserve standalone uppercase declaration words (LAWS, TEST_PIECES).
# Mixed-case API names still split at capitals as before.
_WORD = re.compile(r"(?<![A-Za-z0-9])[A-Z]{2,}(?![A-Za-z0-9])|[A-Za-z][a-z0-9]*|[0-9]+")


@dataclass
class Entry:
    name: str
    kind: str
    module: str
    signature: str
    doc: str
    name_tokens: frozenset[str]
    doc_tokens: dict[str, int]
    # The words of the name (and a recipe's tags) as written, lower case, not stemmed.
    name_words: frozenset[str] = frozenset()

    @property
    def own(self) -> str:
        """The last part of the name, lower case: `hole` for `build123d.Hole`."""
        return self.name.rsplit(".", 1)[-1].lower()


def _words(text: str) -> frozenset[str]:
    return frozenset(word.lower() for word in _WORD.findall(text))


def _stem(word: str) -> str:
    """A crude stem: one of a few endings taken off. A final "e" goes last, so that "hinge",
    "hinged" and "hinges" meet, as do "slide" and "sliding"."""
    word = word.lower()
    for suffix in ("ing", "es", "ed", "s", "e"):
        if len(word) > len(suffix) + 2 and word.endswith(suffix):
            return word[: -len(suffix)]
    return word


def tokens(text: str) -> list[str]:
    """Lower-cased word stems; CamelCase and snake_case names are split into their words."""
    return [_stem(w) for w in _WORD.findall(text)]


def _signature(obj: object) -> str:
    try:
        return str(inspect.signature(obj))  # type: ignore[arg-type]
    except (TypeError, ValueError):
        return ""


def _entry(name: str, kind: str, module: str, obj: object) -> Entry | None:
    doc = inspect.getdoc(obj) or ""
    signature = "" if kind == "property" else _signature(obj)
    if not doc and not signature:
        return None
    counts: dict[str, int] = {}
    for token in tokens(doc):
        counts[token] = counts.get(token, 0) + 1
    short = name.split(".", 1)[-1]
    return Entry(name, kind, module, signature, doc, frozenset(tokens(short)), counts,
                 _words(short))


def _module_entries(module, public_root: object | None) -> list[Entry]:
    entries = []
    exported = set(getattr(public_root, "__all__", ())) if public_root is not None else set()
    for attr, obj in vars(module).items():
        if attr.startswith("_") or getattr(obj, "__module__", None) != module.__name__:
            continue
        prefix = public_root.__name__ if attr in exported else module.__name__  # type: ignore[union-attr]
        qualified = f"{prefix}.{attr}"
        if inspect.isclass(obj):
            entry = _entry(qualified, "class", module.__name__, obj)
            if entry:
                entries.append(entry)
            for member_name, member in vars(obj).items():
                if member_name.startswith("_"):
                    continue
                if isinstance(member, property):
                    kind, target = "property", member.fget
                elif isinstance(member, (staticmethod, classmethod)):
                    kind, target = "method", member.__func__
                elif inspect.isfunction(member):
                    kind, target = "method", member
                else:
                    continue
                entry = _entry(f"{qualified}.{member_name}", kind, module.__name__, target)
                if entry:
                    entries.append(entry)
        elif inspect.isfunction(obj):
            entry = _entry(qualified, "function", module.__name__, obj)
            if entry:
                entries.append(entry)
    return entries


def build_index() -> tuple[list[Entry], dict[str, str | None]]:
    """Index every installed package of PACKAGES. Returns (entries, versions)."""
    entries: list[Entry] = []
    versions: dict[str, str | None] = {}
    for package_name in PACKAGES:
        if importlib.util.find_spec(package_name) is None:
            versions[package_name] = None
            continue
        package = importlib.import_module(package_name)
        try:
            versions[package_name] = importlib.metadata.version(DISTRIBUTIONS[package_name])
        except importlib.metadata.PackageNotFoundError:
            versions[package_name] = getattr(package, "__version__", "unknown")
        modules = [package]
        for info in pkgutil.walk_packages(package.__path__, prefix=f"{package_name}."):
            try:
                modules.append(importlib.import_module(info.name))
            except Exception:  # noqa: BLE001, S112 - optional extras (VTK, Jupyter helpers)
                continue
        for module in modules:
            if module.__name__.startswith(RECIPES + "."):
                entry = _recipe_entry(module)
                if entry:
                    entries.append(entry)
            else:
                entries += _module_entries(module, package)
        if package_name == "build123d":
            from .docs_portable import GUIDES

            for topic, doc in GUIDES.items():
                name = f"portable.{topic}"
                entries.append(_text_entry(name, "guide", "hotend_engine.docs_portable", name, doc))
        if package_name == "hotend_fit":
            entries += _kind_entries()
    return entries, versions


def _text_entry(name: str, kind: str, module: str, title: str, doc: str) -> Entry:
    counts: dict[str, int] = {}
    for token in tokens(doc):
        counts[token] = counts.get(token, 0) + 1
    return Entry(name, kind, module, "", doc, frozenset(tokens(title)), counts, _words(title))


def _kind_entries() -> list[Entry]:
    """One entry per kind card of the installed hotend_fit (none without the module)."""
    try:
        from hotend_fit.kinds import card_text, cards
    except ImportError:
        return []
    return [_text_entry(f"hotend_fit.kinds.{kind}", "kind", "hotend_fit.kinds",
                        f"kind {kind}", card_text(card)) for kind, card in cards().items()]


RECIPES = "hotend_fit.recipes"
_TAGS = re.compile(r"^Tags:(.*)$", re.MULTILINE)


def _recipe_entry(module) -> Entry | None:
    """One recipe (module doc): its docstring, then its code without the docstring."""
    import ast

    doc = inspect.getdoc(module) or ""
    try:
        source = inspect.getsource(module)
    except (OSError, TypeError):
        return None
    tree = ast.parse(source)
    first = tree.body[0] if tree.body else None
    if (isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant)
            and isinstance(first.value.value, str)):
        source = "\n".join(source.splitlines()[first.end_lineno:])
    short = module.__name__.rsplit(".", 1)[1]
    found = _TAGS.search(doc)
    title = f"recipes.{short} {found.group(1) if found else ''}"
    counts: dict[str, int] = {}
    for token in tokens(doc):
        counts[token] = counts.get(token, 0) + 1
    return Entry(f"{RECIPES}.{short}", "recipe", module.__name__, "",
                 f"{doc}\n\n{source.strip()}\n", frozenset(tokens(title)), counts,
                 _words(title))


def search(entries: list[Entry], query: str, limit: int) -> list[dict]:
    """The `limit` best entries for the query: name matches count most, then docstring words,
    each weighted by how rare the word is across the index.

    Plural and inflected forms meet through the stem. But where some entry's own name is a
    word of the query exactly as typed (`Hole` for "make a hole"), an entry whose name has
    that word only in another form (`make_holes`) counts that name match at STEM_ONLY of its
    weight, so the entry named for the word comes first. Entries that have the word as typed
    keep their full weight, and a word no entry is named for ("holes") changes nothing.
    A leading verb (LEAD_VERBS) of a longer query that names an entry counts the same way."""
    wanted = list(dict.fromkeys(tokens(query)))
    if not wanted or not entries:
        return []
    owns = {entry.own for entry in entries}
    named = {_stem(word): word for word in _words(query) if word in owns}
    typed = [word.lower() for word in _WORD.findall(query)]
    verb = (_stem(typed[0]) if len(typed) > 1 and typed[0] in LEAD_VERBS
            and any(word in owns for word in typed[1:]) else None)
    frequency = {
        t: sum(1 for e in entries if t in e.name_tokens or t in e.doc_tokens) for t in wanted
    }
    # A human-readable recipe name is a request for the whole example.
    # Preserve API searches with underscores or qualified Python names.
    plain_query = " ".join(query.lower().split())
    scored = []
    for entry in entries:
        score = 0.0
        for token in wanted:
            if not frequency[token]:
                continue
            rarity = math.log(1 + len(entries) / frequency[token])
            if token in entry.name_tokens:
                weight = 6.0 * rarity / math.sqrt(len(entry.name_tokens))
                if token in named and named[token] not in entry.name_words:
                    weight *= STEM_ONLY
                if token == verb:
                    weight *= STEM_ONLY
                score += weight
            score += rarity * min(entry.doc_tokens.get(token, 0), 3) / 3
        if score > 0:
            if entry.kind in ("class", "function", "recipe", "kind"):
                score *= 1.25
            if entry.kind == "recipe" and plain_query == entry.own.replace("_", " "):
                # Give a complete title the weight of exact name words, even
                # when a recipe also has many discoverable tags.
                score += 6 * sum(math.log1p(len(entries) / frequency[t]) for t in wanted)
            scored.append((score, entry))
    scored.sort(key=lambda pair: (-pair[0], pair[1].name))
    results = []
    for score, entry in scored[:limit]:
        doc = entry.doc
        cut = {"kind": MAX_KIND_DOC_CHARS, "recipe": MAX_RECIPE_DOC_CHARS}.get(
            entry.kind, MAX_DOC_CHARS)
        if len(doc) > cut:
            doc = doc[:cut].rsplit("\n", 1)[0] + "\n[...]"
        results.append({
            "name": entry.name, "kind": entry.kind, "module": entry.module,
            "signature": entry.signature, "doc": doc, "score": round(score, 3),
        })
    return results
