"""Drawer organiser: a grid of compartments sized to a drawer's inside (measure it), less a
loose gap per side from `ctx.fit.clearance` (no card: reported unverified), so it lifts out.
Tags: drawer organiser, drawer organizer, drawer insert, grid, compartments
"""

from build123d import *

PARAMS = {
    "length": {"default": 200.0, "min": 50.0, "max": 250.0, "unit": "mm",
               "provenance": "guessed", "label": "Drawer inside length (measure)"},
    "width": {"default": 120.0, "min": 50.0, "max": 250.0, "unit": "mm",
              "provenance": "guessed", "label": "Drawer inside width (measure)"},
    "height": {"default": 40.0, "min": 10.0, "max": 100.0, "unit": "mm", "provenance": "style"},
    "rows": {"default": 2, "min": 1, "max": 6, "unit": "count", "provenance": "style"},
    "cols": {"default": 3, "min": 1, "max": 8, "unit": "count", "provenance": "style"},
}
W = 1.6  # wall


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    sx, sy = (n - 2 * ctx.fit.clearance("loose", n, printed_hole=False).gap
              for n in (p.length, p.width))
    cx, cy = (sx - (p.cols + 1) * W) / p.cols, (sy - (p.rows + 1) * W) / p.rows
    body = Box(sx, sy, p.height, align=up)
    for i in range(p.cols):
        for j in range(p.rows):
            x, y = -sx / 2 + W + cx / 2 + i * (cx + W), -sy / 2 + W + cy / 2 + j * (cy + W)
            body -= Pos(x, y, W) * Box(cx, cy, p.height, align=up)
    return {"organiser": body}
