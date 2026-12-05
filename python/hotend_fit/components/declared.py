"""A thing the part holds or fits that is neither an installed component nor a reference file,
declared by the model from sizes of PARAMS: `ctx.thing` (docs/PROTOCOL.md section 4.7,
"Declared things").

    PARAMS = {"phone_w": {"default": 70, "provenance": "measured", "label": "Phone width"},
              "phone_h": {"default": 150, "provenance": "measured", "label": "Phone height"},
              "phone_d": {"default": 8, "provenance": "web", "source": "r2", "label": ...},
              "phone_r": {"default": 8, "provenance": "guessed", "label": ...}, ...}
    phone = ctx.thing("phone", width="phone_w", height="phone_h", depth="phone_d",
                      corner_radius="phone_r", edge_radius=None)
    pocket = phone.reference.pocket("hold", ctx=ctx, name="phone")

A declared thing is a component (`hotend_fit.components.Component`, origin `declared`): its
body is the rounded box of its sizes, built through the same envelope and the same checks as
a device file, and a pocket made for `thing.reference` is checked by `reference_fit` like any
other. It has no features and no rules.

Each size is given by the NAME of a parameter, never as a number: the parameter's provenance
is the size's standing (one source of truth), the slider shows it, a guessed size is a
question through the parameter's own machinery, a web size names its research note. A size
may be `measured`, `guessed`, `web` or `standard`; a style or calibrated parameter is no
size of a real thing and is refused. These sizes do not count against the few sliders a
model offers, like web numbers.

`edge_radius` is the rounding of the body's edges seen in section, a size of its own: `None`
leaves it unknown, never zero, and the thing asks for it; a parameter whose value is 0
states square edges. `corner_radius` (`None`: square) rounds the outline's corners.

The check rebuilds every declared thing from the parameter names alone, with its own values
and specs of them (`restore_things`): nothing but names crosses from the model's process.
"""

from __future__ import annotations

import math
from typing import Any

from . import NAME_RE, Component, ComponentError, Datum

THING_SIZES = ("width", "height", "depth", "corner_radius", "edge_radius")
OPTIONAL_SIZES = ("corner_radius", "edge_radius")
# The provenances of a parameter that may be a size of a real thing.
THING_PROVENANCES = ("measured", "guessed", "web", "standard")
# A design choice: the tolerance given to a size the model guessed or read off the web,
# about what a guess of a hand-held thing's size is good for. It describes the size; the
# check does not widen the room by it.
GUESS_TOLERANCE_MM = 0.5
# A measured size (the person's caliper reading, PERSON_TOLERANCE_MM) and a standard one.
MEASURED_TOLERANCE_MM = 0.1
STANDARD_TOLERANCE_MM = 0.05
MIN_SIZE_MM = 1.0
MAX_SIZE_MM = 600.0
MAX_THINGS = 8
MAX_LABEL_CHARS = 60
# A rounding is drawn as this many points along a quarter circle.
ROUND_POINTS = 5
SOURCE_KIND = "model_parameter"
FRAME = "origin at the centre of the outline on the back, +Z to the front, +Y to the top"
DECLARATION_KEYS = {"name", "label", "kind", "sizes"}


def _number(value: Any) -> bool:
    return (isinstance(value, (int, float)) and not isinstance(value, bool)
            and math.isfinite(value))


def _text(value: Any, what: str, default: str) -> str:
    if value is None:
        return default
    if (not isinstance(value, str) or not value.strip() or len(value) > MAX_LABEL_CHARS
            or not value.isprintable()):
        raise ComponentError(f"a thing's {what} is one plain line of at most "
                             f"{MAX_LABEL_CHARS} characters")
    return value.strip()


def _quarter(at: Any) -> list[list[float]]:
    return [at(math.radians(90.0 * i / (ROUND_POINTS - 1))) for i in range(ROUND_POINTS)]


def declaration(name: Any, sizes: dict, label: Any = None, kind: Any = None) -> dict:
    """The declaration of a thing as plain data: its name, label, kind and the parameter
    name of each size (None for a corner or edge not given). Raises ComponentError."""
    if not isinstance(name, str) or not NAME_RE.match(name):
        raise ComponentError(f"a thing's name is like 'phone' ([a-z][a-z0-9_]{{0,31}}), got "
                             f"{str(name)[:40]!r}")
    if not isinstance(sizes, dict) or set(sizes) != set(THING_SIZES):
        raise ComponentError("it is not the declaration of a thing")
    for size in THING_SIZES:
        value = sizes[size]
        if value is None and size in OPTIONAL_SIZES:
            continue
        if _number(value):
            raise ComponentError(
                f"thing {name}: {size} is the name of a PARAMS size (like '{name}_{size}'), "
                f"not a number: a thing's sizes are parameters, so their standing shows")
        if not isinstance(value, str) or not NAME_RE.match(value):
            raise ComponentError(f"thing {name}: {size} is the name of a PARAMS size, got "
                                 f"{str(value)[:40]!r}")
    return {"name": name, "label": _text(label, "label", name),
            "kind": _text(kind, "kind", "thing"), "sizes": dict(sizes)}


