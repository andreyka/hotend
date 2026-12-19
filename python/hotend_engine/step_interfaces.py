"""Replay explicit contract targets on the just-imported STEP assembly."""

from __future__ import annotations

import hashlib
from types import SimpleNamespace

from .checks.contract import target_sha256
from .checks.functional import interface
from .parts import NamedPart
from .request import ReadBackInterface


def compare_interfaces(parts: list[NamedPart], targets: tuple[ReadBackInterface, ...]) -> list[dict]:
    """A file can faithfully preserve an unmet target. Compare the two verdicts."""
    from hotend_fit.contract import FunctionalInterface

    env = SimpleNamespace(parts=parts)
    names = {part.name for part in parts}
    ids = [t.requirement for t in targets]
    results = []
    for target in targets:
        row = {"requirement": target.requirement, "parts": list(target.parts),
               "target_sha256": target.target_sha256, "build_met": target.met,
               "declaration_sha256": hashlib.sha256(target.interface_target.encode()).hexdigest(),
               "met": None, "comparison": "unverified"}
        results.append(row)
        try:
            req = FunctionalInterface.model_validate_json(target.interface_target)
        except ValueError:
            row["message"] = "the saved interface declaration is invalid"
            continue
        if (req.id != target.requirement or ids.count(req.id) != 1 or req.between != target.parts
                or not names.issuperset(req.between) or target_sha256(req) != target.target_sha256):
            row["message"] = "the saved interface target or its part identity is inconsistent"
            continue
        try:
            met, text, data = interface(env, req)
        except Exception:  # noqa: BLE001 - different OCCT exceptions
            row["message"] = "the STEP interface could not be measured"
            continue
        row.update(met=met, message=text[:400], measurements=data)
        if met is not None and target.met is not None:
            row["comparison"] = "same" if met == target.met else "changed"
        elif target.met is None:
            row["message"] = "the build had no conclusive measurement to compare"
    return results
