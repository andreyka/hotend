"""The enclosure's split claims on built shapes: an open tray and a sealed one-piece box with
the asked-for inner space prove neither the way in, the mounting nor the lid; a box with a
snap lid around a declared board proves the way in and the lid by their own checks, and the
mounting stays for a test piece. Invented shapes and round numbers only."""

from __future__ import annotations

import json

import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

HEAD = '''from build123d import *

from hotend_fit import cards

PARAMS = {
    "bw": {"default": 60, "provenance": "measured", "label": "Board width"},
    "bh": {"default": 40, "provenance": "measured", "label": "Board depth"},
    "bt": {"default": 10, "provenance": "measured", "label": "Board height"},
}
CONTRACT = %s
USE = %s
'''

# An open tray: room for the board, shown by a bare cavity, and nothing else.
TRAY = HEAD + '''

def build(p, ctx):
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    tray = Box(70, 50, 20, align=up) - Pos(0, 0, 2) * Box(66, 46, 20, align=up)
    return {"tray": tray}
'''
TRAY_CONTRACT = {"name": "tray", "parts": ["tray"], "requirements": [
    {"id": "space", "kind": "cavity_min", "part": "tray", "size": [60, 40, 10],
     "provenance": "measured"}]}
TRAY_USE = {"kind": "enclosure", "characteristics": [
    {"id": "board_room", "what": "Room for the board", "feature": "inside",
     "proof": {"requirement": "space"}},
    # A bare cavity offered for the way in, the mounting and the lid: the card takes none.
    {"id": "board_goes_in", "what": "The board goes in", "feature": "open top",
     "proof": {"requirement": "space"}},
    {"id": "mounts_align", "what": "Mounts line up", "feature": "floor",
     "proof": {"requirement": "space"}},
    {"id": "lid_closes", "what": "Lid closes", "feature": "rim",
     "proof": {"requirement": "space"}}]}

# A sealed one-piece box around a declared board: no way in at all.
SEALED = HEAD + '''

def build(p, ctx):
    board = ctx.thing("board", width="bw", height="bh", depth="bt")
    pocket = board.reference.pocket("slide", ctx=ctx, name="board")
    shell = Pos(0, 0, -2) * pocket.room(offset=pocket.offset + 2, top=2 + 2)
    box = pocket.cut(shell, at=Pos(0, 0, 0))
    # Closed over the top in the same piece: the board is inside for good.
    cap = Pos(0, 0, p.bt + 1) * Box(80, 60, 6, align=(Align.CENTER, Align.CENTER, Align.MIN))
    return {"box": box + cap}
'''
SEALED_CONTRACT = {"name": "sealed", "parts": ["box"], "requirements": [
    {"id": "board_space", "kind": "reference_fit", "reference": "board", "fit_class": "slide",
     "provenance": "measured", "params": ["bw", "bh", "bt"]}]}
SEALED_USE = {"kind": "enclosure", "characteristics": [
    {"id": "board_room", "what": "Room for the board", "feature": "inside",
     "proof": {"requirement": "board_space", "aspect": "room"}},
    {"id": "board_goes_in", "what": "The board goes in", "feature": "walls",
     "proof": {"requirement": "board_space", "aspect": "insertion"}}]}

# The same board in a box whose lid snaps on and comes off first.
TWO_PART = HEAD + '''

def build(p, ctx):
    board = ctx.thing("board", width="bw", height="bh", depth="bt")
    pocket = board.reference.pocket("slide", ctx=ctx, name="board", removable="lid")
    up = (Align.CENTER, Align.CENTER, Align.MIN)
    box = Box(70, 50, 16, align=up) - Pos(0, 0, 2) * Box(66, 46, 16, align=up)
    lid = Pos(0, 0, 16) * Box(70, 50, 2, align=up)
    snap = cards.snap_lid(opening=(66, 46), wall=2, ctx=ctx)
    rim = Pos(0, 0, 16)
    box = pocket.cut(snap.apply_a(box, at=rim), at=Pos(0, 0, 2))
    return {"box": box, "lid": snap.apply_b(lid, at=rim)}
'''
TWO_PART_CONTRACT = {"name": "enclosure", "parts": ["box", "lid"], "requirements": [
    {"id": "board_space", "kind": "reference_fit", "reference": "board", "fit_class": "slide",
     "provenance": "measured", "params": ["bw", "bh", "bt"]},
    {"id": "lid_snaps", "kind": "fit", "card": "snap_lid", "between": ["box", "lid"],
     "fit_class": "snap", "provenance": "calibrated"}]}
TWO_PART_USE = {"kind": "enclosure", "characteristics": [
    {"id": "board_room", "what": "Room for the board", "feature": "inside",
     "proof": {"requirement": "board_space", "aspect": "room"}},
    {"id": "board_goes_in", "what": "The board goes in", "feature": "lid off",
     "proof": {"requirement": "board_space", "aspect": "insertion"}},
    {"id": "lid_closes", "what": "Lid closes", "feature": "snap rails",
     "proof": {"requirement": "lid_snaps", "aspect": "lid"}}]}

PROVEN = ("checked", "on_guess")


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("enclosure_claims")
    specs = {}
    for name, script, contract, use in (
        ("tray", TRAY, TRAY_CONTRACT, TRAY_USE),
        ("sealed", SEALED, SEALED_CONTRACT, SEALED_USE),
        ("two_part", TWO_PART, TWO_PART_CONTRACT, TWO_PART_USE),
    ):
        job = prepare_job(root / name, build_request(checks={**ASKED_CHECKS}))
        (job / "model.py").write_text(script % (json.dumps(contract), json.dumps(use)),
                                      encoding="utf-8")
        specs[name] = (job, False)
    return run_all(specs)


def rows(result, status: str = "ok") -> dict:
    assert result["status"] == status, result.get("error")
    return {row["id"]: row for row in result["use_brief"]["characteristics"]}


def test_an_open_tray_proves_room_and_nothing_more(jobs):
    found = rows(jobs["tray"].result)
    assert found["board_room"]["state"] in PROVEN
    for claim in ("board_goes_in", "mounts_align", "lid_closes"):
        assert found[claim]["state"] == "not_declared", (claim, found[claim])


def test_a_sealed_box_has_no_way_in(jobs):
    # Built, and its trapped board is an error of the reference check.
    found = rows(jobs["sealed"].result, "check_error")
    assert found["board_goes_in"]["state"] == "not_met", found["board_goes_in"]
    for claim in ("mounts_align", "lid_closes"):
        assert found[claim]["state"] not in PROVEN, claim


def test_a_box_with_a_snap_lid_proves_the_way_in_and_the_lid(jobs):
    found = rows(jobs["two_part"].result)
    assert found["board_room"]["state"] in PROVEN, found["board_room"]
    assert found["board_goes_in"]["state"] in PROVEN, found["board_goes_in"]
    assert found["lid_closes"]["state"] in PROVEN, found["lid_closes"]
    # The holes of the board are no part of any check yet: a test piece or a measurement.
    assert found["mounts_align"]["state"] == "not_declared"
    assert "a test piece or a measurement" in found["mounts_align"]["next"]
