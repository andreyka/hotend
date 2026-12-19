"""Geometric witnesses for the public interfaces. No control shapes or IDs."""
from __future__ import annotations

from math import isfinite

from build123d import Box, Cylinder, Plane, Polygon, Pos, Rot, Shape, extrude

TOL = 0.005              # mm, geometric witness inset
VOLUME_EPS = 0.00001     # mm^3, numerical boolean noise


def cyl(radius, bottom, top):
    return Pos(0, 0, (top+bottom)/2) * Cylinder(radius, top-bottom)


def ring(inner, outer, bottom, top):
    return cyl(outer, bottom, top) - cyl(inner, bottom-1, top+1)


def drill(radius, start, end):
    return Pos((start+end)/2, 0, 0) * Rot(Y=90) * Cylinder(radius, end-start)


def volume(shape):
    return 0.0 if shape is None else shape.volume


def profile(feature, p, offset, length):
    """Drive envelope via intersecting independent half-spaces."""
    if feature == "d_shaft":
        r = p["shaft_diameter"]/2 + offset
        x = r - p["flat_depth"]
        return Cylinder(r, length) & (Pos((x-r)/2, 0, 0) * Box(r+x, 3*r, length+2))
    span = p["across_flats"] + 2*offset
    planes = (0, 90) if feature == "square_shaft" else (0, 60, 120)
    poly = Cylinder(span, length)
    for angle in planes:
        poly = poly & (Rot(Z=angle) * Box(span, 3*span, length+2))
    return poly


