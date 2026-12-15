"""Check both material lost and material added in the assembly frame."""

from __future__ import annotations

import math
from pathlib import Path

from ..parts import NamedPart, load_parts
from .base import ERROR, FAIL, PASS, CheckResult
from .intersect import boolean_solids

TOLERANCE_MM3 = 1e-5


def load_prior(job_dir: Path, names: tuple[str, ...]) -> dict[str, NamedPart | None]:
    """Read before launching the model. Keep missing entries so each fails explicitly."""
    try:
        parts = load_parts(job_dir, brep_name="prior.brep", index_name="prior.parts.json")
    except Exception:  # noqa: BLE001 - malformed files and OCCT failures leave no evidence
        parts = []
    by_name = {p.name: p for p in parts}
    return {name: by_name.get(name) for name in names}


def _difference(left, right) -> float:
    volumes = [float(s.volume) for s in boolean_solids(left, right, common=False)]
    if any(not math.isfinite(v) or v < 0 for v in volumes):
        raise ValueError("Invalid difference volume")
    return math.fsum(volumes)


def _compare(name: str, before: NamedPart | None, after: NamedPart | None) -> CheckResult:
    if before is None or after is None:
        which = "previous" if before is None else "new"
        return CheckResult("preserved_part", FAIL, ERROR,
                           f"Missing or unreadable '{name}' in the {which} model.", name,
                           {"could_not_run": True})
    try:
        for part in (before, after):
            if not part.shape.is_valid or any(
                not math.isfinite(s.volume) or s.volume <= 0 for s in part.solids
            ):
                raise ValueError("Invalid part")
        removed = _difference(before.shape, after.shape)
        added = _difference(after.shape, before.shape)
    except Exception:  # noqa: BLE001 - a failed subtraction never proves equality
        return CheckResult("preserved_part", FAIL, ERROR,
                           f"Hotend could not compare both solids for '{name}'.", name,
                           {"could_not_run": True})
    data = {"removed_mm3": removed, "added_mm3": added, "tolerance_mm3": TOLERANCE_MM3}
    if max(removed, added) > TOLERANCE_MM3:
        return CheckResult("preserved_part", FAIL, ERROR,
                           f"'{name}' changed. Removed {removed:.6g} mm³ and added {added:.6g} mm³.",
                           name, data)
    return CheckResult("preserved_part", PASS, ERROR,
                       f"'{name}' matches its previous solid within {TOLERANCE_MM3:g} mm³ in each direction.",
                       name, data)


def compare_parts(prior: dict[str, NamedPart | None], parts: list[NamedPart]) -> list[CheckResult]:
    current = {p.name: p for p in parts}
    return [_compare(name, part, current.get(name)) for name, part in prior.items()]