def _resolve(declared: dict, values: dict, specs: dict) -> dict:
    """{size: (parameter, value, provenance, note)} from this process's parameters, every
    size within the bounds. Raises ComponentError."""
    name = declared["name"]
    resolved: dict[str, Any] = {}
    for size in THING_SIZES:
        parameter = declared["sizes"][size]
        if parameter is None:
            resolved[size] = None
            continue
        if parameter not in specs or parameter not in values:
            raise ComponentError(f"thing {name}: {size} names {parameter!r}, which is not a "
                                 "parameter of PARAMS")
        spec = specs[parameter]
        provenance = spec.get("provenance")
        if provenance not in THING_PROVENANCES:
            raise ComponentError(
                f"thing {name}: {size} is parameter {parameter}, a {provenance} value; a size "
                f"of a real thing is {', '.join(THING_PROVENANCES)}")
        if spec.get("unit", "mm") != "mm":
            raise ComponentError(f"thing {name}: {size} is parameter {parameter}, which is not "
                                 "in mm")
        value = values[parameter]
        if not _number(value):
            raise ComponentError(f"thing {name}: parameter {parameter} is not a number")
        resolved[size] = (parameter, float(value), provenance, spec.get("source") or "")
    width, height, depth = (resolved[size][1] for size in ("width", "height", "depth"))
    for size, value in (("width", width), ("height", height), ("depth", depth)):
        if not MIN_SIZE_MM <= value <= MAX_SIZE_MM:
            raise ComponentError(f"thing {name}: {size} is {value:g} mm; a thing's size is from "
                                 f"{MIN_SIZE_MM:g} to {MAX_SIZE_MM:g} mm")
    corner = resolved["corner_radius"]
    if corner is not None and not 0 <= corner[1] <= min(width, height) / 2:
        raise ComponentError(f"thing {name}: corner_radius is {corner[1]:g} mm; it is from 0 to "
                             f"half the smaller of width and height ({min(width, height) / 2:g})")
    edge = resolved["edge_radius"]
    if edge is not None and not 0 <= edge[1] <= min(depth / 2, min(width, height) / 4 - 0.01):
        raise ComponentError(
            f"thing {name}: edge_radius is {edge[1]:g} mm; it is from 0 to half the depth "
            f"({depth / 2:g}) and less than a quarter of the smaller side")
    return resolved


def _raw(declared: dict, resolved: dict) -> dict:
    """The thing as the data of a component, for `Component`'s own checks."""
    sources: dict[str, dict] = {}

    def number(size: str, value: Any) -> dict:
        parameter, _, provenance, note = resolved[size]
        sources[parameter] = {"title": f"parameter {parameter}", "kind": SOURCE_KIND,
                              "note": note}
        if provenance == "measured":
            return {"value": value, "source": parameter, "provenance": "measured",
                    "confidence": "verified", "tolerance": MEASURED_TOLERANCE_MM}
        if provenance == "standard":
            return {"value": value, "source": parameter, "provenance": "standard",
                    "confidence": "verified", "tolerance": STANDARD_TOLERANCE_MM}
        said = (f"from research note {note}, not confirmed" if provenance == "web"
                else "a guess")
        return {"value": value, "source": parameter, "provenance": "guessed",
                "confidence": "unverified", "tolerance": GUESS_TOLERANCE_MM,
                "note": f"{size} ({parameter}) is {said}: measure it"}

    envelope = {size: number(size, resolved[size][1]) for size in ("width", "height", "depth")}
    corner = resolved["corner_radius"]
    if corner is not None and corner[1] > 0:
        r = corner[1]
        envelope["corner_profile"] = number("corner_radius", _quarter(
            lambda t: [r * (1 - math.cos(t)), r * (1 - math.sin(t))]))
    edge = resolved["edge_radius"]
    if edge is not None and edge[1] > 0:
        r, half = edge[1], resolved["depth"][1] / 2
        points = _quarter(lambda t: [r * (1 - math.cos(t)), half - r + r * math.sin(t)])
        points[0][1] = max(points[0][1], 0.0)
        points[-1][1] = half
        envelope["edge_profile"] = number("edge_radius", points)
    return {"schema": 1, "id": declared["name"], "name": declared["label"],
            "kind": declared["kind"], "units": "mm", "frame": FRAME, "sources": sources,
            "defaults": {}, "envelope": envelope, "features": [], "rules": {}}