def inspect(brief, parts, *, initial=False):
    """Return every violated geometric contract. Final dimensions are the default."""
    errors = []

    def expect(ok, name):
        if not ok and name not in errors:
            errors.append(name)

    def clear(part, zone, name):
        expect(volume(part & zone) <= VOLUME_EPS, name)

    def contains(part, zone, name):
        expect(volume(zone - part) <= VOLUME_EPS, name)

    def blocks(part, zone, name):
        expect(volume(part & zone) > VOLUME_EPS, name)

    def bounds(part, size, center_z=0.0, name="dimensions"):
        box = part.bounding_box()
        for actual, target in zip((*box.size, *box.center()), (*size, 0, 0, center_z)):
            expect(abs(actual-target) <= TOL, name)

    if not isinstance(parts, dict) or set(parts) != set(brief["parts"]):
        return ["part_names"]
    for part in parts.values():
        if (not isinstance(part, Shape) or not part.is_valid or len(part.solids()) != 1
                or not isfinite(part.volume) or part.volume <= VOLUME_EPS):
            return ["invalid_solid"]

    iface, = brief["interfaces"]
    feature = iface["features"][0]
    kind = iface["kind"]
    p = brief["parameters"].copy()
    if not initial:
        p.update(brief["changes"])
    req = iface["requirements"]
    a, b = parts[iface["moving"]], parts[iface["fixed"]]
    clear(a, b, "assembled_collision")
    w = p.get("width")
    if brief["defaults"]:
        lo, hi = brief["defaults"]["side_clearance"]
    elif "min_side_clearance" in req:
        lo, hi = req["min_side_clearance"], req["max_side_clearance"]
    else:
        lo, hi = req["min_radial_clearance"], req["max_radial_clearance"]
    e = TOL
    lo -= e
    hi += e

    def fit(part, radius, outer, low, high, relief=None):
        clear(part, cyl(radius+lo, low, high), "minimum_clearance")
        wall = ring(radius+hi, outer-e, low+e, high-e)
        if relief is not None:
            wall -= relief
        contains(part, wall, "maximum_clearance")

    def shaft(part, r, height):
        bounds(part, (2*r, 2*r, height))
        contains(part, Cylinder(r-e, height-2*e), "shaft_material")
        clear(part, ring(r+e, 2*r, -height, height), "shaft_envelope")

    if kind == "free_rotation":
        if feature == "round_bore":
            r = p["pin_diameter"]/2
            od = p.get("wheel_diameter", p.get("roller_diameter"))
            shaft(b, r, w+8 if "wheel_diameter" in p else 32)
            bounds(a, (od, od, w))
            if "bore_diameter" in p:
                lo, hi = (p["bore_diameter"]/2-r + delta for delta in (-e, e))
            fit(a, r, od/2, -w/2, w/2)
        else:
            r = p["shaft_diameter"]/2
            outer = p["sleeve_diameter"]/2
            shaft(a, r, w+12)
            bounds(b, (2*outer, 2*outer, w))
            shoulder = w/2 - p["land_length"]
            for low, high in [(-w/2, -shoulder), (shoulder, w/2)]:
                fit(b, r, outer, low, high)
            clear(b, cyl(r+2-e, -shoulder+e, shoulder-e), "relief")
            contains(b, ring(r+2+e, outer-e, -shoulder+e, shoulder-e), "relief")
        for angle in (37, 90, 183, 271):
            clear(Rot(Z=angle)*a, b, "rotation_blocked")

    elif kind == "drive" and not iface["hardware"]:
        outer = p["hub_diameter"]/2
        bounds(b, (2*outer, 2*outer, w))
        contains(a, profile(feature, p, -e, w+8-2*e), "shaft_profile")
        expect(volume(a - profile(feature, p, e, w+8+2*e)) <= VOLUME_EPS, "shaft_profile")
        clear(b, profile(feature, p, lo, w+1), "minimum_clearance")
        band = Cylinder(outer-e, w-2*e) - profile(feature, p, hi, w+2)
        contains(b, band, "socket_profile")
        for direction in (-1, 1):
            # Positive area overlap beyond the allowed play proves interference
            # would arrest a rigid, coaxially constrained shaft by this angle.
            angle = direction*req["max_lash_deg"]
            blocks(Rot(Z=angle)*a, b, "drive_slips")

    elif kind == "drive":
        r = p["shaft_diameter"]/2
        outer = p["hub_diameter"]/2
        bounds(b, (2*outer, 2*outer, w))
        if iface["hardware"] == ["cross_pin"]:
            pin = req["pin_diameter"]/2
            path = drill(pin+0.05-e, -outer-1, outer+1)
            limit = drill(pin+0.15+e, -outer-1, outer+1)
            clear(a, path, "pin_path")
            clear(b, path, "pin_path")
            contains(a, Cylinder(r-e, w+10-2*e) - limit, "pin_bearing")
            bounds(a, (2*r, 2*r, w+10))
            fit(b, r, outer, -w/2, w/2, limit)
        elif iface["hardware"] == ["set_screw"]:
            pilot = req["pilot_diameter"]/2
            flat = r - p["flat_depth"]
            clear(b, drill(pilot-e, 0, outer+1), "pilot_path")
            fit(b, r, outer, -w/2, w/2, drill(pilot+e, 0, outer+1))
            clear(a, drill(pilot-e, flat+e, outer+1), "screw_access")
            contains(a, drill(pilot-e, flat-0.3, flat-e), "screw_landing")
            contains(a, profile("d_shaft", p, -e, w+10-2*e), "shaft_flat")
            expect(volume(a - profile("d_shaft", p, e, w+10+2*e)) <= VOLUME_EPS, "shaft_flat")
        else:
            raise ValueError("Unknown drive hardware")

    elif kind == "seat":
        side, t = p["base_side"], p["base_thickness"]
        depth = req["seat_depth"]
        r = p.get("insert_diameter", p.get("flange_diameter")) / 2
        bounds(b, (side, side, t), -t/2)
        fit(b, r, side/2, -depth, 0)
        contains(a, cyl(r-e, -depth+e, -e), "flange")
        if feature == "cylindrical_insert":
            bounds(a, (2*r, 2*r, depth), -depth/2)
            contains(b, cyl(r+hi, -t+e, -depth-e), "floor")
        else:
            stem = p["stem_diameter"]/2
            bounds(a, (2*r, 2*r, t+3), -(t+3)/2)
            contains(a, cyl(stem-e, -t-3+e, -depth), "stem")
            fit(b, stem, side/2, -t, -depth)
            contains(b, ring(r-req["min_shoulder"], r-e, -depth-0.3, -depth-e), "shelf")
        clear(Pos(0, 0, 0.25)*a, b, "insertion")
        blocks(Pos(0, 0, -0.05)*a, b, "unsupported")

    elif kind == "slide":
        length = p["slider_length"]
        travel = p.get("travel", req["travel"])
        run = length+2*travel
        width = p.get("slider_width", p.get("bottom_width"))
        h = p["slider_height"]
        tunnel = iface["features"][1] == "rectangular_tunnel"
        captive = feature == "dovetail_bar"
        floor = 4 if captive else 3
        outer = width+(10 if captive else 8)
        bounds(a, (length, width, h), 0 if tunnel else h/2)
        bounds(b, (run, outer, h+8 if tunnel else h+floor), 0 if tunnel else (h-floor)/2)
        top = p.get("top_width", width)

        def sweep(gap, extent):
            if tunnel:
                return Box(extent, width+2*gap, h+2*gap)
            bottom_y = width/2+gap
            top_y = top/2+gap
            cross = Polygon((bottom_y, 0), (top_y, h), (-top_y, h),
                            (-bottom_y, 0), align=None)
            return extrude(Plane.YZ*cross, amount=extent/2, both=True)

        contains(a, sweep(-e, length-2*e), "slider_profile")
        expect(volume(a - sweep(e, length+2*e)) <= VOLUME_EPS, "slider_profile")
        clear(b, sweep(lo, run+1), "minimum_clearance")
        body = (Box(run-2*e, outer-2*e, h+8-2*e) if tunnel else
                Pos(0, 0, (h-floor)/2) * Box(run-2*e, outer-2*e, h+floor-2*e))
        contains(b, body - sweep(hi, run+1), "maximum_clearance")
        for fraction in (-1, -0.5, 0.5, 1):
            clear(Pos(fraction*travel, 0, 0)*a, b, "travel_blocked")
        if captive:
            blocks(Pos(0, 0, h/2)*a, b, "lift_out")
        if not tunnel:
            blocks(Pos(0, 0, -0.05)*a, b, "floor")

    elif kind == "retention":
        t = p["thickness"]
        r = p.get("shank_diameter", p.get("shaft_diameter")) / 2
        outer = p["collar_diameter"]/2
        play = req["axial_play"]
        z = t/2+play
        bounds(b, (2*outer, 2*outer, t))
        fit(b, r, outer, -t/2, t/2)
        contains(a, cyl(r-e, -t/2-6+e, z-e), "shank")
        if feature == "headed_pin":
            head = p["head_diameter"]/2
            contains(a, cyl(head-e, z+e, z+3-e), "head")
            bounds(a, (2*head, 2*head, t+play+9), (play-3)/2)
            stop = a
        else:
            bounds(a, (2*r, 2*r, t+12))
            root = r-p["groove_depth"]
            thick = p["ring_thickness"]
            clear(a, ring(root+e, r+1, z+e, z+thick+0.1-e), "ring_path")
            contains(a, cyl(root-e, z-e, z+thick+0.1+e), "groove_root")
            contains(a, cyl(r-e, z+thick+0.1+e, t/2+6-e), "upper_lip")
            stop = ring(root+e, r+2, z, z+thick)
            clear(a, stop, "ring_path")
        contains(stop, ring(r+hi, r+hi+req["min_shoulder"], z+e, z+0.5), "shoulder")
        clear(Pos(0, 0, -play+e)*stop, b, "early_stop")
        blocks(Pos(0, 0, -play-0.05)*stop, b, "no_stop")
    else:
        raise ValueError("Unknown interface")
    return errors
