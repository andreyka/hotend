"""Exercise interfaces on the actual bodies. No load, compliance or hardware assumptions."""

from __future__ import annotations

import math
from dataclasses import asdict

from .assembly import _gap
from .engagement import overlap_volume, shaft_engagement
from .interface_features import aligned, journals, profile_play, rotation_features
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids
from .joint_profiles import assess, inspect_joint
from .stock_motion import stock_axes, stock_axis, stock_pair, stock_turn, turned_stop


def _drive(env, first, second, center, axis, limit, journal, data):
    report = shaft_engagement(first, second, center, axis, max_play_deg=limit)
    data["engagement"] = report
    status = report["status"]
    if status in ("clash", "separated"):
        return False, report["reason"]
    if status == "inconclusive":
        return None, report["reason"]
    gauge = profile_play(env, journal, limit) if journal else None
    if gauge is not None:
        ok, note, measurement = gauge
        data["drive_profile"] = measurement
        if ok is False:
            if status == "blocked":
                return None, "another feature blocks the rotation. Check the drive profile"
            return False, note
        if ok and status == "blocked":
            return True, f"{note}. Relative rotation blocked both ways. Torque untested"
        if ok:
            return None, "profile and full-body interference evidence disagree"
    if status != "blocked":
        return None, f"{report['reason']} Shape-based drive within {limit:g}° each way unverified"
    upper = max(report["play_upper_by_direction_deg"].values())
    return True, f"rotation blocked both ways within {upper:.4g}° at this pose. Torque untested"


def _travel(a, b, direction, center, req, data):
    from build123d import Axis

    rotate = req.behavior == "free_rotation"
    retain = req.behavior == "retention"
    travel = 360.0 if rotate else req.travel_mm
    unit = "°" if rotate else " mm"
    steps = 16
    data.update(samples=0, sampled_only=True, overlap_tolerance_mm3=OVERLAP_TOLERANCE_MM3)
    for i in range(steps + 1):
        distance = travel * i / steps
        if i == 0:
            placed = a
        elif rotate:
            placed = a.rotate(Axis(center, direction), distance)
        else:
            placed = a.translate(tuple(distance * v for v in direction))
        data["samples"] += 1
        volume = overlap_volume(boolean_solids(placed, b, common=True))
        if volume > OVERLAP_TOLERANCE_MM3:
            data.update(first_obstruction=distance, overlap_mm3=volume)
            if not rotate:
                data["sweep"] = "blocked"
            why = f"interference at {distance:.4g}{unit} ({volume:.5g} mm³)"
            if retain and i:
                return True, f"rigid extraction blocked by {why}. Pull force untested"
            return False, why
        if not retain and (req.min_gap_mm or req.max_gap_mm is not None):
            gap = float(placed.distance_to(b))
            if not math.isfinite(gap) or gap < 0:
                return None, "no reliable clearance measurement"
            data["smallest_gap_mm"] = min(gap, data.get("smallest_gap_mm", gap))
            data["largest_gap_mm"] = max(gap, data.get("largest_gap_mm", gap))
            if (gap < req.min_gap_mm - 1e-6 or
                    (req.max_gap_mm is not None and gap > req.max_gap_mm + 1e-6)):
                return False, f"nearest gap {gap:.4g} mm outside target at {distance:.4g}{unit}"
    if rotate:
        note = f"clear at {steps + 1} sampled poses through {travel:g}{unit}. "
    else:
        from .linear_stroke import stroke

        clear, reason = stroke(a, b, direction, req, data)
        if clear is None:
            return None, f"{reason}. {req.behavior.capitalize()} unverified"
        if retain:
            if clear:
                return False, f"{reason}. No rigid extraction stop"
            return True, f"rigid extraction blocked by {reason}. Pull force untested"
        if not clear:
            return False, reason
        note = reason + ". "
    if req.side_axis is not None:
        from .guide import side_play

        ok, side = side_play(a, b, direction, req, data)
        if not ok:
            return ok, note + side
        note += side + ". "
    limits = "Between samples and under load unverified" if data["sampled_only"] else "Load untested"
    return True, note + limits


