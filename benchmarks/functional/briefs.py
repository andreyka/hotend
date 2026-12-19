"""Public CAD requests. Dictionaries returned by requests() contain no answers."""
from __future__ import annotations


def requests():
    result = {}

    def add(key, intro, body, kind, parts, features, parameters, requirements,
            *, changes=None, locks=(), defaults=None, hardware=()):
        names = parts.split()
        text = (f"{intro} {body} Dimensions are in mm and clearances are per side. "
                "Use the origin as the center unless indicated and Z as the cylinder axis. "
                "Use straight prismatic stock or turned stock with sharp edges, "
                "without extra holes, recesses or ribs.")
        if changes:
            text += " Then change " + ", ".join(f"{k} to {v}" for k, v in changes.items())
            text += ". Preserve " + ", ".join(locks) + "."
        if defaults:
            text += " Select a value within each permitted default range."
        result[key] = {
            "id": key, "text": text, "parts": names, "parameters": parameters,
            "changes": changes or {}, "locks": list(locks), "defaults": defaults or {},
            "interfaces": [{
                "kind": kind, "moving": names[0], "fixed": names[1],
                "axis": "x" if kind == "slide" else "z",
                "features": features.split(), "hardware": list(hardware),
                "requirements": requirements,
            }],
        }

    # Every dimension is in mm. Cylinders and blocks are centered at the origin
    # unless the individual request says otherwise. Clearance is per side.
    for key, purpose, d, od, length in [
        ("P01", "Make a low-drag cable idler.", 8, 30, 12),
        ("P02", "Support a rotating map dial on a stub spindle.", 5, 48, 5),
    ]:
        add(key, purpose,
            "Center a cylindrical wheel on a straight pin. The pin projects 4 mm "
            "past each end. Leave the through bore free to rotate a full turn.",
            "free_rotation", "wheel pin", "round_bore round_shaft",
            dict(pin_diameter=d, wheel_diameter=od, width=length),
            dict(min_radial_clearance=0.12, max_radial_clearance=0.28))

    for key, purpose, size, od, width in [
        ("P03", "Provide positive drive for a winding crank.", 8, 25, 10),
        ("P04", "Couple a manual feed knob to a square shaft.", 12, 36, 14),
    ]:
        add(key, purpose,
            "Use a square prism and matching through socket in a round hub. The "
            "shaft is 8 mm longer than the hub. Align flats with X and Y. "
            "Limit angular play in either direction without purchased hardware.",
            "drive", "shaft hub", "square_shaft square_socket",
            dict(across_flats=size, hub_diameter=od, width=width),
            dict(min_side_clearance=0.07, max_side_clearance=0.17, max_lash_deg=5))

    for key, purpose, d, od, width, pin in [
        ("P05", "Cross-pin a film take-up hub.", 10, 24, 12, 3),
        ("P06", "Pin a flywheel to a round spindle.", 16, 44, 16, 4),
    ]:
        add(key, purpose,
            "Use a coaxial shaft extending 5 mm beyond either face of a round hub. "
            "Drill both parts all the way along X through the origin for a separate "
            "straight pin. Allow 0.05 to 0.15 mm radial pin clearance. Leave the pin out.",
            "drive", "shaft hub", "cross_drilled_shaft cross_drilled_hub",
            dict(shaft_diameter=d, hub_diameter=od, width=width),
            dict(min_radial_clearance=0.08, max_radial_clearance=0.22, pin_diameter=pin),
            hardware=["cross_pin"])

    for key, purpose, d, height, side, floor in [
        ("P07", "Seat a round badge flush in a square plaque.", 22, 3, 34, 3),
        ("P08", "Recess a ceramic pad in a pedestal.", 32, 6, 50, 4),
    ]:
        add(key, purpose,
            "Put the square base top at Z=0. Drop a cylindrical insert from above "
            "into a blind pocket with a flat supporting floor. Make both tops flush.",
            "seat", "insert base", "cylindrical_insert blind_pocket",
            dict(insert_diameter=d, base_side=side, base_thickness=height+floor),
            dict(seat_depth=height, min_floor=floor,
                 min_radial_clearance=0.1, max_radial_clearance=0.25))

    for key, purpose, length, width, h, travel in [
        ("P09", "Guide a rectangular indexing ram.", 24, 12, 8, 18),
        ("P10", "Let a flat shutter shuttle in a boxed guide.", 30, 18, 4, 24),
    ]:
        add(key, purpose,
            "Center the rectangular slider inside a closed rectangular through tunnel "
            "in a block 8 mm wider and taller. The guide is twice the requested travel "
            "longer than the slider. Permit full travel from center both ways along X.",
            "slide", "slider guide", "rectangular_bar rectangular_tunnel",
            dict(slider_length=length, slider_width=width, slider_height=h),
            dict(min_side_clearance=0.14, max_side_clearance=0.30, travel=travel))

    for key, purpose, d, od, t, head in [
        ("P11", "Keep a lift pin from falling through a collar.", 8, 26, 10, 14),
        ("P12", "Capture a spring plunger with an integral flange.", 12, 32, 14, 20),
    ]:
        add(key, purpose,
            "Center a round collar on Z=0. A round pin extends 6 mm below it. Leave "
            "axial play above the collar before the 3 mm thick integral circular head "
            "arrests downward motion. The shank must slide freely.",
            "retention", "pin collar", "headed_pin through_collar",
            dict(shank_diameter=d, head_diameter=head, collar_diameter=od, thickness=t),
            dict(min_radial_clearance=0.1, max_radial_clearance=0.25,
                 min_shoulder=2, axial_play=0.5))

    for key, purpose, d, od, w, edits in [
        ("P13", "Resize a smooth capstan roller for wider webbing.", 10, 28, 12, dict(width=19)),
        ("P14", "Increase the diameter of a free-running pulley blank.", 6, 22, 8, dict(roller_diameter=32)),
    ]:
        add(key, purpose,
            "Make a coaxial cylindrical roller and a 32 mm long pin. Preserve running "
            "clearance and the exact bore diameter throughout the revision.",
            "free_rotation", "roller pin", "round_bore round_shaft",
            dict(pin_diameter=d, bore_diameter=d+0.4, roller_diameter=od, width=w),
            dict(min_radial_clearance=0.1, max_radial_clearance=0.3),
            changes=edits, locks=["pin_diameter", "bore_diameter"])

    for key, purpose, length, w, h, travel in [
        ("P15", "Make a removable carriage for a sample tray.", 32, 18, 6, 22),
        ("P16", "Guide a lift-out strip in an open channel.", 25, 11, 9, 15),
    ]:
        add(key, purpose,
            "Rest a rectangular slider on the Z=0 floor of an open U channel. Give "
            "the guide a 3 mm floor, an overall width 8 mm over the slider width, "
            "sides flush with slider top, and length equal to the slider plus travel in both "
            "directions. Center both parts in X and Y. Pick a running gap.",
            "slide", "slider guide", "rectangular_bar open_channel",
            dict(slider_length=length, slider_width=w, slider_height=h),
            dict(travel=travel), defaults=dict(side_clearance=[0.16, 0.35]))

    for key, purpose, d, od, w, land in [
        ("P17", "Support a survey drum shaft in two journal lands.", 12, 26, 30, 6),
        ("P18", "Guide a spinning pointer spindle in a relieved sleeve.", 7, 18, 22, 4),
    ]:
        add(key, purpose,
            "Run a round shaft through a one-piece cylindrical sleeve. Leave equal "
            "length end lands and a central relief bore 4 mm over shaft diameter "
            "between them. The shaft is 12 mm longer than the sleeve. Both lands "
            "must allow a full turn.",
            "free_rotation", "shaft sleeve", "round_shaft dual_journal",
            dict(shaft_diameter=d, sleeve_diameter=od, width=w, land_length=land),
            dict(min_radial_clearance=0.09, max_radial_clearance=0.19))

    for key, purpose, d, flat, od, w in [
        ("P19", "Drive a tuner wheel with a D shaft.", 10, 2, 23, 10),
        ("P20", "Transmit torque to a compact handwheel using one flat.", 14, 3, 40, 13),
    ]:
        add(key, purpose,
            "Cut the shaft flat from the +X side over its entire length. Use a matching "
            "D through socket in a round hub. Project the shaft 4 mm each end. Keep "
            "the same clearance limits on the flat and arc. Limit play both ways.",
            "drive", "shaft hub", "d_shaft d_socket",
            dict(shaft_diameter=d, flat_depth=flat, hub_diameter=od, width=w),
            dict(min_radial_clearance=0.08, max_radial_clearance=0.18, max_lash_deg=6))

    for key, purpose, d, flat, od, w, pilot in [
        ("P21", "Prepare a pulley hub for a radial set screw.", 12, 1.5, 28, 10, 3.3),
        ("P22", "Lock a phase dial to a shaft with a single purchased screw.", 16, 2, 38, 14, 4.2),
    ]:
        add(key, purpose,
            "Make a round through bore and a radial tap pilot from +X only through "
            "the hub wall at Y=Z=0. The pilot must reach a full-length +X shaft "
            "flat centered under the screw. The shaft projects 5 mm each end. Model "
            "the pilot but omit the thread and the external screw.",
            "drive", "shaft hub", "shaft_flat radial_pilot",
            dict(shaft_diameter=d, flat_depth=flat, hub_diameter=od, width=w),
            dict(min_radial_clearance=0.08, max_radial_clearance=0.2, pilot_diameter=pilot),
            hardware=["set_screw"])

    for key, purpose, d, stem, t, thick, side in [
        ("P23", "Support a flanged sensor bushing on a shoulder.", 26, 16, 4, 12, 44),
        ("P24", "Locate a stepped press pad with an open underside.", 34, 20, 6, 15, 50),
    ]:
        add(key, purpose,
            "Center a stepped insert flush with the Z=0 top of a square block. "
            "The flange rests on an annular shelf. Its smaller stem passes all "
            "the way through and projects 3 mm below the base. Control both radial fits.",
            "seat", "insert base", "flanged_insert stepped_pocket",
            dict(flange_diameter=d, stem_diameter=stem, base_thickness=thick, base_side=side),
            dict(min_radial_clearance=0.1, max_radial_clearance=0.24, seat_depth=t, min_shoulder=3))

    for key, purpose, length, bottom, top, h, travel, edits in [
        ("P25", "Extend the stroke of a captive camera shoe.", 24, 22, 14, 6, 14, dict(travel=24)),
        ("P26", "Lengthen a captive scribing carriage.", 20, 18, 12, 7, 16, dict(slider_length=32)),
    ]:
        add(key, purpose,
            "Use a symmetric dovetail slider tapering linearly from its wider Z=0 "
            "foot to its top. It rests on a 4 mm floor. Cut a matching open-top "
            "guide 10 mm wider than the foot, flush at the top and sized exactly "
            "for the slider plus travel both ways. Hold horizontal clearance over "
            "the full slope. Allow travel along X and prevent upward extraction.",
            "slide", "slider guide", "dovetail_bar dovetail_channel",
            dict(slider_length=length, bottom_width=bottom, top_width=top, slider_height=h, travel=travel),
            dict(min_side_clearance=0.15, max_side_clearance=0.30, travel=edits.get("travel", travel)),
            changes=edits, locks=["bottom_width", "top_width", "slider_height"])

    for key, purpose, d, od, t, depth, ring in [
        ("P27", "Retain a pivot pin above a guide sleeve.", 12, 26, 9, 1, 1.2),
        ("P28", "Stop downward drift of a rotating mandrel.", 18, 34, 14, 1.5, 1.8),
    ]:
        add(key, purpose,
            "Center a round collar on Z=0 and extend the shaft 6 mm past each end. "
            "Machine a rectangular annular groove above the top face. Its lower edge "
            "is axial_play above that face. The purchased ring fills groove depth, "
            "is 0.1 mm thinner than the groove and projects 2 mm past the shaft "
            "radius to stop downward motion. Omit the ring itself.",
            "retention", "shaft collar", "ring_groove through_collar",
            dict(shaft_diameter=d, collar_diameter=od, thickness=t, groove_depth=depth, ring_thickness=ring),
            dict(min_radial_clearance=0.1, max_radial_clearance=0.22, axial_play=0.6, min_shoulder=1.5),
            hardware=["snap_ring"])

    for key, purpose, flats, od, w, edits in [
        ("P29", "Upsize a detachable hex drive for a winch.", 10, 28, 12, dict(across_flats=14)),
        ("P30", "Widen a hex coupler for more engagement.", 16, 36, 9, dict(width=17)),
    ]:
        add(key, purpose,
            "Center a regular hex shaft with flats normal to X in a matching "
            "through socket in a round hub. The shaft projects 4 mm beyond either "
            "face. Choose a normal gap per flat and preserve positive drive.",
            "drive", "shaft hub", "hex_shaft hex_socket",
            dict(across_flats=flats, hub_diameter=od, width=w),
            dict(max_lash_deg=6), defaults=dict(side_clearance=[0.08, 0.16]),
            changes=edits, locks=["hub_diameter"])

    return result
