"""Interpret existing build check rows without changing the worker's print gate."""

from collections.abc import Iterable, Mapping
from typing import Any

# Only the profile's sampled min_wall belongs here. A maker's explicit wall_min
# (or any other required dimension) is assessed by the contract check.
PRINT_CHECK_IDS = frozenset({
    "fits_build_volume", "min_wall", "overhangs", "bed_contact", "small_features",
})
_SOLID_CHECKS = frozenset({"valid_solid", "manifold", "single_solid_per_part"})


def print_only_failure(checks: Iterable[Mapping[str, Any]], parts: list[str] | None = None) -> bool:
    """Whether printer limits alone explain a build's check_error.

    Accept both full and compact report rows. Unknown failures, incomplete
    evidence and broken checks must never excuse a failed design assessment.
    When judging a saved design, supply all part names to require solid evidence
    for each one. Without parts this classifies the failures alone.
    """
    evidence: dict[str, set[str]] = {}
    blocked = False
    for row in checks:
        if not isinstance(row, Mapping):
            return False
        name, status, data = row.get("id"), row.get("status"), row.get("data", {})
        if (not isinstance(name, str) or not name or status not in ("pass", "warn", "skipped", "fail")
                or not isinstance(data, Mapping) or data.get("could_not_run")):
            return False
        if status == "fail":
            if name not in PRINT_CHECK_IDS:
                return False
            blocked = True
        if (status == "pass" and name in _SOLID_CHECKS
                and isinstance(part := row.get("part"), str) and part):
            evidence.setdefault(part, set()).add(name)
    if parts is None:
        return blocked
    return blocked and bool(parts) and all(
        isinstance(part, str) and evidence.get(part) == _SOLID_CHECKS for part in parts
    )
