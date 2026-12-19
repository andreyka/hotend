"""Independent material checks for resolved joints. No model code runs here."""

from __future__ import annotations

import math

from hotend_fit.mechanism import Bevel, Shaft, Spur, joint_gain

from .engagement import shaft_engagement
from .intersect import OVERLAP_TOLERANCE_MM3

_SHAFT_EPS_MM = 1e-5  # Same geometric resolution as the declared shaft line.


def _face_alignment(a, b, driver_face, follower_face):
    """Compare both sampled intervals along the follower's positive axis."""
    if not driver_face or not follower_face:
        return None
    dot = math.sumprod(a.direction, b.direction)
    offset = math.sumprod([x - y for x, y in zip(a.origin, b.origin, strict=True)], b.direction)
    low, high = sorted(offset + dot * z for z in driver_face["interval_mm"])
    start, end = follower_face["interval_mm"]
    overlap = max(0.0, min(high, end) - max(low, start))
    narrower = min(high - low, end - start)
    return {"overlap_mm": overlap, "narrower_width_mm": narrower,
            "fraction_of_narrower": overlap / narrower,
            "center_follower_shift_mm": ((low - start) + (high - end)) / 2}


def check_links(mechanism, shapes, data, overlap, budget):
    """Check tooth patterns at the declared pitch sections, then probe for lost drive.

    With the follower held still, rotate the driver either way. For gears
    try one third of a pitch. For shafts look for bounds on angular play.
    Evidence against free spin does not establish rigid attachment.
    """
    from build123d import Axis

    from ..shaft import shared_space
    from .gear_profile import bevel_taper, gear_profile, section_bore

    reports = data["links"] = []
    profiles = data["profiles"] = {}
    for link in mechanism.links:
        driver, follower = link.driver, link.follower
        a, b = mechanism.joints[driver], mechanism.joints[follower]
        report = {"kind": link.kind, "parts": [driver, follower]}
        reports.append(report)
        report["speed_ratio"] = joint_gain(link, a, b)
        if isinstance(link, Shaft):
            probe = report["engagement"] = shaft_engagement(
                shapes[driver], shapes[follower], a.origin, a.axis, max_tests=budget["pairs"])
            budget["pairs"] -= probe["pair_tests"]
            if probe["status"] == "clash":
                return f"'{driver}' and '{follower}' overlap at the initial shaft pose."
            continue
        if isinstance(link, Spur):
            report["center_mm"] = math.dist(a.origin, b.origin)
        else:
            along = math.sumprod([y - x for x, y in zip(a.origin, b.origin, strict=True)],
                                 a.direction)
            report["apex_mm"] = [x + along * u for x, u in zip(a.origin, a.direction, strict=True)]
        report["section_module_mm"] = link.module_mm
        for i, (name, joint, count) in enumerate(zip((driver, follower), (a, b), link.teeth, strict=True)):
            if name not in profiles:
                profile = gear_profile(shapes[name], joint.origin, joint.axis, count, link.module_mm,
                                       spur_face=isinstance(link, Spur))
                profiles[name] = profile
                if not profile["ok"]:
                    return f"Check gear '{name}'. {profile['reason']}"
            if isinstance(link, Bevel):
                # Check each mesh separately. One gear can have multiple mates.
                outward = [x - y for x, y in zip(joint.origin, report["apex_mm"], strict=True)]
                taper = bevel_taper(shapes[name], joint.origin, outward, count,
                                    link.teeth[1 - i], link.module_mm)
                report.setdefault("taper", {})[name] = taper
                if not taper["ok"]:
                    return f"Check bevel gear '{name}'. {taper['reason']}"

        if isinstance(link, Spur):
            report["face_alignment"] = _face_alignment(
                a, b, profiles[driver]["spur_face"], profiles[follower]["spur_face"])

        angle = 120.0 / link.teeth[0]
        report["locked_probe_degrees"] = angle
        volumes = report["locked_overlap_mm3"] = []
        axis = Axis(a.origin, a.axis)
        for direction in (-1, 1):
            moved = shapes[driver].rotate(axis, direction * angle)
            volumes.append(overlap(moved, shapes[follower]))
        if min(volumes) <= OVERLAP_TOLERANCE_MM3:
            return (f"Could not confirm engagement of '{driver}' with '{follower}' at the start. "
                    f"With '{follower}' fixed, a {angle:g} degree probe left no measurable "
                    "overlap in at least one direction. Check separation, tooth depth and phase.")
    # Only gear origins are known to lie in a working section. Measure
    # both sides after collecting profiles, regardless of link order.
    for report in reports:
        if report["kind"] != "shaft" or not all(name in profiles for name in report["parts"]):
            continue
        for name in report["parts"]:
            joint = mechanism.joints[name]
            bore = section_bore(shapes[name], joint.origin, joint.axis, profiles[name]["pitch_radius_mm"])
            if bore is not None:
                report.setdefault("section_bores", {})[name] = bore
        shared_space(report, mechanism.joints, shapes, budget)
    # Links may arrive in any order. Report every terminal output in the
    # declared axis frames, including sign changes across shared shafts.
    incoming = {r["parts"][1]: r for r in reports}
    inputs = {r["parts"][0] for r in reports}
    outputs = data["transmissions"] = []
    for end in sorted(incoming.keys() - inputs):
        start, gain, stages = end, 1.0, 0
        while start in incoming:
            edge = incoming[start]
            gain *= edge["speed_ratio"]
            stages += edge["kind"] != "shaft"
            start = edge["parts"][0]
        if stages:
            outputs.append({"driver": start, "output": end, "stages": stages,
                            "ratio": gain, "input_axis": list(mechanism.joints[start].direction),
                            "output_axis": list(mechanism.joints[end].direction)})
    return None


