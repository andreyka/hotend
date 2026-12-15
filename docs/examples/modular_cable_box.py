"""Editable example for Hotend. All dimensions are in mm.
Try a lid replacement with preserve_parts=["box"]. The snap and screw
each keep both mating halves in the same frame.
"""

from build123d import *
from hotend_fit import cards

PARAMS = {
    # Inside sizes. From about 253 mm the box no longer fits the X2D's main nozzle; 200 mm
    # also keeps it inside the auxiliary nozzle's reach.
    "width": {"default": 120.0, "min": 60.0, "max": 200.0, "unit": "mm",
              "label": "Inside width", "provenance": "guessed"},
    # Under about 7.5 mm the lid's rails no longer fit the opening. The screw boss stands in
    # a post outside one end wall, so the whole width x depth inside is free.
    "depth": {"default": 60.0, "min": 30.0, "max": 80.0, "unit": "mm",
              "label": "Inside depth", "provenance": "guessed"},
    # Under 20 mm the cable slot cuts away the wall the lid's locating rails bear on.
    "height": {"default": 40.0, "min": 26.0, "max": 80.0, "unit": "mm",
               "label": "Height", "provenance": "style"},
    # At 1.2 mm and below the wall behind the snap groove is thinner than the 0.8 mm minimum
    # (at 1.2 mm only for the tightest printer the calibration allows).
    "wall": {"default": 2.0, "min": 1.6, "max": 3.0, "unit": "mm",
             "label": "Wall thickness", "provenance": "style"},
    "cable": {"default": 12.0, "unit": "mm", "label": "Cable slot", "provenance": "guessed"},
}

CONTRACT = {
    "protocol": 0,
    "name": "Desk cable box",
    "parts": ["box", "lid"],
    "requirements": [
        {"id": "holds_power_strip", "kind": "cavity_min", "part": "box",
         "size": [120.0, 60.0, 36.0], "provenance": "guessed",
         "params": ["width", "depth", "height"]},
        # A straight passage through both side walls, including at max box width.
        # Specify the wanted path independently of the cutter.
        {"id": "cables_pass", "kind": "keepout_box", "part": "box",
         "center": [0.0, 0.0, 10.0], "size": [220.0, 12.0, 12.0],
         "provenance": "guessed", "params": ["cable"]},
        {"id": "lid_snaps", "kind": "fit", "card": "snap_lid", "between": ["box", "lid"],
         "fit_class": "snap", "provenance": "guessed"},
        {"id": "lid_screwed", "kind": "fit", "card": "screw_boss", "between": ["box", "lid"],
         "fit_class": "thread_tap", "provenance": "standard"},
        {"id": "walls_print", "kind": "wall_min", "part": "box", "value": 0.8,
         "provenance": "style", "params": ["wall"]},
    ],
}

# What the box is for, and what in the model proves each part of it.
USE = {"kind": "other", "purpose": "hides a power strip on a desk, its cables passing out",
       "characteristics": [
    {"id": "holds_strip", "what": "The power strip fits inside", "feature": "box",
     "proof": {"requirement": "holds_power_strip"}},
    {"id": "cables_pass", "what": "The cables pass through the slot", "feature": "cable slot",
     "proof": {"requirement": "cables_pass"}},
    {"id": "lid_stays", "what": "The lid snaps on and stays", "feature": "snap lid",
     "proof": {"requirement": "lid_snaps"}},
    {"id": "lid_locks", "what": "One screw locks the lid", "feature": "screw boss",
     "proof": {"requirement": "lid_screwed"}}]}

FLOOR = 2.0
LID = 2.4
CORNER = 3.0
# The screw post stands on the outside of one end wall, near a corner: its centre is this far
# beyond the inside along X, so the boss (6.6 mm across for an M3) stays clear of the inside,
# and this far in from the inside corner along Y, so the post stays within the box's depth.
# The post is POST_SKIN wider than the boss all round.
POST_OUT = 3.5
POST_IN = 3.0
POST_SKIN = 1.2


def make_body(p, outer, post, radius, bottom):
    shell = Box(*outer, p.height, align=bottom)
    shell = fillet(shell.edges().filter_by(Axis.Z), radius=CORNER)
    shell += Pos(*post, 0) * Cylinder(radius, p.height, align=bottom)
    return shell - Pos(0, 0, FLOOR) * Box(p.width, p.depth, p.height, align=bottom)


def cut_cable_exit(p, box, outer, bottom):
    cutter = Box(outer[0] + 2.0, p.cable, p.cable, align=bottom)
    return box - Pos(0, 0, FLOOR + 2.0) * cutter


def make_lid(p, outer, post, radius, bottom):
    lid = Pos(0, 0, p.height) * Box(*outer, LID, align=bottom)
    lid = fillet(lid.edges().filter_by(Axis.Z), radius=CORNER)
    lid += Pos(*post, p.height) * Cylinder(radius, LID, align=bottom)
    return lid


def join_pair(box, lid, card, frame):
    return card.apply_pair(box, lid, at=frame)


def build(p, ctx):
    bottom = (Align.CENTER, Align.CENTER, Align.MIN)
    outer = (p.width + 2 * p.wall, p.depth + 2 * p.wall)
    snap = cards.snap_lid(opening=(p.width, p.depth), wall=p.wall, ctx=ctx)
    screw = cards.screw_boss("M3", "self_tap", height=p.height - FLOOR, plate=LID, ctx=ctx)
    post = (p.width / 2 + POST_OUT, p.depth / 2 - POST_IN)
    radius = screw.boss_diameter / 2 + POST_SKIN
    box = make_body(p, outer, post, radius, bottom)
    box = cut_cable_exit(p, box, outer, bottom)
    lid = make_lid(p, outer, post, radius, bottom)
    box, lid = join_pair(box, lid, snap, Pos(0, 0, p.height))
    box, lid = join_pair(box, lid, screw, Pos(*post, p.height))
    return {"box": box, "lid": lid}
