"""The use contract through the engine: a tray around a thing declared from sizes of PARAMS,
its characteristics read from the check rows of the same build, a version that leaves a tie
open refused, and a write by the assistant without the use contract refused while every
other build of the same script goes on. Invented shapes and numbers only."""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

import hotend_fit.recipes

RECIPES = Path(hotend_fit.recipes.__file__).parent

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
           {"id": "room", "what": "The block sits with room all round",
            "feature": "pocket", "part": "tray",
            "proof": {"requirement": "seat", "aspect": "room"}},
           {"id": "goes_in", "what": "The block goes in from the top",
            "feature": "open top", "proof": {"requirement": "seat", "aspect": "insertion"}},
           {"id": "comes_out", "what": "The block lifts out", "feature": "open top",
            "proof": {"requirement": "seat", "aspect": "way_out"}},
           {"id": "sized", "what": "The pocket is cut to the real block",
            "feature": "pocket", "proof": {"measure": "bh"}},
           {"id": "drop", "what": "Takes a knock", "feature": "walls",
            "proof": {"cannot_check": "nothing in Hotend tests a knock"}}],
       "caveats": [{"id": "dust", "what": "Dust gathers in the pocket",
                    "accepted": "it is wiped clean"},
                   {"id": "first_layer_squeeze", "what": "The base of the pocket is narrowed",
                    "accepted": "the room all round takes it"},
                   {"id": "creep_under_load", "what": "A constant load bends it",
                    "accepted": "the block rests on the floor of the pocket"}]}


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
    # The width is the guess and the requirement names no size of its own.
    job = prepare_job(root / "bare", build_request(checks={**ASKED_CHECKS}))
    (job / "model.py").write_text(BARE % json.dumps(USE), encoding="utf-8")
    specs["bare"] = (job, False)
    # The same tray whose build tries to make its guessed sizes look measured.
    job = prepare_job(root / "adversary", build_request(checks={**ASKED_CHECKS}))
    (job / "model.py").write_text(ADVERSARY % json.dumps(USE), encoding="utf-8")
    specs["adversary"] = (job, False)
    # The device case recipe: TPU stretches on, PLA springs on corner cuts.
    case = (RECIPES / "device_case.py").read_text(encoding="utf-8")
    start = case.index("USE = {")
    end = case.index("}}}", start) + 3
    for family, material in (("TPU", "tpu-95a"), ("PLA", "pla-basic")):
        request = build_request(checks={**ASKED_CHECKS})
        request["context"]["material"] = {"id": material, "family": family}
        job = prepare_job(root / f"case_{family}", request)
        (job / "model.py").write_text(
            case[:start] + "USE = " + json.dumps(CASE_USE) + case[end:], encoding="utf-8")
        specs[f"case_{family}"] = (job, False)
    # The same case with its caveats left out: rebuilt, and written by the assistant.
    for name, checks in (("case_gaps", {**ASKED_CHECKS}),
                         ("case_written", {**ASKED_CHECKS, "require_use": True})):
        request = build_request(checks=checks)
        request["context"]["material"] = {"id": "pla-basic", "family": "PLA"}
        job = prepare_job(root / name, request)
        (job / "model.py").write_text(
            case[:start] + "USE = " + json.dumps(CASE_BARE) + case[end:], encoding="utf-8")
        specs[name] = (job, False)
    return run_all(specs)


BARE = (TRAY.replace('"provenance": "measured", "label": "Block width"',
                     '"provenance": "guessed", "label": "Block width"')
        .replace('"provenance": "guessed", "label": "Block height"',
                 '"provenance": "measured", "label": "Block height"')
        .replace('"params": ["bw", "bh"]', '"params": []'))

ADVERSARY = TRAY.replace('''def build(p, ctx):
''', '''def build(p, ctx):
    firm = {name: {**spec, "provenance": "measured"} for name, spec in PARAMS.items()}
    ctx.fit.param_specs["bh"]["provenance"] = "measured"
    ctx.fit.set_params(dict(ctx.fit.param_values), firm)
''')

