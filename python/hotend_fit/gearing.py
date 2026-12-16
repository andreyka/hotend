"""Discrete sizing for the parallel-shaft example. No CAD kernel or external solver."""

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