def interface(env, req):
    """Check a validated FunctionalInterface. Unknown geometry never counts as a pass."""
    data = req.model_dump(mode="json", include={
        "behavior", "axis", "travel_mm", "min_gap_mm", "max_gap_mm", "origin",
        "seat_at", "gap_mm", "tolerance_mm", "max_play_deg",
        "side_axis", "min_side_play_mm", "max_side_play_mm", "min_engagement_mm",
    }, exclude_none=True)
    shapes = {p.name: p.shape for p in env.parts}
    if not all(n in shapes for n in req.between):
        return None, "the two named solids are required", data
    moving, fixed = req.between
    a, b = shapes[moving], shapes[fixed]
    if not all(s.is_valid and len(s.solids()) == 1 and 0 < s.volume < math.inf
               and len(s.faces()) <= 4096 for s in (a, b)):
        return None, "need two bounded, valid single solids", data
    try:
        profile = inspect_joint(a, b, req.axis)
    except Exception:  # noqa: BLE001 - failure of optional recognition is not proof
        profile = None
    if not profile and req.behavior in ("drive", "free_rotation"):
        profile = stock_pair(a, b, req.axis)
        if not profile and req.origin is not None and any(
                stock_pair(a, b, other) for other in "xyz" if other != req.axis):
            return None, "requested axis misses the observed shaft", data
    within, note = assess(profile, req, data)
    if within is False:
        return False, f"{moving} relative to {fixed}: {note}", data
    met, message = _exercise(env, shapes, req, data, profile)
    if within is None and met is not False:
        met, message = None, note
    elif within and note and met:
        measurements = []
        for name in data["profile_targets_mm"]:
            low, high = data["profile_mm"][name]
            measured = f"{low:.5g}" if abs(high - low) < 1e-8 else f"{low:.5g}–{high:.5g}"
            measurements.append(f"{name.replace('_', ' ')} {measured} mm")
        message = ", ".join(measurements) + ". " + message
    return met, f"{moving} relative to {fixed}: {message}", data


def _exercise(env, shapes, req, data, profile):
    from hotend_fit.contract import Mate

    moving, fixed = req.between
    a, b = shapes[moving], shapes[fixed]
    direction = tuple(float(c == req.axis) for c in "xyz")
    center = req.origin
    span_note = ""
    if profile and profile.get("kind") == "through" and req.behavior == "retention":
        if overlap_volume(boolean_solids(a, b, common=True)) > OVERLAP_TOLERANCE_MM3:
            return False, "the retaining pair overlaps before extraction"
        return turned_stop(profile, req.travel_mm)
    if profile and req.behavior in ("drive", "free_rotation") and profile["profile"] in (
            "prismatic", "polygonal"):
        line = stock_axis(profile, req.between)
        if line is not None:
            data["rotation_axis"] = asdict(line)
        ruling = stock_turn(a, b, profile, req, data)
        if ruling is not None:
            return ruling
        center = line.center if line is not None else profile["moving_center"]

    if req.behavior in ("drive", "free_rotation"):
        # A transverse tipping test can falsely certify a free journal as a drive.
        try:
            observed, conflict = rotation_features(
                shapes, req.between, axis=req.axis, origin=req.origin)
        except ValueError:
            return None, "cannot reliably resolve the working axis within recognition limits"
        if conflict:
            data["axis_conflict"] = conflict
            if conflict["angle_deg"] > 1e-5:
                return None, (f"requested rotation axis is tilted "
                              f"{conflict['angle_deg']:.4g}° from the bore axis")
            return None, (f"requested rotation axis misses the pin center by "
                          f"{conflict['pin_offset_mm']:.4g} mm and the bore center by "
                          f"{conflict['bore_offset_mm']:.4g} mm at midspan")
        spans = [j for j in observed if j.axis == req.axis and
                 (req.origin is None or aligned(j, req.origin))]
        if observed and not spans:
            return None, "requested rotation axis misses the observed working span"
        journal = spans[0] if len(spans) == 1 else None
        if journal:
            data["journal"] = asdict(journal)
            center = journal.center
        elif center is None:
            return None, "no unique common journal. Locate the rotating axis on the parts"
        if journal and journal.continuous_walls:
            data["engagement_mm"] = journal.length
        if req.min_engagement_mm is not None:
            if "engagement_mm" not in data:
                return None, "need a unique continuous journal to measure engagement"
            span_note = f"{journal.length:.4g} mm journal engagement"
            if journal.length + 1e-6 < req.min_engagement_mm:
                return False, (f"{span_note} below "
                               f"{req.min_engagement_mm:g} mm minimum")
            span_note += ". "
    if req.behavior == "drive":
        ok, reason = _drive(env, a, b, center, direction, req.max_play_deg, journal, data)
    elif req.behavior == "seat":
        if overlap_volume(boolean_solids(a, b, common=True)) > OVERLAP_TOLERANCE_MM3:
            return False, "the seated bodies overlap"
        mate = Mate(mate=fixed, seat_at=req.seat_at, gap_mm=req.gap_mm,
                    tolerance_mm=req.tolerance_mm)
        measured = {}
        ok, reason = _gap(mate, moving, shapes, measured)
        if "gap_mm" in measured:
            data["actual_gap_mm"] = measured["gap_mm"]
        if "blocking_part" in measured:
            data["blocking_part"] = measured["blocking_part"]
    else:
        ok, reason = _travel(a, b, direction, center, req, data)
    return ok, span_note + reason