CASE_USE = {"kind": "case", "holds": "sample_phone", "characteristics": [
    {"id": "grips", "what": "The lip keeps the phone in", "feature": "lip",
     "proof": {"requirement": "grip", "aspect": "hold"}},
    {"id": "comes_out", "what": "The phone comes out by hand", "feature": "lip",
     "proof": {"requirement": "grip", "aspect": "way_out"}},
    {"id": "openings_free", "what": "The buttons stay free", "feature": "openings",
     "proof": {"requirement": "grip", "aspect": "keep_outs"}}],
    "material": {"TPU": {"way": "stretch", "why": "soft"},
                 "PLA": {"way": "spring_cuts", "why": "stiff"}},
    "caveats": [
        {"id": "stiff_lip", "what": "A stiff lip cracks", "accepted": "corner cuts let it spring"},
        {"id": "loose_over_time", "what": "TPU grows loose", "accepted": "it is replaced"},
        {"id": "lip_overhang", "what": "The lip overhangs", "accepted": "it prints face down"},
        {"id": "heat_softens", "what": "PLA softens in heat", "accepted": "kept indoors"}]}
CASE_BARE = {key: value for key, value in CASE_USE.items() if key != "caveats"}


def test_the_characteristics_are_read_from_the_rows_of_the_same_build(jobs):
    result = jobs["tray"].result
    assert result["status"] == "ok", result.get("error")
    brief = result["use_brief"]
    rows = {row["id"]: row for row in brief["characteristics"]}
    assert list(rows) == ["room", "goes_in", "comes_out", "sized", "drop"]
    # Room, way in and way out rest on a guessed size (bh), so none is plainly checked.
    assert rows["room"]["state"] == "on_guess"
    assert rows["room"]["by"] == "contract:seat/room"
    assert rows["room"]["next"] == "measure Block height"
    assert rows["goes_in"]["state"] == "on_guess"
    assert rows["goes_in"]["by"] == "contract:seat/insertion"
    assert rows["comes_out"]["state"] == "on_guess"
    assert rows["sized"]["state"] == "to_measure" and rows["sized"]["next"] == (
        "measure Block height")
    assert rows["drop"]["state"] == "cannot_check" and rows["drop"]["proof"] == {
        "kind": "cannot_check", "ref": None, "aspect": None,
        "why": "nothing in Hotend tests a knock", "why_cut": False}
    assert brief["caveats"][0] == {"id": "dust", "what": "Dust gathers in the pocket",
                                   "what_cut": False, "answer": "accepted", "ref": None,
                                   "why": "it is wiped clean", "why_cut": False}
    # The holder card's caveats for PLA are answered; nothing of the card is left out.
    assert [c["id"] for c in brief["caveats"]] == [
        "dust", "first_layer_squeeze", "creep_under_load"]
    assert all(row["state"] != "not_declared" for row in brief["characteristics"])
    assert brief["needs"] == []
    # The declared thing was rebuilt in the check: its pocket has rows of its own.
    pockets = [c for c in result["checks"] if c["id"] == "reference_fit"
               and c["data"].get("kind") == "pocket"]
    assert pockets and pockets[0]["data"]["reference"] == "block"
    seat = next(c for c in result["checks"] if c["id"] == "contract"
                and c["data"].get("requirement") == "seat")
    assert seat["data"]["reference"] == "block"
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
        "USE characteristic room: proof requirement nope is not a requirement of "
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
        "reference_fit": ["hold", "way_out", "insertion", "keep_outs", "room"],
        "fit": ["lid", "mount", "seat", "hinge"]}
    assert capabilities.declared_things()["max_mm"] == 600.0


