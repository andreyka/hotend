"""Bounded fixed-axis dynamics for measured, external spur and bevel meshes.

The input is a speed source. No follower angle or speed is imposed by a
gear ratio. Fixed shaft links combine inertia, all other transfer is via
unilateral contact. Results are diagnostic, independent of the CAD verdict.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

from hotend_fit.mechanism import Shaft, joint_gain

from .contact import MeshContact
from .intersect import OVERLAP_TOLERANCE_MM3
from .rotor import inertia_about, sample_rotor

_MAX_MESHES = 3
_MAX_STEPS = 4096
_TURNS = 2
_DRAG = 2.0  # assumed angular velocity decay rate (1/s) on free shafts


class _Unresolved(Exception):
    """Only fixed diagnostics from this module may be surfaced to the user."""


@dataclass(frozen=True)
class _Pair:
    contact: MeshContact
    i: int
    j: int
    sign_i: int
    sign_j: int
    module: float
    teeth: tuple[int, int]


def _system(mechanism, shapes, links, motor):
    """Merge rigid shafts while retaining each section's local sign."""
    incoming = {link.follower: link for link in mechanism.links}
    names = {link.driver for link in mechanism.links} | set(incoming)
    if names - incoming.keys() != {motor}:
        raise _Unresolved("Use one driven input for the contact simulation.")
    joints = mechanism.joints
    groups = {}
    for name in sorted(names):
        root, sign = name, 1
        while isinstance(link := incoming.get(root), Shaft):
            sign *= int(joint_gain(link, joints[link.driver], joints[root]))
            root = link.driver
        groups[name] = root, sign
    roots = [motor, *sorted({root for root, _ in groups.values()} - {motor})]
    shafts = {k: (roots.index(root), s) for k, (root, s) in groups.items()}
    inertia = [0.0] * len(roots)
    rotors = {}
    meshes = []
    for link, info in zip(mechanism.links, links, strict=True):
        if isinstance(link, Shaft):
            continue
        a, b = link.driver, link.follower
        for name, teeth in zip((a, b), link.teeth, strict=True):
            if name not in rotors:
                joint = joints[name]
                rotors[name] = sample_rotor(shapes[name], joint.origin, joint.axis, teeth,
                                            link.module_mm)
        contact = MeshContact(rotors[a], rotors[b], joints[a], joints[b], info.get("apex_mm"))
        i, si = shafts[a]
        j, sj = shafts[b]
        meshes.append(_Pair(contact, i, j, si, sj, link.module_mm, link.teeth))
    for name, (i, _) in shafts.items():
        joint = joints[name]
        inertia[i] += (rotors[name].inertia if name in rotors else
                       inertia_about(shapes[name], joint.origin, joint.axis))
    # Infinite drive authority. All symmetric density factors cancel because
    # we model no external torque other than drag proportional to inertia.
    return shafts, [0.0, *(1 / value for value in inertia[1:])], meshes


def _ripple_deg(angles):
    """Peak-to-peak departure from the observed mean rate, in degrees.

    Fixed time steps, unwrapped angles and both ends of the observed interval.
    Subtract the secant rather than the target rate so a constant ratio error
    is measured once, in the separate mean-speed diagnostic.
    """
    advance = (angles[-1] - angles[0]) / (len(angles) - 1)
    error = [(q - angles[0]) - i * advance for i, q in enumerate(angles)]
    return math.degrees(max(error) - min(error))


