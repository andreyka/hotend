"""Box with a screwed lid: four corner posts take M3 self-tapping screws through the lid
(screw_boss card); the CONTRACT states the screwed fit. Posts sink half a wall in.
Tags: box, screwed lid, screw posts, contract
"""

from build123d import *

from hotend_fit import cards

PARAMS = {
    "width": {"default": 70.0, "min": 40.0, "max": 200.0, "unit": "mm", "provenance": "style"},
    "depth": {"default": 50.0, "min": 30.0, "max": 150.0, "unit": "mm", "provenance": "style"},
    "height": {"default": 25.0, "min": 12.0, "max": 99.0, "unit": "mm", "provenance": "style"},
}
CONTRACT = {"protocol": 0, "name": "Screwed box", "parts": ["box", "lid"], "requirements": [
    {"id": "screwed", "kind": "fit", "card": "screw_boss", "between": ["box", "lid"],
     "fit_class": "thread_tap", "provenance": "standard"}]}
WALL = 2.0


def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    outer = (p.width + 2 * WALL, p.depth + 2 * WALL)
    box = Box(*outer, p.height, align=up) - Pos(0, 0, WALL) * Box(
        p.width, p.depth, p.height, align=up)
    lid = Pos(0, 0, p.height) * Box(*outer, 2.4, align=up)
    for sx, sy in ((1, 1), (1, -1), (-1, 1), (-1, -1)):
        post = cards.screw_boss("M3", height=p.height - WALL, plate=2.4, ctx=ctx)
        inset = post.boss_diameter / 2 - WALL / 2
        at = Pos(sx * (p.width / 2 - inset), sy * (p.depth / 2 - inset), p.height)
        box, lid = post.apply_a(box, at=at), post.apply_b(lid, at=at)
    return {"box": box, "lid": lid}