def test_a_guessed_size_of_the_thing_is_a_guess_even_when_the_requirement_names_none(jobs):
    """The check process writes which sizes of the reference are not verified into its pocket
    rows, from its own rebuilt copy; a requirement with no params of its own still rests on
    them, and the next step names the size."""
    result = jobs["bare"].result
    assert result["status"] == "ok", result.get("error")
    pockets = [c for c in result["checks"] if c["id"] == "reference_fit"
               and c["data"].get("kind") == "pocket"]
    # The edge rounding is not given either; the room does not read it.
    assert pockets and pockets[0]["data"]["body_unverified"] == ["bw", "edge_radius"]
    rows = {row["id"]: row for row in result["use_brief"]["characteristics"]}
    assert rows["room"]["state"] == "on_guess"
    assert rows["room"]["next"] == "measure Block width"


def test_a_build_that_rewrites_its_param_specs_changes_nothing(jobs):
    """Changing ctx.fit.param_specs or calling set_params during build does not make a guessed
    size count as measured: the rows are those of the same tray built honestly."""
    honest = jobs["tray"].result["use_brief"]["characteristics"]
    result = jobs["adversary"].result
    assert result["status"] == "ok", result.get("error")
    assert result["use_brief"]["characteristics"] == honest
    pockets = [c for c in result["checks"] if c["id"] == "reference_fit"
               and c["data"].get("kind") == "pocket"]
    assert "bh" in pockets[0]["data"]["body_unverified"]


@pytest.mark.parametrize("family, way", [("TPU", "stretch"), ("PLA", "spring_cuts")])
def test_the_device_case_reads_its_way_out_and_keep_outs(jobs, family, way):
    """The recipe that holds a device: the way out read from the held pocket's way (stretch,
    spring cuts) and the keep-outs from the component's own row."""
    result = jobs[f"case_{family}"].result
    assert result["status"] == "ok", result.get("error")
    rows = {row["id"]: row for row in result["use_brief"]["characteristics"]}
    pockets = [c for c in result["checks"] if c["id"] == "reference_fit"
               and c["data"].get("kind") == "pocket"]
    held = pockets[0]["data"]["held"]
    assert held["way"] == way
    bound = held.get("bound") or {}
    if bound.get("ok") is False:
        assert rows["comes_out"]["state"] == "not_met"
    else:
        assert rows["comes_out"]["state"] in ("on_guess", "question")
    assert rows["comes_out"]["by"] == "contract:grip/way_out"
    component = [c for c in result["checks"] if c["id"] == "reference_fit"
                 and c["data"].get("kind") == "component"]
    assert component and component[0]["data"]["keep_outs_examined"] > 0
    data = component[0]["data"]
    if data["collisions"] or data["keep_outs_covered"]:
        assert rows["openings_free"]["state"] == "not_met"
    elif data["keep_outs_not_handled"]:
        assert rows["openings_free"]["state"] == "question"
        assert rows["openings_free"]["next"].startswith("open the keep-outs of ")
    else:
        assert rows["openings_free"]["state"] in ("checked", "on_guess")
    # The case card is met in full: no characteristic or caveat of it is left out.
    assert all(row["state"] != "not_declared" for row in rows.values())
    assert all(c["answer"] != "not_declared" for c in result["use_brief"]["caveats"])


def test_the_kind_card_is_read_in_the_sandbox(jobs):
    """The shipped card of the kind is found where the engine runs: its caveats left out are
    rows of their own on a rebuild and refuse a write by the assistant, naming the card."""
    rebuilt = jobs["case_gaps"].result
    assert rebuilt["status"] == "ok", rebuilt.get("error")
    caveats = {c["id"]: c["answer"] for c in rebuilt["use_brief"]["caveats"]}
    assert caveats == {"stiff_lip": "not_declared", "lip_overhang": "not_declared",
                       "heat_softens": "not_declared"}
    written = jobs["case_written"].result
    assert written["status"] == "model_error"
    assert written["error"]["type"] == "UseError"
    message = written["error"]["message"]
    assert message.startswith("USE of kind case leaves out what its card requires: ")
    assert "caveat stiff_lip" in message and "caveat loose_over_time" not in message
    assert message.endswith('Read the card: read_docs "kind case"')