def _integrate(meshes, inverse, rpm, steps, outputs, witnesses=None, poses=None):
    dt = 60 * _TURNS / (abs(rpm) * steps)
    spin = rpm * math.tau / 60
    drag = math.exp(-_DRAG * dt)
    q = [0.0] * len(inverse)
    omega = [0.0] * len(inverse)
    contacts = [0] * len(meshes)
    # A single large correction could clear overlap by skipping a tooth.
    # Bound each motion by the finest pitch on the corresponding shaft.
    limit = [math.inf] * len(inverse)
    for pair in meshes:
        for i, count in zip((pair.i, pair.j), pair.teeth, strict=True):
            limit[i] = min(limit[i], math.tau / (4 * count))
    worst = 0.0
    stalls = [0] * len(outputs)
    initial = q.copy()
    # Only terminal travel over the second input turn. There are at most
    # _MAX_MESHES driven shafts and _MAX_STEPS / 2 + 1 observed poses.
    tracks = {i: [] for _, i, _, _ in outputs}
    driven_teeth = {pair.j: pair.teeth[1] for pair in meshes}
    # Keep actual resolved angles near eighth-turn intervals for optional
    # fixed-obstacle probes. Neither followers nor contact forces are changed.
    sample_steps = {round(k * steps / 16) for k in range(1, 17)} if poses is not None else ()
    for step in range(steps):
        if step == steps // 2:
            initial = q.copy()
            for i, track in tracks.items():
                track.append(q[i])
        prior = q
        q = [angle + drag * speed * dt for angle, speed in zip(q, omega, strict=True)]
        q[0] = (step + 1) * spin * dt
        if any(not abs(a - b) < bound for a, b, bound in zip(q, prior, limit, strict=True)):
            raise _Unresolved("Shaft motion exceeded a quarter pitch in one step.")
        # Inelastic position-level impulses. The scalar effective inverse
        # mass is J M^-1 J^T. Angular momentum updates on a free shaft
        # therefore depend on its actual inertia, even in a multi-mesh train.
        active = {}
        for iteration in range(16):
            moved = False
            for idx, pair in enumerate(meshes):
                i, j = pair.i, pair.j
                gap, gi, gj = pair.contact.gap(q[i] * pair.sign_i, q[j] * pair.sign_j)
                if not all(map(math.isfinite, (gap, gi, gj))):
                    raise _Unresolved("Could not resolve the contact normal.")
                if gap >= -1e-4 * pair.module:
                    continue
                if iteration == 15:
                    worst = max(worst, -gap / pair.module)
                    continue
                gi *= pair.sign_i
                gj *= pair.sign_j
                effective = inverse[i] * gi * gi + inverse[j] * gj * gj
                if effective <= 1e-24:
                    raise _Unresolved("The contact is locked or the section is degenerate.")
                impulse = -gap / effective
                for axis, gradient in ((i, gi), (j, gj)):
                    correction = inverse[axis] * gradient * impulse
                    q[axis] += correction
                    if not max(abs(correction), abs(q[axis] - prior[axis])) < limit[axis]:
                        raise _Unresolved("A contact correction exceeded a quarter pitch.")
                # Startup impulses alone do not establish sustained engagement.
                if step >= steps // 2:
                    contacts[idx] += 1
                    active[idx] = max(active.get(idx, 0.0), -gap)
                moved = True
            if not moved:
                break
        if step + 1 in sample_steps:
            poses.append(q.copy())
        if witnesses is not None:
            # Save the resolved pose at the largest attempted penetration.
            for idx, depth in active.items():
                if idx not in witnesses or depth > witnesses[idx][0]:
                    pair = meshes[idx]
                    witnesses[idx] = (depth, pair.sign_i * q[pair.i], pair.sign_j * q[pair.j])
        omega = [(a - b) / dt for a, b in zip(q, prior, strict=True)]
        if step >= steps // 2:
            for i, track in tracks.items():
                track.append(q[i])
            for k, (_, i, _, expected) in enumerate(outputs):
                if abs(omega[i]) < 0.05 * abs(expected) * math.tau / 60:
                    stalls[k] += 1

    values = []
    for k, (part, i, sign, expected) in enumerate(outputs):
        speed = sign * (q[i] - initial[i]) * 60 / (math.pi * dt * steps)
        values.append({"part": part, "expected_rpm": expected, "simulated_rpm": speed,
                       "relative_error": abs(speed / expected - 1),
                       "stalled_fraction": stalls[k] * 2 / steps})
        ripple = _ripple_deg(tracks[i])
        values[-1]["travel_ripple_deg"] = ripple
        if i in driven_teeth:
            values[-1]["travel_ripple_pitches"] = ripple * driven_teeth[i] / 360
    return values, contacts, worst


def _solid_contacts(mechanism, shapes, travels, witnesses, overlap):
    """Bracket one dynamically reached contact per mesh on the full solids."""
    from build123d import Axis

    def rotated(name, angle):
        joint = mechanism.joints[name]
        return shapes[name].rotate(Axis(joint.origin, joint.axis), math.degrees(angle))

    rows = []
    links = [link for link in mechanism.links if not isinstance(link, Shaft)]
    for idx, link in enumerate(links):
        a, b = link.driver, link.follower
        _, qa, qb = witnesses[idx]
        follower = rotated(b, qb)
        # Hold B fixed and probe both sides of the expected driving flank
        # by one hundredth of a tooth pitch. The sign follows the local axis.
        delta = math.copysign(math.tau / (100 * link.teeth[0]), travels[a])
        before = overlap(rotated(a, qa - delta), follower)
        after = overlap(rotated(a, qa + delta), follower)
        rows.append({"parts": [a, b], "angles_deg": [math.degrees(qa), math.degrees(qb)],
                     "probe_deg": math.degrees(delta), "backed_off_mm3": before,
                     "advanced_mm3": after, "confirmed": before <= OVERLAP_TOLERANCE_MM3 < after})
    return rows


