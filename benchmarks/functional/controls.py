"""Reference builds and targeted counterexamples. Never imported by oracle.py."""
from math import cos, pi, sin, sqrt

from build123d import Box, Cylinder, Plane, Polygon, Pos, Rot, extrude


# Positive controls use the midpoint of each fit range unless explicitly locked.
# Each negative control changes a single design decision. These identifiers are
# for dataset construction only. Neither checker nor generator receives them.
FAMILIES = {
    "idler": ("development", {"P01": "loose", "P02": "rub"}),
    "square": ("development", {"P03": "spin", "P04": "backlash"}),
    "pin_drive": ("development", {"P05": "undrilled", "P06": "offset"}),
    "puck": ("development", {"P07": "through", "P08": "bottoms_out"}),
    "tunnel": ("development", {"P09": "obstruction", "P10": "rattle"}),
    "head": ("development", {"P11": "small_head", "P12": "no_play"}),
    "resize": ("development", {"P13": "drift", "P14": "stale"}),
    "open": ("development", {"P15": "zero", "P16": "rattle"}),
    "lands": ("heldout", {"P17": "excess", "P18": "eccentric"}),
    "single_flat": ("heldout", {"P19": "spin", "P20": "backlash"}),
    "screw": ("heldout", {"P21": "blind", "P22": "wrong_flat"}),
    "shelf": ("heldout", {"P23": "no_shelf", "P24": "stem_rub"}),
    "dovetail": ("heldout", {"P25": "stale", "P26": "lift"}),
    "clip": ("heldout", {"P27": "narrow", "P28": "buried"}),
    "hex": ("heldout", {"P29": "drift", "P30": "spin"}),
}


def cases():
    return {key: (family, split, fault)
            for family, (split, rows) in FAMILIES.items() for key, fault in rows.items()}


def tube(radius, height, bore):
    return Cylinder(radius, height) - Cylinder(bore, height + 2)


def hex_prism(apothem, length):
    r = apothem * 2 / sqrt(3)
    points = [(r*cos(a*pi/6), r*sin(a*pi/6)) for a in range(1, 12, 2)]
    return extrude(Polygon(*points, align=None), amount=length/2, both=True)


def d_prism(radius, flat_x, length):
    return Cylinder(radius, length) - Pos(flat_x + radius, 0, 0) * Box(
        2*radius, 3*radius, length+2)


def taper(length, bottom, top, height):
    outline = Polygon((-bottom/2, 0), (bottom/2, 0), (top/2, height),
                      (-top/2, height), align=None)
    return extrude(Plane.YZ * outline, amount=length/2, both=True)


