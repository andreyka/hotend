"""Check a proposed stack of part envelopes before building any solids.

The only inputs are the fixed literal CONTRACT targets. No Python execution,
slider changes or estimates of unmentioned dimensions. Keep the solver out of
ordinary builds. The contract checker measures the actual solids independently.
"""

from fractions import Fraction
from time import monotonic

from .checks.base import PASS, WARN, WARNING, CheckResult


def plan_layout(contract):
    rows = [r for r in contract.requirements
            if r.kind in ("position", "offset") or (r.kind == "dimension" and r.axis)]
    if not rows:
        raise ValueError("Give CONTRACT a position, offset or dimension with an axis.")
    try:
        import z3
    except ImportError:
        raise ValueError("Layout solver unavailable. Check the targets on the built solids.") from None

    try:
        ctx = z3.Context()
        solver = z3.Solver(ctx=ctx)
        deadline = monotonic() + 1
        faces = {}

        def coord(part, axis, bound):
            key = part, axis
            if key not in faces:
                i = len(faces)
                lo, hi = z3.Reals(f"lo{i} hi{i}", ctx=ctx)
                solver.add(hi > lo)
                faces[key] = {"min": lo, "max": hi, "center": (lo + hi) / 2}
            return faces[key][bound]

        def real(value):
            return z3.RealVal(str(Fraction(str(value))), ctx=ctx)

        def solve():
            remaining = int(1000 * (deadline - monotonic()))
            if remaining < 1:
                return z3.unknown
            solver.set(timeout=remaining, rlimit=250_000)
            return solver.check()

        nominal, names = [], {}
        for i, row in enumerate(rows):
            if row.kind == "offset":
                a, b = row.between
                start, end = row.bounds
                expr = coord(b, row.axis, end) - coord(a, row.axis, start)
            elif row.kind == "dimension":
                expr = coord(row.part, row.axis, "max") - coord(row.part, row.axis, "min")
            else:
                expr = coord(row.part, row.axis, row.bound)
            value, tol = real(row.value), real(row.tolerance)
            nominal.append(expr == value)
            tag = z3.Bool(f"r{i}", ctx=ctx)
            names[str(tag)] = row.id
            solver.assert_and_track(z3.And(expr >= value - tol, expr <= value + tol), tag)
        status = solve()
        if status == z3.unsat:
            conflict = sorted(names[str(tag)] for tag in solver.unsat_core())
            raise ValueError("Incompatible envelope targets even within tolerance: "
                             + ", ".join(conflict[:12]) + (" ..." if len(conflict) > 12 else "")
                             + ". Check datums, signs and estimates. Keep explicit targets.")
        if status == z3.sat:
            solver.add(*nominal)
            status = solve()
        if status == z3.unknown:
            raise ValueError("Layout feasibility unknown. Check the targets on the built solids.")
    except z3.Z3Exception:
        raise ValueError("Layout solver could not establish feasibility.") from None

    exact = status == z3.sat
    summary = ("Nominal targets are jointly consistent." if exact else
               "Only consistent within tolerance. The exact targets conflict.")
    omitted = len(contract.requirements) - len(rows)
    guesses = sum(r.provenance == "guessed" for r in rows)
    return CheckResult("layout", PASS if exact else WARN, WARNING,
                       f"{len(rows)} envelope targets ({guesses} tagged guessed), "
                       f"{omitted} other requirements excluded. {summary} "
                       "Arithmetic only. Check placement, collisions and fit on solids.",
                       data={"targets": [r.id for r in rows], "nominal": exact, "excluded": omitted})