def simulate(mechanism, shapes, data, *, overlap=None, turn_poses=None):
    """Screen two input turns, measuring free outputs over the second turn."""
    base = {"method": "section_contact_v1", "status": "inconclusive", "input_turns": _TURNS,
            "drag_per_s": _DRAG, "outputs": []}
    try:
        base.update(assumed_coupling=any(isinstance(link, Shaft) for link in mechanism.links),
                    projected_bevel=any(link.kind == "bevel" for link in mechanism.links))
        transfers = data["transmissions"]
        motor = transfers[0]["driver"]
        direction = mechanism.joints[motor].travel
        if not direction:
            raise _Unresolved("Specify a nonzero input travel.")
        rpm = math.copysign(mechanism.rpm or 60.0, direction)
        base.update(input_rpm=rpm, assumed_speed=mechanism.rpm is None, driver=motor)
        if sum(not isinstance(link, Shaft) for link in mechanism.links) > _MAX_MESHES:
            raise _Unresolved("Contact simulation supports up to three gear meshes.")
        # Only the step budget uses nominal speed. No target is supplied
        # to the impulse solve. Bound both CAD sampling and integration.
        travels = {m["part"]: m["rotate"]["degrees"] for m in data["moves"] if "rotate" in m}
        for name in {part for link in mechanism.links for part in (link.driver, link.follower)}:
            bounds = mechanism.joints[name].limits
            if bounds and not bounds[0] <= travels[name] * 360 * _TURNS / abs(direction) <= bounds[1]:
                raise _Unresolved("The declared joint limits prevent two full input turns.")
        fastest = max(abs(travels[link.driver] / travels[motor]) * link.teeth[0]
                      for link in mechanism.links if not isinstance(link, Shaft))
        steps = 2 * math.ceil(max(360, 32 * fastest))
        if steps > _MAX_STEPS:
            raise _Unresolved("A fine or fast stage exceeds the time step budget.")
        shafts, inverse, meshes = _system(mechanism, shapes, data["links"], motor)
        targets = [(t["output"], *shafts[t["output"]], t["ratio"] * rpm) for t in transfers]
        coarse, earlier, error = _integrate(meshes, inverse, rpm, steps // 2, targets)
        witnesses = {}
        poses = [] if turn_poses is not None else None
        values, counts, residual = _integrate(meshes, inverse, rpm, steps, targets, witnesses, poses)
        base.update(steps=steps, contact_impulses=counts, coarse_contact_impulses=earlier,
                    max_residual_modules=max(error, residual))
        if max(error, residual) > 0.01:
            raise _Unresolved("The teeth may bind. The contact solve could not resolve overlap.")
        for check, v in zip(coarse, values, strict=True):
            change = abs(check["simulated_rpm"] - v["simulated_rpm"]) / abs(v["expected_rpm"])
            v["step_sensitivity"] = change
            v["ripple_step_delta_deg"] = abs(check["travel_ripple_deg"] - v["travel_ripple_deg"])
            if change > 0.05:
                raise _Unresolved("Changing the time step changed the speed. Check tooth contact.")
            if (check["stalled_fraction"] > 0.1) != (v["stalled_fraction"] > 0.1):
                raise _Unresolved("Stall detection changed with the time step.")
        if list(map(bool, counts)) != list(map(bool, earlier)):
            raise _Unresolved("Mesh contact changed with the time step.")
        if any(v["stalled_fraction"] > 0.1 for v in values):
            base["reason"] = "An output stalled for over 10% of the measured turn."
        elif any(v["relative_error"] > 0.1 for v in values):
            base["reason"] = "Output speed or direction differs from nominal by over 10%."
        elif not all(counts):
            raise _Unresolved("A mesh coasted without contact during the measured turn.")
        elif overlap is not None:
            probes = _solid_contacts(mechanism, shapes, travels, witnesses, overlap)
            base["solid_contacts"] = probes
            if not all(p["confirmed"] for p in probes):
                raise _Unresolved("The full solids did not confirm the simulated contact. "
                                  "Check flank shape, phase and face alignment.")
        if poses:
            # Prioritize quarter turns, then the intervening angles.
            for q in poses[1::2] + poses[::2]:
                turn_poses.append((math.degrees(q[0]), {
                    name: sign * math.degrees(q[i]) for name, (i, sign) in shafts.items()
                }))
        base["outputs"] = values
        base["status"] = "mismatch" if "reason" in base else "consistent"
    except _Unresolved as problem:
        base["reason"] = str(problem)
    except Exception:  # noqa: BLE001 - an unresolved CAD section cannot establish transmission
        base["reason"] = "Could not resolve the contact sections. Check gear faces and shaft axes."
    return base


def summary(physics):
    """Keep the first output in the compact tool preview. Never echo diagnostics from CAD."""
    prefix = f"Contact simulation ({physics['status']})"
    if physics["status"] == "inconclusive":
        return f"{prefix} {physics['reason']}"
    t = max(physics["outputs"], key=lambda v: max(v["relative_error"], v["stalled_fraction"]))
    assumed = "assumed " if physics["assumed_speed"] else ""
    notes = []
    if physics.get("reason"):
        notes.append(physics["reason"])
    if physics.get("projected_bevel"):
        notes.append("Bevel contact uses a cone projection.")
    if physics.get("assumed_coupling"):
        notes.append("Shaft coupling is assumed.")
    notes.append("Speed on the full rig and under load is unverified.")
    return (f"{prefix} at {assumed}{physics['input_rpm']:g} rpm input, {t['part']} "
            f"{t['simulated_rpm']:.4g} rpm vs nominal {t['expected_rpm']:.4g} rpm. "
            + " ".join(notes))
