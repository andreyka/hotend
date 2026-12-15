"""Independent material checks for resolved joints. No model code runs here."""

from __future__ import annotations

import math

from hotend_fit.mechanism import Spur

from .intersect import OVERLAP_TOLERANCE_MM3


def check_links(mechanism, shapes, data, overlap):
    """Check tooth patterns in the common plane, then probe for lost drive.

    With the follower held still, try rotating the driver one third of a
    tooth pitch either way. A positive volume at both probes is evidence
    against free spin at the starting pose. It does not prove conjugacy.
    """
    from build123d import Axis

    from .gear_profile import gear_profile

    reports = data["links"] = []
    profiles = data["profiles"] = {}
    for link in mechanism.links:
        driver, follower = link.driver, link.follower
        a, b = mechanism.joints[driver], mechanism.joints[follower]
        report = {"kind": link.kind, "parts": [driver, follower]}
        reports.append(report)
        if not isinstance(link, Spur):
            # The joint declaration checks a common line. Attachment is assumed.
            continue
        report["center_mm"] = math.dist(a.origin, b.origin)
        report["speed_ratio"] = -link.teeth[0] / link.teeth[1]
        for name, joint, count in zip((driver, follower), (a, b), link.teeth, strict=True):
            if name not in profiles:
                profile = gear_profile(shapes[name], joint.origin, joint.axis, count, link.module_mm)
                profiles[name] = profile
                if not profile["ok"]:
                    return f"Check gear '{name}'. {profile['reason']}"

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


def findings(data):
    notes = []
    for link in data.get("links", ()):
        a, b = link["parts"]
        if link["kind"] == "spur":
            notes.append(f"{a} to {b} nominal ratio {link['speed_ratio']:.5g}x on aligned axes. "
                         "Pitch profiles and initial engagement probes passed.")
        else:
            notes.append(f"{a} and {b} share a declared axis. Coupling is assumed.")
    for gap in data.get("interfaces", ()):
        a, b = gap["parts"]
        notes.append(f"{a} to {b} nearest gap sampled at "
                     f"{gap['min_mm']:.5g} to {gap['max_mm']:.5g} mm.")
    return " ".join(notes)