class DeclaredThing(Component):
    """A thing declared by parameter names (`ctx.thing`). `declaration` is what the check
    rebuilds it from (names only); `resolved` gives each size's parameter, value and
    provenance; `edge_known` is False when the edge rounding was not given."""

    def __init__(self, declared: dict, values: dict, specs: dict) -> None:
        if not isinstance(declared, dict) or set(declared) != DECLARATION_KEYS:
            raise ComponentError("it is not the declaration of a thing")
        self.declaration = declaration(declared["name"], declared["sizes"],
                                       declared["label"], declared["kind"])
        self.resolved = _resolve(self.declaration, values, specs)
        self.edge_known = self.resolved["edge_radius"] is not None
        super().__init__(_raw(self.declaration, self.resolved), self.declaration["name"],
                         origin="declared")

    def standing(self, size: str) -> str:
        """The size's standing: its parameter's provenance, or `unknown` (an edge not given)
        or `square` (corners not given)."""
        entry = self.resolved[size]
        if entry is None:
            return "unknown" if size == "edge_radius" else "square"
        return entry[2]

    def _body_numbers(self) -> list[Datum]:
        found = super()._body_numbers()
        if not self.edge_known:
            # Unknown, not zero: a number with no value that is never proven.
            found.append(Datum("envelope.edge_radius", None, "mm", 0.0,
                               self.declaration["name"], None, "guessed", "unverified",
                               "the rounding of the edges was not given: measure it"))
        return found

    def questions(self, used: Any = None) -> list[dict]:
        """A guessed size is asked about through its parameter; the thing itself asks only
        for an edge rounding that was not given."""
        if self.edge_known:
            return []
        return [{"requirement": f"{self.id}_edge"[:32],
                 "text": (f"The rounding of the edges of the {self.name} is not known: it was "
                          "not given, and it decides how far a lip reaches over the edge. "
                          "Measure it and give it as a size of the thing."),
                 "guessed_params": []}]

    @property
    def reference(self) -> Any:
        reference = super().reference
        # What a check of the edge reads: its rounding and that rounding's standing.
        edge = self.resolved["edge_radius"]
        reference.source["edge"] = {"radius": None if edge is None else edge[1],
                                    "standing": self.standing("edge_radius")}
        reference.source["declared"] = True
        return reference


def declare_thing(ctx: Any, name: Any, *, width: Any, height: Any, depth: Any,
                  corner_radius: Any = None, edge_radius: Any = None, label: Any = None,
                  kind: Any = None) -> DeclaredThing:
    """`ctx.thing(...)`: declare a thing by parameter names and register it on the build's fit
    resolver like a component, so its body is a reference pockets can be made for and the
    check rebuilds it. The same declaration twice gives the same thing."""
    from ..fit import resolver_of

    resolver = resolver_of(ctx)
    declared = declaration(name, {"width": width, "height": height, "depth": depth,
                                  "corner_radius": corner_radius, "edge_radius": edge_radius},
                           label, kind)
    known = resolver.components.get(declared["name"])
    if isinstance(known, DeclaredThing) and known.declaration == declared:
        return known
    if known is not None or declared["name"] in resolver.references:
        raise ComponentError(f"the build already has a reference named {declared['name']!r}: "
                             "give the thing another name")
    if sum(isinstance(c, DeclaredThing) for c in resolver.components.values()) >= MAX_THINGS:
        raise ComponentError(f"a build declares at most {MAX_THINGS} things")
    thing = DeclaredThing(declared, resolver.param_values, resolver.param_specs)
    resolver.components[thing.id] = thing
    resolver.references[thing.id] = thing.reference
    return thing


def restore_things(resolver: Any, declarations: Any, values: dict | None = None,
                   specs: dict | None = None) -> list[str]:
    """Rebuild the things a model's process declared onto `resolver`, from the parameter
    names alone and this process's own values and specs (`resolver.param_values`,
    `resolver.param_specs` unless given). Returns one sentence per entry that could not be."""
    if not isinstance(declarations, list) or len(declarations) > MAX_THINGS:
        return ["the list of things the model declared is malformed"]
    values = resolver.param_values if values is None else values
    specs = resolver.param_specs if specs is None else specs
    problems = []
    for raw in declarations:
        try:
            thing = DeclaredThing(raw, values, specs)
            if thing.id in resolver.references or thing.id in resolver.components:
                raise ComponentError(f"the name {thing.id!r} is declared twice")
            resolver.components[thing.id] = thing
            resolver.references[thing.id] = thing.reference
        except Exception as exc:  # noqa: BLE001 - untrusted data may break anywhere
            problems.append(f"a thing the model declared could not be rebuilt: {str(exc)[:200]}")
    return problems