def sample_gaps(mechanism, placed, data, step):
    """Nearest surface distance, never interpreted as full-face clearance."""
    if not mechanism.interfaces:
        return None
    if step == 0:
        data["interfaces"] = [{"parts": list(gap.parts), "scope": "sampled_nearest_distance"}
                              for gap in mechanism.interfaces]
    for gap, report in zip(mechanism.interfaces, data["interfaces"], strict=True):
        a, b = gap.parts
        distance = float(placed[a].distance_to(placed[b]))
        if not math.isfinite(distance) or distance < 0:
            raise ValueError("invalid joint separation")
        if step == 0 or distance < report["min_mm"]:
            report.update(min_mm=distance, min_step=step)
        if step == 0 or distance > report["max_mm"]:
            report.update(max_mm=distance, max_step=step)
        if distance < gap.min_mm - 1e-7:
            need = f"at least {gap.min_mm:g}"
        elif gap.max_mm is not None and distance > gap.max_mm + 1e-7:
            need = f"at most {gap.max_mm:g}"
        else:
            continue
        return (f"At sample {step}/{data['steps']} the nearest gap between '{a}' and '{b}' "
                f"is {distance:.6g} mm. Expected {need} mm.")
    return None


def _shaft_note(a, b, probe):
    if not probe:
        return f"{a} and {b} share a declared axis. Coupling is assumed."
    if probe["status"] == "separated":
        return (f"{a} and {b} are {probe['axial_gap_mm']:.5g} mm apart axially. "
                "Coupling is assumed. Check the external shaft or fasteners.")
    if probe["status"] == "blocked":
        play = probe["play_upper_by_direction_deg"]
        return (f"With {b} fixed, {a} interfered at −{play['negative']:.5g}° "
                f"and +{play['positive']:.5g}°. These bound angular play. "
                "Rigid coupling is assumed.")
    return (f"Coupling between {a} and {b} is unverified. {probe['reason']} "
            "Check key or flat clearance and any external fastening. "
            "The motion assumes rigid coupling.")


def findings(data):
    fit_notes = []
    notes = []
    for train in data.get("transmissions", ()):
        if train["stages"] > 1:
            axis = ", ".join(f"{x:g}" for x in train["output_axis"])
            notes.append(f"{train['driver']} to {train['output']} nominal ratio "
                         f"{train['ratio']:.5g}x about ({axis}).")
    for link in data.get("links", ()):
        a, b = link["parts"]
        if link["kind"] in ("spur", "bevel"):
            if face := link.get("face_alignment"):
                shared, width = face["overlap_mm"], face["narrower_width_mm"]
                if width - shared > _SHAFT_EPS_MM:
                    shift = face["center_follower_shift_mm"]
                    fit_notes.append(f"{a} and {b} share {shared:.5g} mm of a possible "
                                     f"{width:.5g} mm at the sampled teeth. To center the faces, "
                                     f"shift {b} by {shift:+.5g} mm along its declared axis. "
                                     "Recheck the working plane and clearance.")
            elif link["kind"] == "spur":
                fit_notes.append(f"Could not measure axial tooth overlap for {a} and {b}. "
                                 "Check face alignment.")
            notes.append(f"{a} to {b} nominal ratio {link['speed_ratio']:.5g}x on declared axes. "
                         "Pitch profiles and initial engagement probes passed.")
        else:
            space = link.get("shaft_space", {})
            if space.get("status") == "blocked":
                name = space["hits"][0]["part"]
                fit_notes.append(f"{name} occupies the {space['diameter_mm']:.5g} mm round shaft "
                                 f"space between {a} and {b}. Check whether intentional.")
            notes.append(_shaft_note(a, b, link.get("engagement")))
            bores = link.get("section_bores", {})
            for name, bore in bores.items():
                if bore["offset_mm"] > _SHAFT_EPS_MM:
                    fit_notes.append(f"The round bore in {name} is {bore['offset_mm']:.5g} mm off "
                                     "the declared shaft axis. Check centering.")
            if a in bores and b in bores:
                da, db = bores[a]["diameter_mm"], bores[b]["diameter_mm"]
                if abs(da - db) > _SHAFT_EPS_MM:
                    fit_notes.append(f"Round bore diameters differ at the working sections "
                                     f"({a} {da:.8g} mm, {b} {db:.8g} mm). "
                                     "Check the shaft step, bushings or bore sizes.")
    for gap in data.get("interfaces", ()):
        a, b = gap["parts"]
        notes.append(f"{a} to {b} nearest gap sampled at "
                     f"{gap['min_mm']:.5g} to {gap['max_mm']:.5g} mm.")
    return " ".join(fit_notes + notes)