def control(brief, *, faulty=False, initial=False):
    """Build a fresh pair. No annotations or labels identify the variant."""
    family, _, defect = cases()[brief["id"]]
    if initial and faulty:
        raise ValueError("Faults are introduced only in the final state")
    fault = defect if faulty else None
    p = brief["parameters"].copy()
    if not initial and fault != "stale":
        p.update(brief["changes"])
    req = brief["interfaces"][0]["requirements"]
    w = p.get("width")
    if brief["defaults"]:
        gap = sum(brief["defaults"]["side_clearance"]) / 2
    else:
        gap = (req.get("min_side_clearance", req.get("min_radial_clearance")) +
               req.get("max_side_clearance", req.get("max_radial_clearance"))) / 2

    if family in ("idler", "resize"):
        r = p["pin_diameter"] / 2
        hole = p.get("bore_diameter", 2*(r+gap)) / 2
        hole += {"loose": 0.5, "rub": -0.26, "drift": 0.07}.get(fault, 0)
        od = p.get("wheel_diameter", p.get("roller_diameter"))
        a = tube(od/2, w, hole)
        b = Cylinder(r, w+8 if family == "idler" else 32)

    elif family in ("square", "single_flat", "hex"):
        outer = p["hub_diameter"]/2 + (1 if fault == "drift" else 0)
        if fault == "backlash":
            gap = 0.8
        if family == "single_flat":
            r = p["shaft_diameter"]/2
            x = r - p["flat_depth"]
            a = d_prism(r, x, w+8)
            tool = d_prism(r+gap, x+gap, w+2)
        else:
            half = p["across_flats"]/2
            scale = sqrt(2) if family == "square" else 2/sqrt(3)
            r = half*scale
            if family == "square":
                a = Box(2*half, 2*half, w+8)
                tool = Box(2*(half+gap), 2*(half+gap), w+2)
            else:
                a = hex_prism(half, w+8)
                tool = hex_prism(half+gap, w+2)
        b = Cylinder(outer, w) - (Cylinder(r+gap, w+2) if fault == "spin" else tool)

    elif family in ("pin_drive", "screw"):
        r = p["shaft_diameter"]/2
        outer = p["hub_diameter"]/2
        b = tube(outer, w, r+gap)
        if family == "pin_drive":
            a = Cylinder(r, w+10)
            drill = Rot(Y=90) * Cylinder(req["pin_diameter"]/2+0.1, 2*outer+2)
            if fault != "undrilled":
                a -= drill
            b -= Pos(0, 0, 0.65 if fault == "offset" else 0) * drill
        else:
            a = d_prism(r, r-p["flat_depth"], w+10)
            if fault == "wrong_flat":
                a = Rot(Z=90) * a
            start = r + 2 if fault == "blind" else 0
            b -= Pos((outer+start)/2, 0, 0) * Rot(Y=90) * Cylinder(
                req["pilot_diameter"]/2, outer-start+0.5)

    elif family in ("puck", "shelf"):
        r = p.get("insert_diameter", p.get("flange_diameter")) / 2
        t, side, depth = p["base_thickness"], p["base_side"], req["seat_depth"]
        a = Pos(0, 0, -depth/2) * Cylinder(r, depth)
        b = Pos(0, 0, -t/2) * Box(side, side, t)
        pocket = depth - (0.5 if fault == "bottoms_out" else 0)
        if fault in ("through", "no_shelf"):
            pocket = t+1
        b -= Pos(0, 0, (1-pocket)/2) * Cylinder(r+gap, pocket+1)
        if family == "shelf":
            stem = p["stem_diameter"]/2
            a += Pos(0, 0, -(t+3)/2) * Cylinder(stem, t+3)
            b -= Pos(0, 0, -t/2) * Cylinder(stem+(-0.1 if fault == "stem_rub" else gap), t+2)

    elif family in ("tunnel", "open", "dovetail"):
        length = p["slider_length"]
        run = length + 2*p.get("travel", req["travel"])
        width = p.get("slider_width", p.get("bottom_width"))
        h = p["slider_height"]
        if fault == "rattle":
            gap = 0.9
        if fault == "zero":
            gap = 0
        if family == "tunnel":
            a = Box(length, width, h)
            b = Box(run, width+8, h+8) - Box(run+2, width+2*gap, h+2*gap)
            if fault == "obstruction":
                b += Pos(run/2-2, width/2, 0) * Box(3, 2, h/2)
        elif family == "open":
            a = Pos(0, 0, h/2) * Box(length, width, h)
            b = Pos(0, 0, (h-3)/2) * Box(run, width+8, h+3)
            b -= Pos(0, 0, h) * Box(run+2, width+2*gap, 2*h)
        else:
            a = taper(length, width, p["top_width"], h)
            b = Pos(0, 0, (h-4)/2) * Box(run, width+10, h+4)
            top = width if fault == "lift" else p["top_width"]
            b -= taper(run+2, width+2*gap, top+2*gap, h)

    elif family in ("head", "clip"):
        t = p["thickness"]
        r = p.get("shank_diameter", p.get("shaft_diameter")) / 2
        b = tube(p["collar_diameter"]/2, t, r+gap)
        z = t/2 + req["axial_play"]
        if family == "head":
            length = t + 6 + req["axial_play"]
            radius = r+0.1 if fault == "small_head" else p["head_diameter"]/2
            a = Pos(0, 0, length/2-t/2-6) * Cylinder(r, length)
            a += Pos(0, 0, (t/2 if fault == "no_play" else z)+1.5) * Cylinder(radius, 3)
        else:
            width = p["ring_thickness"] + (0.1 if fault != "narrow" else -0.2)
            if fault == "buried":
                z -= 1.5
            a = Cylinder(r, t+12)
            a -= Pos(0, 0, z+width/2) * tube(r+1, width, r-p["groove_depth"])

    elif family == "lands":
        r = p["shaft_diameter"]/2
        land = p["land_length"]
        a = Cylinder(r, w+12)
        b = tube(p["sleeve_diameter"]/2, w, r+2)
        for sign in [-1, 1]:
            dx = 0.35 if fault == "eccentric" and sign == 1 else 0
            extra = 0.4 if fault == "excess" and sign == -1 else 0
            end = Cylinder(r+3, land) - Pos(dx, 0, 0) * Cylinder(r+gap+extra, land+2)
            b += Pos(0, 0, sign*(w-land)/2) * end
    else:
        raise ValueError(f"Unknown family {family}")

    # Normalize controls to plain solids, including boxes and primitive cylinders.
    if any(len(part.solids()) != 1 or not part.is_valid for part in (a, b)):
        raise ValueError(f"{brief['id']} invalid control")
    return dict(zip(brief["parts"], (a.solids()[0], b.solids()[0]), strict=True))
