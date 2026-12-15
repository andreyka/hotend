"""Tray with dividers: equal compartments with a minimum usable width and depth.

Dimension rules (LAWS) check the numbers before CAD. This example keeps an opening
24 mm wide and 5 mm deep or larger in every compartment. Change these design goals
to suit the contents. The printer's minimum wall still applies.

In derive, use PARAMS names or earlier formulas. Use the results as p.name in build.
In require, give each rule a name and one comparison (< <= == >= >). Match units.
Use mm, g and deg as unit constants. Counts and ratios have no units. Add and
subtract like quantities. Multiply or divide by literal constants only. No calls,
powers or products of sliders. The divider spacing depends on cells and wall,
so check it in build. A rule about numbers cannot certify the finished solid.
Use plan_design with adjust=["width", "wall"] and sizes_only=true to try the
PARAMS and LAWS before coding. Set goal="min" to minimize the first input.
Where deviations are known, add e.g. "tolerances": {"width": 0.1, "wall": 0.05}
to LAWS. This subtracts 0.2 mm from the worst clear width here. Use only
supported assumptions. The built solid uses nominal values. Check the finished
part with a separate CONTRACT. A dimension with axis="y" measures its whole
outside width. A cavity_min checks an inside opening.
Tags: tray, dividers, compartments, dimension rules, laws
"""

from build123d import *

PARAMS = {
    "length": {"default": 160.0, "min": 60.0, "max": 250.0, "unit": "mm", "provenance": "style"},
    "width": {"default": 80.0, "min": 30.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 25.0, "min": 8.0, "max": 80.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 1.6, "min": 1.2, "max": 3.0, "unit": "mm", "provenance": "style"},
    "cells": {"default": 4, "min": 1, "max": 8, "unit": "count", "provenance": "style"},
}

LAWS = {
    "derive": {"inside": "length - 2 * wall", "inner_width": "width - 2 * wall"},
    "require": {
        "open_length": "inside > 0 * mm",
        "clear_width": "inner_width >= 24 * mm",
        "usable_depth": "height - wall >= 5 * mm",
    },
}


def build(p, ctx):
    if p.wall < ctx.fit.thinnest_wall:
        raise ValueError(f"walls under {ctx.fit.thinnest_wall:g} mm do not print as two lines")
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    tray = Box(p.length, p.width, p.height, align=up)
    cell = (p.inside - (p.cells - 1) * p.wall) / p.cells
    if cell < p.wall:
        raise ValueError(f"{p.cells} compartments in {p.length:g} mm are narrower than a wall")
    for i in range(p.cells):
        x = -p.inside / 2 + cell / 2 + i * (cell + p.wall)
        tray -= Pos(x, 0, p.wall) * Box(cell, p.inner_width, p.height, align=up)
    return {"tray": tray}
