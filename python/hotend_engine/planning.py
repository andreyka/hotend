"""Choose a nominal design subject to all declared adverse tolerance bounds.

A request cannot expand the model's slider ranges or vary a fixed input.
The caller must independently build and verify the resulting geometry.
"""

from .checks.design_laws import preflight, propose
from .model import build_params, law_params, merge_params


def solve_dimensions(model, request):
    specs = model.param_specs
    adjust = set(request.adjust)
    if len(adjust) != len(request.adjust) or not request.params.keys() <= adjust:
        raise ValueError("Use distinct adjustable names and only adjust selected sliders.")
    for name in request.adjust:
        spec = specs.get(name, {})
        if (spec.get("provenance") != "style" or "min" not in spec or "max" not in spec
                or spec["min"] >= spec["max"]):
            raise ValueError(f"{name} needs a bounded style slider. Keep fixed inputs unchanged.")
        if name in request.saved_parameters:
            raise ValueError(f"{name} already has a saved adjustment. Keep it or ask the maker.")
    start = build_params(specs, request)
    if model.laws is None:
        raise ValueError("Declare LAWS with the limits that must hold before planning.")
    # Unselected inputs and a CAD feedback probe are fixed only for this query.
    # Preserve their real type, provenance and full range in the final report.
    planning = {name: spec if name in adjust and name not in request.params
                else {**spec, "min": start[name], "max": start[name]}
                for name, spec in specs.items()}
    objective = None
    if request.goal != "nearest" and request.adjust[0] not in request.params:
        objective = (request.adjust[0], request.goal)
    status, changes, conflicts = propose(model.laws, planning, start, objective=objective)
    if status == "infeasible":
        scope = "at this CAD probe" if request.params else "with the chosen sliders and fixed inputs"
        names = ", ".join(conflicts) or "the declared limits"
        raise ValueError(f"No combination satisfies {names} {scope}. Keep the maker's limits.")
    if status != "feasible" or not changes.keys() <= adjust - request.params.keys():
        raise ValueError("No replayable solution found. Feasibility remains unknown.")
    candidate = merge_params(specs, {**start, **changes})
    law_params(model, candidate)
    rows = preflight(model.laws, specs, candidate)
    if any(row.status == "fail" for row in rows):
        raise ValueError("The proposed settings failed independent numeric replay.")
    return candidate, rows
