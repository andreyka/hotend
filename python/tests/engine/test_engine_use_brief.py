"""What a product is for (`USE`, hotend_engine.use_brief): read strictly before the script
runs, held against what the build used, and returned as `use_brief` with the entry of the
build's material family and each need as far as a check reads it (grips from a hold
requirement's row, removable from the pocket's row; the others not checked). A script without
`USE` builds as it did; one whose needs contradict its pockets is a model error.

Invented shapes, the invented sample_phone and the cable_slot and device_case recipes only."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

import pytest
from conftest import ASKED_CHECKS, build_request, prepare_job, run_all

import hotend_fit.recipes
from hotend_engine.checks import ALL_CHECK_IDS

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from reference_stand_in import stand_in_mesh, write_stl

RECIPES = Path(hotend_fit.recipes.__file__).parent

# A tray around the sample phone, the phone in a slide pocket, half its depth deep.
TRAY = '''from build123d import *

PARAMS = {}
# USE


def build(p, ctx):
    phone = ctx.component("sample_phone")
    pocket = phone.reference.pocket("slide", ctx=ctx, name="phone")
    width, height, depth = phone.size
    shell = Pos(0, 0, -2) * pocket.room(offset=pocket.offset + 2, top=2 + depth / 2)
    return {"tray": pocket.cut(shell, at=Pos(0, 0, 0))}
'''

# A figure (a reference file) held in a slide pocket and the phone in a loose one;
# USE says the part grips the figure, so the phone's loose pocket is no contradiction.
OTHER = '''from build123d import *

PARAMS = {}
USE = {"kind": "holder", "holds": "figure", "needs": ["grips"]}


def build(p, ctx):
    figure = ctx.references["figure"].pocket("slide", ctx=ctx, name="figure")
    phone = ctx.component("sample_phone").reference.pocket("loose", ctx=ctx, name="phone")
    a = figure.cut(Pos(0, 0, -2) * figure.room(offset=figure.offset + 2, top=4), at=Pos(0, 0, 0))
    b = phone.cut(Pos(200, 0, -2) * phone.room(offset=phone.offset + 2, top=4),
                  at=Pos(200, 0, 0))
    return {"a": a, "b": b}
'''

USE = {
    "kind": "case", "purpose": "keeps the phone safe in a bag", "holds": "sample_phone",
    "needs": ["grips", "removable", "moves", "carries", "heat"],
    "material": {"TPU": {"way": "stretch", "why": "soft: the shell stretches on"},
                 "PLA": {"way": "spring_cuts", "why": "stiff: the lip springs"}},
    "sources": ["r1", "r9"],
}
ALL_NEEDS = ["grips", "removable", "moves", "carries", "heat"]
MATERIALS = {"TPU": "tpu-95a", "PLA": "pla-basic", "PETG": "petg-hf"}


def tray(use: dict | None, pocket: str = "slide") -> str:
    script = TRAY.replace("# USE", f"USE = {json.dumps(use)}" if use is not None else "")
    return script.replace('pocket("slide"', f'pocket("{pocket}"')


def request(family: str, **overrides) -> dict:
    built = build_request(**overrides)
    built["context"]["material"] = {"id": MATERIALS[family], "family": family}
    return built


@pytest.fixture(scope="module")
def jobs(tmp_path_factory):
    root = tmp_path_factory.mktemp("use_brief")
    specs = {}
    for family in MATERIALS:
        job = prepare_job(root / family, request(family))
        (job / "model.py").write_text(tray(USE), encoding="utf-8")
        specs[family] = (job, False)
    job = prepare_job(root / "holds", request("PLA"))
    (job / "model.py").write_text(tray({**USE, "holds": "nothing_here"}), encoding="utf-8")
    specs["holds"] = (job, False)
    job = prepare_job(root / "cable_slot", request("PLA"))
    shutil.copy(RECIPES / "cable_slot.py", job / "model.py")
    specs["cable_slot"] = (job, False)
    # Grips and a loose pocket for `holds`; a loose pocket for another.
    job = prepare_job(root / "grips_loose", request("PLA"))
    (job / "model.py").write_text(tray(USE, pocket="loose"), encoding="utf-8")
    specs["grips_loose"] = (job, False)
    other = request("PLA")
    other["context"]["references"] = [{"name": "figure", "path": "figure.stl", "kind": "rigid"}]
    job = prepare_job(root / "other_loose", other)
    write_stl(job / "figure.stl", *stand_in_mesh())
    (job / "model.py").write_text(OTHER, encoding="utf-8")
    specs["other_loose"] = (job, False)
    # device_case in TPU with all five needs, and the tray with grips
    # but no holding fit, both with the contract checked.
    # The recipe's USE is the use contract; this build gives it the older form with needs.
    case = (RECIPES / "device_case.py").read_text(encoding="utf-8")
    start = case.index("USE = {")
    end = case.index("}}}", start) + 3
    old_use = {"kind": "case", "holds": "sample_phone", "needs": ALL_NEEDS,
               "material": {"TPU": {"way": "stretch", "why": "soft"},
                            "PLA": {"way": "spring_cuts", "why": "stiff"},
                            "PETG": {"way": "spring_cuts", "why": "stiff"}}}
    job = prepare_job(root / "case_tpu", request("TPU", checks=ASKED_CHECKS))
    (job / "model.py").write_text(case[:start] + "USE = " + json.dumps(old_use) + case[end:],
                                  "utf-8")
    specs["case_tpu"] = (job, False)
    job = prepare_job(root / "no_hold", request("PLA", checks=ASKED_CHECKS))
    (job / "model.py").write_text(tray({"kind": "case", "holds": "sample_phone",
                                        "needs": ["grips"]}), encoding="utf-8")
    specs["no_hold"] = (job, False)
    return run_all(specs)


def test_the_brief_comes_back_with_the_build_s_family(jobs):
    """The shape of the brief; TPU and PLA each take their own entry, PETG
    (no entry) has none. Without the contract checked grips is not checked; removable is read
    from the slide pocket's clear way out (on a guess); the rest are not checked. The phone
    sits in no holding fit, which the brief says next to the way it gives (`built`)."""
    states = {"removable": ("met_on_guess", "pocket:phone")}
    for family, way, why in (("TPU", "stretch", "soft: the shell stretches on"),
                             ("PLA", "spring_cuts", "stiff: the lip springs")):
        result = jobs[family].result
        assert result["status"] != "model_error", result.get("error")
        assert result["use_brief"] == {
            "kind": "case", "purpose": "keeps the phone safe in a bag", "purpose_cut": False,
            "holds": "sample_phone",
            "needs": [{"need": need, "state": states.get(need, ("not_checked", None))[0],
                       "by": states.get(need, ("not_checked", None))[1]}
                      for need in USE["needs"]],
            "family": family, "material": {"way": way, "why": why, "why_cut": False},
            "families": ["TPU", "PLA"], "sources": ["r1", "r9"], "built": "none",
            "frame_fastening": None, "characteristics": [], "caveats": [],
        }
    petg = jobs["PETG"].result["use_brief"]
    assert petg["family"] == "PETG" and petg["material"] is None
    assert petg["families"] == ["TPU", "PLA"]
    # The brief is data: it adds no check row of its own.
    for family in MATERIALS:
        assert {check["id"] for check in jobs[family].result["checks"]} <= set(ALL_CHECK_IDS)


def test_holds_names_what_the_build_used(jobs):
    """`holds` naming neither a reference nor a component of the build is a model
    error that says so, at the USE line."""
    result = jobs["holds"].result
    assert result["status"] == "model_error"
    assert result["error"]["type"] == "UseError"
    assert result["error"]["message"] == (
        "USE holds nothing_here, which is neither a reference nor a component the build used")
    assert result["error"]["line"] == 4
    assert "use_brief" not in result


def test_a_script_without_use_builds_as_before(jobs):
    """An old recipe without USE builds ok, with no brief and no row about it: its
    warnings are the one it always had (the loose gap no card proves)."""
    result = jobs["cable_slot"].result
    assert result["status"] == "ok", result.get("error")
    assert "use_brief" not in result
    warns = [(c["id"], c["data"].get("kind", "")) for c in result["checks"]
             if c["status"] == "warn"]
    assert warns == [("fit_pairs", "unverified")]
    assert not [c for c in result["checks"] if "USE" in c["message"]]


def test_10_grips_with_a_loose_pocket_for_the_held_thing_is_a_model_error(jobs):
    """USE says the part grips the phone, and the phone's pocket is
    loose: a contradiction within the script, refused for this version only. A loose pocket
    for a thing USE does not hold is no contradiction."""
    result = jobs["grips_loose"].result
    assert result["status"] == "model_error"
    assert result["error"]["type"] == "UseError"
    assert result["error"]["message"] == (
        "a holding fit never resolves to the loose class: USE says grips, so pocket phone for "
        'sample_phone needs fit "hold", not loose')
    assert result["error"]["line"] == 4
    other = jobs["other_loose"].result
    assert other["status"] != "model_error", other.get("error")
    assert other["use_brief"]["holds"] == "figure"


def test_11_needs_are_shown_as_far_as_a_check_reads_them(jobs):
    """device_case in TPU with all five needs: grips met on a guess by
    its hold requirement, removable met on a guess by the stretch of its lip, the others not
    checked. A script with grips and no holding fit says there is no check for it."""
    result = jobs["case_tpu"].result
    assert result["status"] != "model_error", result.get("error")
    brief = result["use_brief"]
    assert brief["needs"] == [
        {"need": "grips", "state": "met_on_guess", "by": "contract:grip"},
        {"need": "removable", "state": "met_on_guess", "by": "pocket:phone/stretch"},
        {"need": "moves", "state": "not_checked", "by": None},
        {"need": "carries", "state": "not_checked", "by": None},
        {"need": "heat", "state": "not_checked", "by": None},
    ]
    assert brief["built"] == "stretch" and brief["material"]["way"] == "stretch"
    none = jobs["no_hold"].result
    assert none["status"] != "model_error", none.get("error")
    assert none["use_brief"]["needs"] == [{"need": "grips", "state": "no_check", "by": None}]
    for job in ("case_tpu", "no_hold"):
        assert "met" not in {need["state"] for need in jobs[job].result["use_brief"]["needs"]}
