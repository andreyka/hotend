"""Size spur trains and build bevel gears. Only a geometry request loads the CAD kernel."""

from __future__ import annotations

import math


def spur_options(centers, ratio: float, *, min_module: float = 1.0,
                 max_error: float = 0.02, root_radius: float = 0.0) -> list[dict]:
    """Choose spur train tooth counts for two or three fixed XY shaft centres.

    ratio is signed output rpm divided by input rpm, axes parallel to +Z.
    A pair reverses direction. Adding an idler preserves direction. All
    dimensions are in mm. max_error is a fraction of the target magnitude.
    Set root_radius to the bore radius plus the desired web below the teeth.

    Example: spur_options([(0, 0), (30, 0), (70, 0)], 0.6)
    Returns coarse teeth first, then finer alternatives only if they reduce
    speed error. [] means no solution in the limits. Do not relocate a fixed
    shaft silently. Use the chosen teeth in the "spur train" recipe and
    retarget MOTION to check the actual solids. Assumes external gears with
    the recipe's 25 degree pressure angle and 1.25 module dedendum.
    Predicted speed excludes slip, wear and losses.
    """
    if (len(centers) not in (2, 3)
            or any(len(c) != 2 or not all(math.isfinite(v) for v in c) for c in centers)):
        raise ValueError("Use two or three finite XY centres in drive order")
    if (not all(math.isfinite(v) for v in (ratio, min_module, max_error, root_radius))
            or min_module <= 0 or root_radius < 0 or not 0 <= max_error < 1):
        raise ValueError("Check minimum module, root radius and fractional error")
    idler = len(centers) == 3
    if ratio == 0 or (ratio > 0) != idler:
        raise ValueError("A pair needs a negative ratio and a three-gear train a positive ratio")
    first = math.dist(centers[0], centers[1])
    last = math.dist(centers[-2], centers[-1])
    span = math.dist(centers[0], centers[-1])
    if min(first, last, span) <= 0 or not all(math.isfinite(v) for v in (first, last, span)):
        raise ValueError("Shaft centres must be distinct and distances finite")

    # The first mesh fixes the module. In an idler train that leaves at
    # most one possible integer count at the output for each input pair.
    best = []
    threshold = math.inf
    for total in range(24, 321):
        module = first / (total / 2)
        if module < min_module:
            break
        if idler:
            second_total = last / (module / 2)
            if not 24 - 1e-8 <= second_total <= 320 + 1e-8:
                continue
            second = round(second_total)
            if not math.isclose(second_total, second, rel_tol=1e-10, abs_tol=1e-10):
                continue
        choice = None
        for driver in range(max(12, total - 160), min(160, total - 12) + 1):
            mate = total - driver
            teeth = [driver, mate]
            if idler:
                output = second - mate
                if not 12 <= output <= 160 or span <= module * (2 + (driver + output) / 2):
                    continue
                teeth.append(output)
            if module * (min(teeth) / 2 - 1.25) <= root_radius:
                continue
            actual = (driver if idler else -driver) / teeth[-1]
            error = abs(actual - ratio) / abs(ratio)
            if error <= max_error and error < threshold:
                threshold = error
                choice = {"teeth": teeth, "module_mm": module, "ratio": actual,
                          "relative_error": error}
        if choice:
            best.append(choice)
        if threshold == 0:
            break
    return best


def bevel_train(path, bore: float | dict[str, float], *, face_fraction: float = 0.28,
                backlash: float = 0.1) -> dict:
    """Build a multi-axis bevel gear train from one literal MOTION path.

    Start with the "bevel pair" recipe's MOTION. Replace its build function.

        from hotend_fit.gearing import bevel_train

        def build(p, ctx):
            return bevel_train(MOTION["paths"][0], bore=p.bore, backlash=p.gap)

    Give bore as a finished diameter in mm or a diameter per gear, e.g.
    {"pinion": 4, "wheel": 6}. Backlash is total tangential play in mm
    at the large end of each pair. Face fraction spans up to 1/3 of the cone.

    For each bevel link, use two new revolute joints on perpendicular
    intersecting axes. At mid-face, module_mm = outer module * (1 - face_fraction/2).
    Distance from the apex to each origin = module_mm * opposite tooth count / 2.
    Use 12 to 120 teeth and at most 2:1 per mesh. Join coaxial gears
    with a shaft link. Reversing an axis changes the travel sign convention.
    Set input travel and allow at least four steps per pitch at every stage.

    Returns named gears only. Provide shafts and locking hardware separately.
    Check motion, taper and engagement on the built solids. The faceted teeth
    approximate an involute. Test printed fit and torque on a prototype.
    """
    from .contract import TravelPath
    from .mechanism import Bevel, Spur

    mechanism = TravelPath.model_validate(path).mechanism
    if mechanism is None or any(isinstance(link, Spur) for link in mechanism.links):
        raise ValueError("Use a mechanism with bevel and optional shaft links only")
    pairs = [link for link in mechanism.links if isinstance(link, Bevel)]
    names = [name for link in pairs for name in (link.driver, link.follower)]
    if len(names) != len(mechanism.joints) or set(names) != mechanism.joints.keys():
        raise ValueError("Use each joint in exactly one bevel pair. Connect stages with shaft links")
    bores = bore if isinstance(bore, dict) else dict.fromkeys(names, bore)
    if bores.keys() != mechanism.joints.keys():
        raise ValueError("Supply a bore diameter for every gear and no extra names")
    for label, value in [("face fraction", face_fraction), ("backlash", backlash), *bores.items()]:
        if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
            raise ValueError(f"Use a positive finite value for {label}")
    if face_fraction > 1 / 3:
        raise ValueError("Face fraction must be at most 1/3")

    from build123d import Plane, Vector

    from .recipes.bevel_pair import bevel_pair

    parts = {}
    for link in pairs:
        driver, follower = mechanism.joints[link.driver], mechanism.joints[link.follower]
        a, b = Vector(driver.origin), Vector(follower.origin)
        axis = Vector(driver.direction)
        # Project the second pitch centre onto the first axis. Orient the cones
        # outwards even when the declared positive rotations point inwards.
        apex = a + axis * (b - a).dot(axis)
        frame = Plane(origin=apex, x_dir=b - apex, z_dir=a - apex)
        outer = link.module_mm / (1 - face_fraction / 2)
        first, second = bevel_pair((0, 0, 0), "+z", "+x", link.teeth, outer,
                                   bores[link.driver], driven_bore=bores[link.follower],
                                   face_fraction=face_fraction, backlash=backlash)
        parts[link.driver] = frame.location * first
        parts[link.follower] = frame.location * second
    return parts
