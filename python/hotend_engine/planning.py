"""Choose a nominal design subject to all declared adverse tolerance bounds.

A request cannot expand the model's slider ranges or vary a fixed input.
The caller must independently build and verify the resulting geometry.
"""

from pathlib import Path

from .checks.design_laws import preflight, propose
from .context import resolve_inside
from .errors import ModelError
from .model import build_params, law_params, load_model, merge_params, rule_error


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
    if not adjust:
        if not request.sizes_only or request.goal != "nearest" or model.contract is None:
            raise ValueError("With adjust=[] use sizes_only=true, default goal and a literal CONTRACT.")
        from .layout import plan_layout

        law_params(model, start)
        fixed = preflight(model.laws, specs, start) if model.laws else []
        if any(row.status == "fail" for row in fixed):
            raise ValueError("Fixed inputs failed independent numeric replay.")
        return start, [plan_layout(model.contract), *fixed]
    if model.laws is None:
        # Numerical laws are optional for geometry-only feedback. A direct
        # CAD probe may vary only bounded style inputs named by an actual
        # mechanical requirement, with no claim about analytic feasibility.
        if model.contract is not None and not request.sizes_only and request.goal == "nearest":
            linked = {name for r in model.contract.requirements
                      if r.kind in ("interface", "thread_pair", "d_shaft") for name in r.params}
            if adjust <= linked:
                return start, []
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


def run_plan(request, job_dir: Path, result: dict) -> dict:
    """Propose settings without running a line of model code. CAD needs a separate job."""
    try:
        model = load_model(resolve_inside(job_dir, request.model_path, "model_path"),
                           declarations_only=request.sizes_only)
        result["param_specs"] = model.param_specs
        try:
            params, rows = solve_dimensions(model, request)
        except (ValueError, ArithmeticError) as exc:
            raise rule_error(model, "PlanError", str(exc),
                             model.declaration_lines.get("LAWS" if request.adjust else "CONTRACT",
                                                         model.params_line)) from None
        result["params"] = dict(params)
        result["checks"] = [row.to_json() for row in rows]
    except ModelError as exc:
        result["status"], result["error"] = "model_error", exc.to_json()
    return result
