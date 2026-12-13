"""Compare two trusted STEP artifacts without running their model scripts.

Run from python/ with python -m hotend_agent.eval_reference reference.step output.step.
Use for exact reproduction tasks in a common coordinate system. Never align, rescale
or tessellate the input. This diagnostic is separate from the open-ended design briefs.
"""

from __future__ import annotations

import argparse
import json
import math
import os
from pathlib import Path
from typing import Any

MAX_SOLIDS = 64


def _bounds(shape):
    box = shape.bounding_box()
    values = (*box.min, *box.max)
    if not all(map(math.isfinite, values)):
        raise ValueError("non-finite bounds")
    return values


def _common(a, b) -> float:
    from build123d import Compound
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Common

    first, second = _bounds(a), _bounds(b)
    if any(first[i + 3] <= second[i] or second[i + 3] <= first[i] for i in range(3)):
        return 0.0
    op = BRepAlgoAPI_Common(a.wrapped, b.wrapped)
    if not op.IsDone() or op.Shape().IsNull():
        raise ValueError("intersection failed")
    shape = Compound.cast(op.Shape())
    if not shape.is_valid:
        raise ValueError("invalid intersection")
    volume = math.fsum(abs(solid.volume) for solid in shape.solids())
    if not math.isfinite(volume) or volume > min(a.volume, b.volume) + 1e-6:
        raise ValueError("inconsistent intersection")
    return volume


def _read(path: Path):
    from build123d import import_step

    if not path.is_file() or not 0 < path.stat().st_size <= 128 * 1024 * 1024:
        raise ValueError("missing, empty or oversized STEP")
    model = import_step(str(path))
    solids = list(model.solids())
    if not 1 <= len(solids) <= MAX_SOLIDS or not model.is_valid:
        raise ValueError("invalid STEP or unsupported solid count")
    for i, part in enumerate(solids):
        if not part.is_valid or not math.isfinite(part.volume) or part.volume <= 0:
            raise ValueError("invalid solid")
        if any(_common(part, other) > 1e-7 for other in solids[:i]):
            raise ValueError("overlapping solids")
    return solids, _bounds(model)


def compare(reference: Path, candidate: Path, *, max_error_mm3: float = 0.01,
            max_displacement_mm: float = 0.01) -> dict[str, Any]:
    """Require the same solids in world coordinates. No CAD code or provider is invoked.

    Missing and extra volumes are each capped over the assembly. Also require a
    unique dominant counterpart for every solid, detecting a changed split even
    if it preserves the union. Ambiguous correspondences fail conservatively.
    """
    if any(not math.isfinite(t) or t < 0 for t in (max_error_mm3, max_displacement_mm)):
        raise ValueError("tolerances must be finite and non-negative")
    try:
        expected, ref_bounds = _read(reference)
        actual, got_bounds = _read(candidate)
        matrix = [[_common(x, y) for y in actual] for x in expected]
        shared = math.fsum(math.fsum(row) for row in matrix)
        desired = math.fsum(s.volume for s in expected)
        made = math.fsum(s.volume for s in actual)
        if shared > min(desired, made) + 1e-6:
            raise ValueError("inconsistent assembly volume")
        shared = min(shared, desired, made)
        missing, extra = desired - shared, made - shared
        delta = max(abs(a - b) for a, b in zip(ref_bounds, got_bounds, strict=True))
        pairs = [row.index(max(row)) for row in matrix]
        paired = math.fsum(row[j] for row, j in zip(matrix, pairs, strict=True))
        problems = []
        if len(expected) != len(actual):
            problems.append("solid count differs")
        elif (len(set(pairs)) != len(pairs) or any(max(row) <= 0 or row.count(max(row)) != 1
                                                    for row in matrix)
              or shared - paired > max_error_mm3):
            problems.append("solid boundaries differ or correspondence is ambiguous")
        if delta > max_displacement_mm:
            problems.append(f"world bounds differ by {delta:.6g} mm")
        if missing > max_error_mm3 or extra > max_error_mm3:
            problems.append(f"{missing:.6g} mm3 missing and {extra:.6g} mm3 extra")
        return {"passed": not problems, "why": ", ".join(problems) or "within both tolerances",
                "iou": shared / (desired + made - shared),
                "missing_mm3": missing, "extra_mm3": extra,
                "max_bound_error_mm": delta, "reference_solids": len(expected),
                "candidate_solids": len(actual)}
    except Exception as exc:  # noqa: BLE001 - steps that OCCT cannot read or compare fail closed
        reason = str(exc)[:140] if isinstance(exc, ValueError) else type(exc).__name__
        return {"passed": False, "why": f"STEP comparison failed ({reason})"}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--max-error-mm3", type=float, default=0.01)
    parser.add_argument("--max-displacement-mm", type=float, default=0.01)
    args = parser.parse_args()
    # Native diagnostics may be buffered until process shutdown. In this CLI
    # process keep fd 1 redirected until exit, reserving a duplicate for JSON.
    with os.fdopen(os.dup(1), "w", encoding="utf-8") as output:
        os.dup2(2, 1)
        try:
            row = compare(**vars(args))
        except ValueError as exc:
            parser.error(str(exc))
        print(json.dumps(row, allow_nan=False), file=output)
    return 0 if row["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
