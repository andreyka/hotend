"""Tray with dividers: an open tray split into equal compartments by thin walls.

Walls must be at least the thinnest wall (`ctx.fit.thinnest_wall`: the material's, 0.8 mm
for PLA, guessed, or two nozzle widths); a compartment narrower than its walls is refused.
Tags: tray, dividers, compartments
"""

from build123d import *

PARAMS = {
    "length": {"default": 160.0, "min": 60.0, "max": 250.0, "unit": "mm", "provenance": "style"},
    "width": {"default": 80.0, "min": 30.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 25.0, "min": 8.0, "max": 80.0, "unit": "mm", "provenance": "style"},
    "wall": {"default": 1.6, "min": 1.2, "max": 3.0, "unit": "mm", "provenance": "style"},
    "cells": {"default": 4, "min": 1, "max": 8, "unit": "count", "provenance": "style"},
}


def build(p, ctx):
    if p.wall < ctx.fit.thinnest_wall:
        raise ValueError(f"walls under {ctx.fit.thinnest_wall:g} mm do not print as two lines")
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    tray = Box(p.length, p.width, p.height, align=up)
    inside = p.length - 2 * p.wall
    cell = (inside - (p.cells - 1) * p.wall) / p.cells
    if cell < p.wall:
        raise ValueError(f"{p.cells} compartments in {p.length:g} mm are narrower than a wall")
    for i in range(p.cells):
        x = -inside / 2 + cell / 2 + i * (cell + p.wall)
        tray -= Pos(x, 0, p.wall) * Box(cell, p.width - 2 * p.wall, p.height, align=up)
    return {"tray": tray}
