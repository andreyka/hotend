"""The use contract through the engine: a tray around a thing declared from sizes of PARAMS,
its characteristics read from the check rows of the same build, a version that leaves a tie
open refused, and a write by the assistant without the use contract refused while every
other build of the same script goes on. Invented shapes and numbers only."""

from __future__ import annotations

import json

import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

TRAY = '''from build123d import *

PARAMS = {
    "bw": {"default": 60, "provenance": "measured", "label": "Block width"},
    "bh": {"default": 30, "provenance": "guessed", "label": "Block height"},
    "bd": {"default": 8, "provenance": "measured", "label": "Block depth"},
    "br": {"default": 3, "provenance": "measured", "label": "Block corner"},
}
CONTRACT = {"name": "tray", "parts": ["tray"], "requirements": [
    {"id": "seat", "kind": "reference_fit", "reference": "block", "fit_class": "slide",
     "provenance": "measured", "params": ["bw", "bh"]}]}
USE = %s


def build(p, ctx):
    block = ctx.thing("block", width="bw", height="bh", depth="bd", corner_radius="br")
    pocket = block.reference.pocket("slide", ctx=ctx, name="block")
    shell = Pos(0, 0, -2) * pocket.room(offset=pocket.offset + 2, top=2 + 4)
    return {"tray": pocket.cut(shell, at=Pos(0, 0, 0))}
'''

USE = {"kind": "holder", "purpose": "keeps the block on the desk", "holds": "block",
       "characteristics": [
           {"id": "room_all_round", "what": "The block sits with room all round",
            "feature": "pocket", "part": "tray",
            "proof": {"requirement": "seat", "aspect": "room"}},
           {"id": "lifts_out", "what": "The block lifts out", "feature": "open top",
            "proof": {"requirement": "seat", "aspect": "way_out"}},
           {"id": "sized", "what": "The pocket is cut to the real block",
            "feature": "pocket", "proof": {"measure": "bh"}},
           {"id": "drop", "what": "Takes a knock", "feature": "walls",
            "proof": {"cannot_check": "nothing in Hotend tests a knock"}}],
       "caveats": [{"id": "dust", "what": "Dust gathers in the pocket",
                    "accepted": "it is wiped clean"}]}


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("use_contract")
    specs = {}
    for name, use, checks in (
        ("tray", USE, {**ASKED_CHECKS}),
        ("written", USE, {**ASKED_CHECKS, "require_use": True}),
        ("old_written", {"kind": "holder", "holds": "block", "needs": ["removable"]},
         {**ASKED_CHECKS, "require_use": True}),
        ("old_rebuilt", {"kind": "holder", "holds": "block", "needs": ["removable"]},
         {**ASKED_CHECKS}),
        ("open_tie", {**USE, "characteristics": [
            {**USE["characteristics"][0], "proof": {"requirement": "nope"}}]},
         {**ASKED_CHECKS}),
    ):
        job = prepare_job(root / name, build_request(checks=checks))
        (job / "model.py").write_text(TRAY % json.dumps(use), encoding="utf-8")
        specs[name] = (job, False)
    return run_all(specs)


def test_the_characteristics_are_read_from_the_rows_of_the_same_build(jobs):
    result = jobs["tray"].result
    assert result["status"] == "ok", result.get("error")
    brief = result["use_brief"]
    rows = {row["id"]: row for row in brief["characteristics"]}
    assert list(rows) == ["room_all_round", "lifts_out", "sized", "drop"]
    # Room and way out rest on a guessed size (bh), so neither is plainly checked.
    assert rows["room_all_round"]["state"] == "on_guess"
    assert rows["room_all_round"]["by"] == "contract:seat/room"
    assert rows["room_all_round"]["next"] == "measure Block height"
    assert rows["lifts_out"]["state"] == "on_guess"
    assert rows["sized"]["state"] == "to_measure" and rows["sized"]["next"] == (
        "measure Block height")
    assert rows["drop"]["state"] == "cannot_check" and rows["drop"]["proof"] == {
        "kind": "cannot_check", "ref": None, "aspect": None}
    assert brief["caveats"] == [{"id": "dust", "what": "Dust gathers in the pocket",
                                 "what_cut": False, "answer": "accepted", "ref": None,
                                 "why": "it is wiped clean", "why_cut": False}]
    assert brief["needs"] == []
    # The declared thing was rebuilt in the check: its pocket has rows of its own.
    pockets = [c for c in result["checks"] if c["id"] == "reference_fit"
               and c["data"].get("kind") == "pocket"]
    assert pockets and pockets[0]["data"]["reference"] == "block"
    # It warns on the guessed height and the assumed fit calibration, and never fails.
    assert pockets[0]["status"] == "warn", pockets[0]["message"]
    assert "the size of 'block' is guessed" in pockets[0]["message"]
    # The thing is reported like a component, its guessed height asked about through PARAMS.
    assert [c["id"] for c in result["components"]] == ["block"]


def test_a_write_by_the_assistant_takes_the_use_contract_and_refuses_needs_alone(jobs):
    assert jobs["written"].result["status"] == "ok", jobs["written"].result.get("error")
    refused = jobs["old_written"].result
    assert refused["status"] == "model_error"
    assert refused["error"]["type"] == "UseError"
    assert refused["error"]["message"].startswith("Declare USE with at least one characteristic")
    # The same script rebuilt (not written by the assistant) builds as before.
    rebuilt = jobs["old_rebuilt"].result
    assert rebuilt["status"] == "ok", rebuilt.get("error")
    assert rebuilt["use_brief"]["characteristics"] == []


def test_a_tie_left_open_refuses_the_version_on_every_build(jobs):
    result = jobs["open_tie"].result
    assert result["status"] == "model_error"
    assert result["error"]["message"] == (
        "USE characteristic room_all_round: proof requirement nope is not a requirement of "
        "CONTRACT")


def test_the_docs_op_finds_the_use_contract_and_declared_things():
    from hotend_engine.docs import build_index, search
    from hotend_fit import capabilities

    entries, _ = build_index()
    wanted = {
        "use contract": "hotend_fit.capabilities.use_contract",
        "declare a thing from parameters": "hotend_fit.capabilities.declared_things",
        "declared thing of a device not installed": "hotend_fit.capabilities.declared_things",
    }
    for query, name in wanted.items():
        found = search(entries, query, 5)
        assert name in [entry["name"] for entry in found], query
    assert capabilities.use_contract()["aspects"] == {
        "reference_fit": ["hold", "way_out", "keep_outs", "room"]}
    assert capabilities.declared_things()["max_mm"] == 600.0