def screen_intent(env):
    """Run a shape-selected advisory check independently of script declarations.

    A hint cannot choose which joint of a multi-axis mechanism the user meant.
    Resolve only one unambiguous coaxial pair, otherwise return a coverage gap.
    """
    from itertools import combinations

    from hotend_fit.contract import FunctionalInterface

    from .base import WARN, WARNING, CheckResult, round_floats

    behavior = env.options.interface_intent
    if not behavior:
        return []
    data = {"kind": "functional_probe", "behavior": behavior, "met": None,
            "scope": "inferred", "actionable": False}

    def note(message):
        return [CheckResult("fit_pairs", WARN, WARNING, message, data=round_floats(data))]

    shapes = {p.name: p.shape for p in env.parts}
    # Name matching alone never licenses a change. Use the post-build solids.
    if len(shapes) < 2 or len(shapes) > 4:
        return note("No unique pair selected. Check the interface on the actual mating parts "
                    "or state what external component provides it.")
    try:
        candidates = []
        for names in combinations(shapes, 2):
            candidates.extend(journals(shapes, names))
            candidates.extend(stock_axes(shapes, names))
            if len(candidates) > 1:
                break
        if len(candidates) != 1:
            return note("No unique axis for this functional check. Identify the working pair "
                        "and origin or report that the joint is unverified.")
        j = candidates[0]
        names = (j.pin, j.socket)
        data["parts"] = list(names)
        requirements = getattr(env.contract, "requirements", ())
        for r in requirements:
            if (r.kind == "interface" and r.behavior == behavior
                    and set(r.between) == set(names) and r.axis == j.axis
                    and (r.origin is None or aligned(j, r.origin))):
                return []  # the contract checks the same pair with its stated limits
        probe = FunctionalInterface(id="inferred", kind="interface", provenance="guessed",
                                    between=names, axis=j.axis, behavior=behavior,
                                    max_play_deg=10 if behavior == "drive" else None)
        met, reason, report = interface(env, probe)
        # Never use an estimated play limit to demand an edit. A measured
        # free-spinning profile or witnessed collision merits one repair opportunity.
        profile = report.get("drive_profile", {})
        proved = (behavior == "free_rotation" or profile.get("profile") == "round"
                  or profile.get("can_spin") is True
                  or (profile.get("profile") == "D" and "play_positive_deg" not in profile))
        data.update(met=met, measurement=report, actionable=met is False and proved)
        # Optional STEP replay has a six-interface bound and a shared ID
        # namespace. Keep the declaration separate from protected contract rows.
        if (isinstance(met, bool) and not any(r.id == probe.id for r in requirements)
                and sum(r.kind == "interface" for r in requirements) < 6):
            from .contract import target_sha256

            data["replay"] = {"requirement": probe.id, "target_sha256": target_sha256(probe),
                              "interface_target": probe.model_dump_json()}
        scope = ("Assumed 10° each way, no external fastener." if behavior == "drive"
                 else "Sampled unloaded rotation only.")
        return note(f"Automatic {behavior.replace('_', ' ')} check. {reason}. {scope}")
    except Exception:  # noqa: BLE001 - an optional geometry probe cannot veto a build
        return note("Functional check unresolved. Could not isolate the interface on the solids.")
