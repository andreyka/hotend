"""The recipes of `hotend_fit.recipes`.

Each one builds through the engine worker as the core runs it, inside the real
`hotend-sandbox` engine profile when the launcher is built (the plain worker otherwise), at
its defaults in PLA and in PETG (device_case in TPU too, its other branch), with the check options a print of the product asks for
(orientation as prepared, contract, undeclared joints): no check fails, the joints and fit
classes are the expected ones, the warnings are exactly the known ones, and a build stays
under the time limit. Two or three facts of each are measured on the solid built in this
process. The range sampler runs over every declared range of every recipe, and nothing
fails. `read_docs` answers a plain question, and a tag alone, with the recipe, code
included and not cut off.
"""

from __future__ import annotations

import ast
import json
import math
import shutil
import subprocess
import sys
import time
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from pathlib import Path

import pytest
from build123d import Vector
from fit_helpers import context

import hotend_fit.recipes
from hotend_engine import docs
from hotend_fit import cards, fit
from hotend_fit.recipes import list_recipes

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "agent"))

from agent_fake_core import sandbox_launcher
from result_contract import check_job_result

RECIPES = Path(hotend_fit.recipes.__file__).parent
WORKER = (sys.executable, "-I", "-m", "hotend_engine.worker")
# A recipe is short: one build of it, checks included, stays well under this (seconds).
BUILD_LIMIT_S = 60.0
# The gateway shows at most this much of one recipe entry (render.rs, docs_report; the
# index's MAX_RECIPE_DOC_CHARS): a recipe's USE answers its kind's card and does not fit the
# 1,500 of an API entry.
SHOWN_CHARS = 5400
# The checks a print of the product asks for (the engine tests' ASKED_CHECKS).
PRODUCT_CHECKS = {"enabled": True, "min_wall": 0.8, "verify_determinism": False,
                  "orientation": "prepared", "contract": True, "undeclared_joints": True}
FAMILIES = {"PLA": "pla-basic", "PETG": "petg-hf"}
# The material id of each family a recipe is built in; TPU only for device_case.
MATERIAL_IDS = {**FAMILIES, "TPU": "tpu-95a"}
# What a maker would ask, in plain words, and the recipe that must answer it.
QUESTIONS = {
    "box_snap_lid": "box with a snap lid",
    "box_screw_lid": "box with a screwed lid",
    "divider_tray": "tray with dividers",
    "drawer_organiser": "drawer organiser",
    "teardrop_hole": "teardrop hole",
    "keyhole_hanger": "keyhole",
    "label_recess": "label recess",
    "side_text": "text on a side face",
    "heat_set_insert": "insert",
    "magnet_pocket": "magnet pocket",
    "motion_gate": "motion",
    "split_two_parts": "split a part that is too big into two parts",
    "vented_wall": "ventilation slots in a wall",
    "cable_slot": "cable slot",
    "board_on_standoffs": "mount a circuit board on standoffs",
    "hinge_pin": "hinge",
    "snap_hook_closure": "snap hook latch",
    "port_opening": "usb port opening",
    "fillet_refused": "fillet fails",
    "wall_bracket": "shelf bracket for the wall",
    "knob_d_shaft": "knob for a d shaft",
    "device_stand": "phone stand",
    "spacer_washer": "spacer for a screw",
    "threaded_pair": "threaded pair",
    "bevel_pair": "right angle bevel gears",
    "spur_train": "spur gear train with an idler",
    "tube_clip": "clip for a tube",
    "device_case": "phone case that grips the phone",
}
# Words that are only in a recipe's Tags line: each finds its recipe first of every kind.
TAG_ONLY = {"pcb": "board_on_standoffs", "organizer": "drawer_organiser",
            "magnetic": "magnet_pocket"}
# Tag phrases that also name an API entry or another recipe: the recipes that carry the
# phrase, in order, are the first recipe hits (an API class named for it may come first).
TAG_PHRASES = {"wall mount": ["wall_bracket", "keyhole_hanger"],
               "press fit": ["magnet_pocket"], "pegs": ["split_two_parts"]}
# The joints a recipe makes: card, how many, and the fit classes of their pairs.
JOINTS = {
    "box_snap_lid": ("snap_lid", 1, {"slide", "snap", "snug", "loose"}),
    "box_screw_lid": ("screw_boss", 4, {"thread_tap", "thread_free"}),
    "heat_set_insert": ("screw_boss", 1, {"press", "loose", "thread_free"}),
    "board_on_standoffs": ("standoff", 4, {"thread_tap", "thread_free"}),
    "hinge_pin": ("peg_hole", 1, {"slide"}),
    "split_two_parts": ("peg_hole", 2, {"slide", "loose"}),
    "snap_hook_closure": ("snap_hook", 2, {"slide", "snap", "loose"}),
}
# The cards the single-half recipes use (no joint to count).
SINGLE = {"vented_wall": "vent_grid", "port_opening": "port_cutout", "device_case": "spring_lip"}
# The recipes that take a gap from ctx.fit.clearance without a card: fit_pairs says so.
UNVERIFIED = {"keyhole_hanger", "magnet_pocket", "cable_slot", "knob_d_shaft", "wall_bracket",
              "spacer_washer", "spur_train", "threaded_pair", "tube_clip", "drawer_organiser", "label_recess"}
# Builds beyond the defaults: the fillet recipe's default radius is refused on purpose, so
# its fallback runs; with a radius the rim takes, the first fillet does.
EXTRA = {"fillet_taken": ("fillet_refused", {"radius": 0.5}, "PLA"),
         "device_case-TPU": ("device_case", {}, "TPU")}


def run_recipe(root: Path, name: str, recipe: str, params: dict, family: str,
               nozzle: float = 0.4) -> tuple[dict, float]:
    job = root / name
    job.mkdir()
    shutil.copy(RECIPES / f"{recipe}.py", job / "model.py")
    request_context = context()
    request_context["material"] = {"id": MATERIAL_IDS[family], "family": family}
    for entry in request_context["printer"]["nozzles"]:
        entry["diameter"] = nozzle
    request = {
        "protocol": 0, "op": "build", "model_path": "model.py", "params": params,
        "context": request_context,
        "outputs": {"step": False, "brep": True, "mesh": True, "views": []},
        # The wall limit the core sets: 0.8 mm or two nozzle widths (profiles.rs wall_limit).
        "checks": {**PRODUCT_CHECKS, "min_wall": max(0.8, 2 * nozzle)},
        "limits": {"wall_seconds": BUILD_LIMIT_S, "max_triangles": 2_000_000},
    }
    if recipe in ("motion_gate", "threaded_pair", "device_stand"):
        request["checks"]["require_use"] = True
    (job / "request.json").write_text(json.dumps(request), encoding="utf-8")
    command, env = [*WORKER, str(job)], None
    launcher = sandbox_launcher()
    if launcher is not None:
        prefix = [str(launcher), "run", "--profile", "engine", "--job", str(job)]
        for path in (Path(sys.prefix), Path(sys.base_prefix), Path(__file__).resolve().parents[2]):
            prefix += ["--ro", str(path.resolve())]
        command, env = [*prefix, "--", *command], {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
    started = time.perf_counter()
    done = subprocess.run(command, capture_output=True, text=True, timeout=2 * BUILD_LIMIT_S,
                          cwd=root, check=False, env=env)
    elapsed = time.perf_counter() - started
    assert done.returncode == 0, done.stderr[-2000:]
    check_job_result(job)
    return json.loads((job / "result.json").read_text(encoding="utf-8")), elapsed


@pytest.fixture(scope="module")
def built(tmp_path_factory) -> dict[str, tuple[dict, float]]:
    root = tmp_path_factory.mktemp("recipes")
    jobs = {f"{name}-{family}": (name, {}, family)
            for name in list_recipes() for family in FAMILIES} | EXTRA
    started = time.perf_counter()
    with ThreadPoolExecutor(max_workers=4) as pool:
        done = dict(zip(jobs, pool.map(lambda item: run_recipe(root, item[0], *item[1]),
                                       jobs.items()), strict=True))
    print(f"\n{len(jobs)} recipe builds in {time.perf_counter() - started:.1f} s "
          f"({'hotend-sandbox' if sandbox_launcher() else 'plain worker'}, 4 at a time)")
    return done


# The recipes drawn with the cards and rules that size walls and webs by the thinnest wall
# (`hotend_fit.cards.rules.thinnest_wall`): vent_grid, port_cutout, snap_hook, spring_lip,
# and the two recipes that read `ctx.fit.thinnest_wall`.
THINNEST_WALL_RECIPES = ("vented_wall", "port_opening", "snap_hook_closure", "device_case",
                         "divider_tray", "teardrop_hole")


@pytest.fixture(scope="module")
def built_wide(tmp_path_factory) -> dict[str, tuple[dict, float]]:
    root = tmp_path_factory.mktemp("recipes-0.6")
    with ThreadPoolExecutor(max_workers=4) as pool:
        return dict(zip(THINNEST_WALL_RECIPES, pool.map(
            lambda name: run_recipe(root, name, name, {}, "PLA", nozzle=0.6),
            THINNEST_WALL_RECIPES), strict=True))


@pytest.mark.parametrize("name", THINNEST_WALL_RECIPES)
def test_with_a_0_6_mm_nozzle_the_cards_draw_walls_the_wall_check_passes(built_wide, name):
    """Under a 0.6 mm nozzle the core holds `min_wall` to 1.2 mm, two lines; the cards and
    recipes that size walls and webs by the thinnest wall draw them at least that thick at
    their defaults, so no wall check fails. (Other checks may: under 0.6 mm the guessed
    clearances grow, and device_case's default lip no longer reaches the phone.)"""
    result, _ = built_wide[name]
    assert result["error"] is None
    walls = [c for c in result["checks"] if c["id"] == "min_wall"]
    assert walls and all(c["data"]["min_wall"] == 1.2 for c in walls if c["status"] != "skipped")
    assert [(c["part"], c["message"][:200]) for c in walls if c["status"] == "fail"] == []


def warns(result: dict) -> list[tuple[str, str, str]]:
    return sorted((c["id"], c["data"].get("kind", ""), c["part"] or "")
                  for c in result["checks"] if c["status"] == "warn")


# --- the list -------------------------------------------------------------------------------


def test_there_are_twenty_to_thirty_recipes_and_the_listing_names_each():
    names = list_recipes()
    assert 20 <= len(names) <= 30
    assert sorted(QUESTIONS) == names
    listed = hotend_fit.recipes.list_recipes.__doc__
    import re

    named = re.findall(r"\b([a-z]+(?:_[a-z]+)+)\b", listed.split("<name>`:", 1)[1])
    assert named == names, listed
    assert {spec[0] for spec in JOINTS.values()} | set(SINGLE.values()) == set(cards.CARDS)


# --- built through the worker ---------------------------------------------------------------


@pytest.mark.parametrize("family", FAMILIES)
@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_the_recipe_builds_in_the_worker_and_no_check_fails(built, name, family):
    result, elapsed = built[f"{name}-{family}"]
    assert result["status"] == "ok", (result["error"], [
        (c["id"], c["part"], c["message"][:200]) for c in result["checks"]
        if c["status"] == "fail"])
    assert [c for c in result["checks"] if c["status"] == "fail"] == []
    assert result["timings"]["total_s"] < BUILD_LIMIT_S and elapsed < BUILD_LIMIT_S
    if name == "divider_tray":
        rules = [c for c in result["checks"] if c["id"] == "design_laws"]
        assert [c["data"]["law"] for c in rules] == ["open_length", "clear_width", "usable_depth"]
        assert all(c["status"] == "pass" and c["data"]["range"] == "holds" for c in rules)
    if name in {"bevel_pair", "spur_train"}:
        (travel,) = [c for c in result["checks"] if c["id"] == "motion"]
        data = travel["data"]
        assert travel["status"] == "pass" and not data["continuous"]
        assert data["poses_checked"] == (5 if name == "bevel_pair" else 7)
        assert sorted(r["teeth"] for r in data["profiles"].values()) == (
            [12, 16] if name == "bevel_pair" else [14, 22])
        assert min(data["links"][0]["locked_overlap_mm3"]) > 0.001
    if name == "motion_gate":
        (travel,) = [c for c in result["checks"] if c["id"] == "motion"]
        assert travel["status"] == "pass"
        assert travel["data"]["poses_checked"] == 17
        assert travel["data"]["continuous"] is False
    joints = [c for c in result["checks"] if c["id"] == "fit_pairs"
              and c["data"].get("kind") == "joint"]
    pairs = [c for c in result["checks"] if c["id"] == "fit_pairs"
             and c["data"].get("kind") == "pair"]
    card, count, classes = JOINTS.get(name, (None, 0, set()))
    assert len(joints) == count and all(c["status"] == "pass" for c in joints)
    assert {c["data"]["card"] for c in joints} == ({card} if card else set())
    assert {c["data"]["fit_class"] for c in pairs} == classes
    assert all(c["status"] == "pass" for c in pairs)
    contract = [c for c in result["checks"] if c["id"] == "contract"
                and c["status"] != "skipped"]
    if name == "device_case":
        # A hold rests on a guessed margin: never a plain pass, never a fail on a guess.
        # Its heat limit indoors is met for PLA and PETG, and not checkable for TPU.
        grip = [c for c in contract if c["data"]["requirement"] == "grip"]
        heat = [c for c in contract if c["data"]["requirement"] == "heat"]
        assert [c["status"] for c in grip] == ["warn"]
        assert "It rests on a guess: The 0.3 mm the lip must reach" in grip[0]["message"]
        assert [c["status"] for c in heat] == ([] if family == "TPU" else ["pass"])
        assert len(contract) == len(grip) + len(heat)
    elif name == "device_stand":
        slot = pocket_row(result)["data"]
        assert slot["reference"] == "device" and slot["fit_class"] == "loose"
        assert slot["direction"] == [0, 1, 0] and slot["placed"]
        assert slot["clearance_proven"] and slot["path_clear"]
        assert {c["data"]["requirement"]: c["status"] for c in contract} == {
            "slot": "warn", "load": "pass"}
        assert all(c["data"]["met"] for c in contract)
        load = next(c["data"]["stability"] for c in contract if "stability" in c["data"])
        assert load["mass_g"] == 220 and load["mass_provenance"] == "guessed"
        assert load["lean_deg"] == pytest.approx(25)
        assert load["holds_at"] == ["0.2", "1"]
        assert all(f["tap_checked"] and f["stands"] for f in load["fills"].values())
        assert {c["id"]: c["state"] for c in result["use_brief"]["characteristics"]} == {
            "seat": "on_guess", "goes_in": "on_guess", "stable": "on_guess"}
    else:
        assert len(contract) == (1 if name == "box_screw_lid" else 0)
        assert all("is met" in c["message"] for c in contract)
    unverified = [c for c in result["checks"] if c["id"] == "fit_pairs"
                  and c["data"].get("kind") == "unverified"]
    assert bool(unverified) is (name in UNVERIFIED)


@pytest.mark.parametrize("family", FAMILIES)
@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_the_warnings_are_exactly_the_known_ones(built, name, family):
    result, _ = built[f"{name}-{family}"]
    assert warns(result) == WARNS[name], warns(result)


def pocket_row(result: dict) -> dict:
    (row,) = [c for c in result["checks"] if c["id"] == "reference_fit"
              and c["data"].get("kind") == "pocket"]
    return row


def test_13_device_case_branches_by_family(built):
    """One script, two branches. In TPU the hold is drawn as a stretch fit with no cuts; in PLA
    and PETG as a snug fit whose lip springs on corner cuts, its corners cleared of lip. On a
    printer that is not calibrated the PLA bend passes as drawn but not at the tightest gap
    (not decided, never a failure), and the PETG bend passes there too. The brief takes each
    family's own entry and says what was built."""
    for family in MATERIAL_IDS:
        result, _ = built[f"device_case-{family}"]
        (component,) = [c for c in result["checks"] if c["id"] == "reference_fit"
                        and c["data"].get("kind") == "component"]
        assert component["status"] == "pass", component
        access = component["data"]
        assert access["keep_outs_examined"] == 11
        assert access["collisions"] == access["keep_outs_covered"] == access["keep_outs_not_handled"] == []
        assert {"touch_strip", "usb_c", "bottom_mic_1", "bottom_mic_2",
                "bottom_port_1", "bottom_port_2"} <= set(access["used_features"])
        assert pocket_row(result)["data"]["release_obstructions"] == []
        (rule,) = [c for c in result["checks"] if c["id"] == "design_laws"]
        assert rule["status"] == "pass" and rule["data"]["law"] == "slot_floor"
        assert rule["data"]["range"] == "holds" and rule["data"]["worst_offsets"] == {"back": -0.1}
    tpu, _ = built["device_case-TPU"]
    assert tpu["status"] == "ok", tpu.get("error")
    assert [c for c in tpu["checks"] if c["status"] == "fail"] == []
    data = pocket_row(tpu)["data"]
    assert data["fit_class"] == "hold" and data["resolved_as"] == "stretch"
    assert data["held"]["way"] == "stretch" and data["held"]["bound"]["kind"] == "stretch"
    assert tpu["use_brief"]["material"]["way"] == "stretch" and tpu["use_brief"]["built"] == "stretch"
    for family in FAMILIES:
        result, _ = built[f"device_case-{family}"]
        data = pocket_row(result)["data"]
        assert data["fit_class"] == "hold" and data["resolved_as"] == "snug", family
        held = data["held"]
        bound = held["bound"]
        assert held["way"] == "spring_cuts" and bound["corner_lip"] is False, bound
        assert bound["at_corners"] and len(bound["slots"]) == 4 and bound["uncut_slots"] == 0
        state, removable = {"PLA": ("not_decided", "question"),
                            "PETG": ("passes", "met_on_guess")}[family]
        assert bound["state"] == state, bound
        assert bound["strain_drawn"] < 0.7 * bound["limit"], bound  # headroom as drawn
        # USE is the use contract: the way out of the pocket is its own characteristic.
        states = {item["id"]: item["state"]
                  for item in result["use_brief"]["characteristics"]}
        assert states["comes_out"] == {"question": "question",
                                       "met_on_guess": "on_guess"}[removable], states
        assert result["use_brief"]["needs"] == []
        assert result["use_brief"]["material"]["way"] == "spring_cuts"
        assert result["use_brief"]["built"] == "spring_cuts"
        assert result["use_brief"]["family"] == family


def test_a_fillet_the_kernel_refuses_falls_back_and_still_builds(built):
    refused, _ = built["fillet_refused-PLA"]
    assert refused["stdout"].startswith("refused: Failed creating a fillet with radius of 1.5")
    # The retry just under half the wall is taken: one refusal, no chamfer.
    assert refused["stdout"].count("refused:") == 1 and "chamfer" not in refused["stdout"]
    taken, _ = built["fillet_taken"]
    assert taken["status"] == "ok" and taken["stdout"] == ""


# --- measured on the solid --------------------------------------------------------------------


def build_here(name: str, params: dict | None = None, family: str = "PLA"):
    """The recipe built in this process, as the worker builds it: (parts, p, resolver)."""
    from hotend_engine.context import BuildContext
    from hotend_engine.model import StdoutCapture, load_model, merge_params, run_build
    from hotend_engine.parts import parts_from_build
    from hotend_engine.request import Context

    model = load_model(RECIPES / f"{name}.py")
    raw = context()
    raw["material"] = {"id": FAMILIES[family], "family": family}
    resolver = fit.resolver_for(raw)
    parsed = Context.model_validate(raw)
    ctx = BuildContext(parsed.printer, parsed.material, resolver)
    p = merge_params(model.param_specs, params or {})
    parts = parts_from_build(model, run_build(model, p, ctx, StdoutCapture()))
    return {part.name: part.shape for part in parts}, p, resolver


def inside(shape, x, y, z) -> bool:
    return shape.is_inside(Vector(x, y, z))


def size(shape) -> tuple[float, float, float]:
    return tuple(round(v, 3) for v in shape.bounding_box().size)


def _edge(shape, air, solid, steps: int = 40) -> tuple[float, float, float]:
    """The point where the segment from `air` to `solid` meets the solid, by bisection."""
    a, b = Vector(*air), Vector(*solid)
    for _ in range(steps):
        mid = (a + b) * 0.5
        a, b = (a, mid) if shape.is_inside(mid) else (mid, b)
    return tuple((a + b) * 0.5)


def air_span(shape, point, axis, reach: float = 100.0, step: float = 0.1) -> float:
    """The length of the run of air through `point` (in air) along `axis` ((1, 0, 0)...):
    the opening measured on the solid, to the classifier's 1e-6 mm a side."""
    origin, direction = Vector(*point), Vector(*axis)
    assert not shape.is_inside(origin), point
    ends = []
    for sign in (1, -1):
        reached = 0.0
        while not shape.is_inside(origin + direction * (sign * (reached + step))):
            reached += step
            assert reached < reach, (point, axis, sign)
        edge = _edge(shape, origin + direction * (sign * reached),
                     origin + direction * (sign * (reached + step)))
        ends.append((Vector(*edge) - origin).length)
    return sum(ends)


def facts_board_on_standoffs(parts, p, r):
    assert size(parts["base"])[:2] == (p.pitch_x + 16, p.pitch_y + 16)
    post = (p.pitch_x / 2, p.pitch_y / 2)
    assert inside(parts["base"], post[0] + 2.5, post[1], 5) and not inside(
        parts["base"], *post, 5)                                  # a post, its pilot hole
    assert not inside(parts["plate"], *post, 2 + p.height + 0.8)  # the screw's hole
    # Each post stands on a concave foot: solid just outside the post, just above the floor.
    card = cards.standoff("M3", height=p.height, plate=1.6, base="fillet", ctx=r)
    assert inside(parts["base"], post[0] + card.boss_diameter / 2 + 0.3, post[1], 2.0 + 0.1)


def facts_box_screw_lid(parts, p, r):
    from build123d import GeomType

    assert size(parts["box"]) == (p.width + 4, p.depth + 4, p.height)
    assert parts["lid"].bounding_box().max.Z == pytest.approx(p.height + 2.4)
    assert len(parts["lid"].faces().filter_by(GeomType.CYLINDER)) == 4


def facts_box_snap_lid(parts, p, r):
    assert size(parts["box"]) == (p.width + 2 * p.wall, p.depth + 2 * p.wall, p.height)
    assert not inside(parts["box"], 0, 0, p.height / 2)
    assert parts["lid"].bounding_box().min.Z < p.height  # the rails hang into the box


def facts_cable_slot(parts, p, r):
    gap = r.clearance("loose", p.cable, printed_peg=False).hole_delta
    radius = p.cable / 2 + gap
    bottom = max(p.wall + radius + 2, p.height - 2 * p.cable)
    x = -(p.width / 2 + p.wall / 2)
    box = parts["box"]
    assert not inside(box, x, 0, bottom + 0.5)
    assert inside(box, x, 0, bottom - radius - 0.5)
    # The slot is the cable and two loose gaps wide.
    assert air_span(box, (x, 0, bottom + 1.0), (0, 1, 0)) == pytest.approx(2 * radius, abs=1e-5)
    # A thick cable in a low box: the slot keeps 2 mm of wall above the floor.
    low, q, _ = build_here("cable_slot", {"cable": 15.0, "height": 20.0})
    box = low["box"]
    x = -(q.width / 2 + q.wall / 2)
    assert inside(box, x, 0, q.wall + 1.0)                    # wall under the slot
    assert inside(box, x + q.wall, 0, q.wall / 2)             # the floor next to it


def test_a_phone_can_use_the_same_slot_in_landscape(tmp_path):
    # Turning the estimated device on its side needs no rewrite or new measurements.
    params = {"device_w": 160, "device_h": 78, "back": 56}
    result, _ = run_recipe(tmp_path, "landscape", "device_stand", params, "PETG")
    assert result["status"] == "ok", result.get("error")
    slot = pocket_row(result)["data"]
    assert slot["clearance_proven"] and slot["path_clear"]
    load = next(c for c in result["checks"] if "stability" in c["data"])
    assert load["data"]["met"] and load["data"]["stability"]["holds_at"] == ["0.2", "1"]
    assert all(need["state"] == "on_guess" for need in result["use_brief"]["characteristics"])


def test_a_tall_tablet_on_a_narrow_stand_can_fit_but_tip(tmp_path):
    params = {"device_w": 180, "device_h": 275, "mass": 800, "width": 40, "angle": 75}
    result, _ = run_recipe(tmp_path, "tablet", "device_stand", params, "PLA")
    assert result["status"] == "ok", result.get("error")
    assert {c["id"]: c["state"] for c in result["use_brief"]["characteristics"]} == {
        "seat": "on_guess", "goes_in": "on_guess", "stable": "not_met"}
    load = next(c for c in result["checks"] if "stability" in c["data"])
    assert load["status"] == "warn" and load["data"]["met"] is False
    data = load["data"]["stability"]
    assert data["mass_g"] == 800 and data["lean_deg"] == pytest.approx(15)
    assert all(f["tips_at_angle"] for f in data["fills"].values())


def facts_device_stand(parts, p, r):
    # The case rests on the slanted seat. Measure the opening normal to the back
    # at two heights along the 8 mm lip, plus contact with the floor below it.
    stand = parts["stand"]
    a = math.radians(p.angle)
    up = Vector(math.cos(a), 0, math.sin(a))
    front = Vector(-math.sin(a), 0, math.cos(a))
    (slot,) = r.pockets
    span = p.thick * slot.scale + 2 * slot.offset
    seat = Vector(10 + span * math.sin(a), 0, 6)
    middle = seat + front * (span / 2)
    assert stand.is_inside(middle - up * 0.3)
    for h in (0.3, 7.7):
        assert air_span(stand, middle + up * h, front) == pytest.approx(span, abs=1e-5)
    assert not stand.is_inside(seat + front * (span + 0.3) + up * 8.5)
    # A continuous back at the requested angle and length.
    assert stand.bounding_box().max.Z == pytest.approx(6 + p.back * math.sin(a), abs=1e-3)
    for f in (0.05, 0.5, 0.95):
        at = seat + up * (f * p.back)
        assert stand.is_inside(at - front * 0.3)
        assert not stand.is_inside(at + front * 0.3)
    # Printed on its side (PRINT +y up) every layer is the whole profile: the stand is the
    # profile extruded across, the same at both ends.
    ends = sorted((f for f in stand.faces() if abs(f.normal_at(f.center()).Y) > 0.99),
                  key=lambda f: f.center().Y)
    assert len(ends) == 2 and ends[0].area == pytest.approx(ends[1].area, rel=1e-9)
    assert stand.volume == pytest.approx(ends[0].area * p.width, rel=1e-6)


def facts_device_case(parts, p, r):
    case = parts["case"]
    top = case.bounding_box().max.Z
    wall, cut = 1.2, 12.0                                   # the recipe's design choices
    (pocket,) = r.pockets
    # PLA: a slot at each corner, through the middle of the wall, from the rim `cut` deep.
    slots = pocket.spring_lip["at"]
    assert len(slots) == 4 and {(u > 0, v > 0) for u, v, _, _ in slots} == {
        (True, True), (True, False), (False, True), (False, False)}
    for u, v, du, dv in slots:
        x, y = u + du * (pocket.offset + wall / 2), v + dv * (pocket.offset + wall / 2)
        assert not inside(case, x, y, top - 0.5) and not inside(case, x, y, top - cut + 0.3)
        assert inside(case, x, y, top - cut - 0.3)
    # Through the side wall at the touch strip and the end wall at USB, mics and ports.
    assert not inside(case, 40.9, -25, 5)
    for x in (-18, -15, 0, 15, 18):
        assert not inside(case, x, -65.9, 4)
    # The lip, two thirds of the TPU lip, reaches over the phone's side.
    assert inside(case, 40.0 - p.lip / 4, 0, top - 0.5)          # the lip over the edge
    assert not inside(case, 40.0 - p.lip, 0, top - 0.5)          # and no further
    assert inside(case, 40.0 + 0.4 + wall / 2, 0, top - cut - 0.5)  # the wall below the cut


def facts_divider_tray(parts, p, r):
    inner = p.length - 2 * p.wall
    cell = (inner - (p.cells - 1) * p.wall) / p.cells
    for i in range(p.cells):
        assert not inside(parts["tray"], -inner / 2 + cell / 2 + i * (cell + p.wall), 0, 10)
    for i in range(1, p.cells):
        assert inside(parts["tray"], -inner / 2 + i * (cell + p.wall) - p.wall / 2, 0, 10)


def facts_drawer_organiser(parts, p, r):
    # A loose gap all round the drawer, across X and across Y.
    gx, gy = (r.clearance("loose", n, printed_hole=False).gap for n in (p.length, p.width))
    assert size(parts["organiser"])[:2] == (pytest.approx(p.length - 2 * gx, abs=1e-3),
                                            pytest.approx(p.width - 2 * gy, abs=1e-3))
    assert 0 < gx < 1 and 0 < gy < 1


def facts_fillet_refused(parts, p, r):
    tray = parts["tray"]
    assert size(tray) == (p.width, p.depth, p.height)
    assert not inside(tray, p.width / 2 - 0.05, 0, p.height - 0.05)   # the rim is rounded
    assert inside(tray, p.width / 2 - p.wall / 2, 0, p.height - 1.0)


def facts_heat_set_insert(parts, p, r):
    top = 2.0 + p.boss
    assert not inside(parts["base"], 0, 0, top - 1)       # the insert's hole
    assert inside(parts["base"], 3.5, 0, top - 1)          # the boss around it
    assert not inside(parts["cover"], 0, 0, top + 1)       # the screw's hole


def facts_hinge_pin(parts, p, r):
    k = p.knuckle
    assert not inside(parts["leaf_a"], -k / 2, 0, 4.0)     # A's knuckle is a through hole
    assert inside(parts["leaf_b"], -k / 2, 0, 4.0)         # B's pin runs through it


def facts_keyhole_hanger(parts, p, r):
    from hotend_fit.cards import standards

    s = standards.screw("ST4.2")
    head = s.head_diameter + 2 * r.clearance("loose", s.head_diameter, printed_peg=False).gap
    shank = s.diameter + 2 * r.clearance("thread_free", s.diameter, printed_peg=False).gap
    top_edge = 8.0                                     # the recipe's design choice
    y0, plate = p.height / 2 - head - top_edge, parts["hanger"]
    assert not inside(plate, 0, y0, p.thick / 2)                       # the entry
    beside = s.diameter / 2 + 0.6
    assert not inside(plate, beside, y0 + head, 0.5)                    # the head's pocket
    assert inside(plate, beside, y0 + head, p.thick - 0.3)             # the skin over it
    # Measured: the entry takes the head with a loose gap, the slot the shank with a
    # thread_free gap, and the pocket behind it the head again.
    assert air_span(plate, (0, y0, p.thick / 2), (1, 0, 0)) == pytest.approx(head, abs=1e-5)
    assert air_span(plate, (0, y0 + head, p.thick - 0.3), (1, 0, 0)) == pytest.approx(
        shank, abs=1e-5)
    assert air_span(plate, (0, y0 + head, 0.3), (1, 0, 0)) == pytest.approx(head, abs=1e-5)


def facts_knob_d_shaft(parts, p, r):
    knob = parts["knob"]
    assert inside(knob, p.shaft / 2 - p.flat / 2, 0, 5)     # the flat
    assert not inside(knob, -p.shaft / 2 + 0.2, 0, 5)       # the round side of the bore
    count = math.floor(math.pi * p.diameter / 4)
    angle = math.radians(360 / count / 2)
    assert inside(knob, (p.diameter / 2 - 0.5) * math.cos(angle),
                  (p.diameter / 2 - 0.5) * math.sin(angle), 5)
    # The bore is the shaft and a snug gap: across the round part, and to the flat.
    gap = r.clearance("snug", p.shaft, printed_peg=False).hole_delta
    assert air_span(knob, (0, 0, 5), (0, 1, 0)) == pytest.approx(p.shaft + 2 * gap, abs=1e-5)
    flat = _edge(knob, (0, 0, 5), (p.shaft, 0, 5))[0]
    assert flat == pytest.approx(p.shaft / 2 - p.flat + gap, abs=1e-5)


def facts_label_recess(parts, p, r):
    from build123d import Align, Box, Pos

    block = parts["block"]
    assert not inside(block, 0, 0, p.height - p.recess / 2)
    assert inside(block, 0, 0, p.height - p.recess - 0.1)
    # A square-cornered label of the declared size lies in the pocket touching nothing.
    label = Pos(0, 0, p.height) * Box(p.label_w, p.label_h, p.recess,
                                      align=(Align.CENTER, Align.CENTER, Align.MAX))
    overlap = block & label                                  # None when nothing is common
    assert overlap is None or overlap.volume < 1e-9


def facts_motion_gate(parts, p, r):
    assert size(parts["gate"]) == (p.length, 4, 10)
    assert inside(parts["gate"], 20, 0, 5)
    assert inside(parts["stop"], 36, 36, 5)


def facts_magnet_pocket(parts, p, r):
    holder = parts["holder"]
    assert size(holder)[0] == pytest.approx(p.magnet_d + 2 * p.rim)
    top = holder.bounding_box().max.Z
    assert not inside(holder, 0, 0, top - p.magnet_t / 2)
    assert inside(holder, 0, 0, p.floor / 2)
    # The pocket is the magnet and a press gap across, and a loose gap along Z deep.
    side = r.clearance("press", p.magnet_d, printed_peg=False).hole_delta
    depth = r.clearance("loose", p.magnet_t, axis="z", printed_peg=False).hole_delta
    assert air_span(holder, (0, 0, top - p.magnet_t / 2), (1, 0, 0)) == pytest.approx(
        p.magnet_d + 2 * side, abs=1e-5)
    bottom = _edge(holder, (0, 0, top - 0.1), (0, 0, 0.1))[2]
    assert top - bottom == pytest.approx(p.magnet_t + depth, abs=1e-5)


def facts_port_opening(parts, p, r):
    dock = parts["dock"]
    assert not inside(dock, 0, -65.0 - 1.2, 4.6)       # the USB-C opening
    # Open above it, all the way up: no solid over the port in front of the phone.
    top = dock.bounding_box().max.Z
    for k in range(int(top / 0.25) + 2):
        assert not inside(dock, 0, -65.0 - 1.2, 4.6 + 0.25 * k), 4.6 + 0.25 * k
    assert not inside(dock, -18.0, -65.0 - 1.2, 4.0)   # a microphone's hole


def facts_side_text(parts, p, r):
    from build123d import GeomType

    block = parts["block"]
    box = block.bounding_box()
    assert box.min.Y == pytest.approx(-p.depth / 2 - p.relief)
    assert (box.min.X + box.max.X) / 2 == pytest.approx(0.0, abs=1e-5)
    # The letters' front faces are centred on the face in Z too.
    fronts = [f for f in block.faces() if f.geom_type == GeomType.PLANE
              and f.center().Y == pytest.approx(box.min.Y, abs=1e-5)]
    low = min(f.bounding_box().min.Z for f in fronts)
    high = max(f.bounding_box().max.Z for f in fronts)
    assert (low + high) / 2 == pytest.approx(p.height / 2, abs=1e-5)


def facts_snap_hook_closure(parts, p, r):
    assert not inside(parts["box"], 0, p.depth / 2 + 1.0, p.height - p.arm + 1.0)  # a window
    assert inside(parts["lid"], 0, p.depth / 2 - 1.0, p.height - 1.0)             # an arm


def facts_spacer_washer(parts, p, r):
    spacer = parts["spacer"]
    assert size(spacer)[0] == pytest.approx(p.outer)
    assert not inside(spacer, 0, 0, p.height / 2) and inside(spacer, p.outer / 2 - 0.5, 0, 1)
    # The hole is an M4 screw and the thread_free gap all round.
    s = cards.standards.screw("M4")
    gap = r.clearance("thread_free", s.diameter, printed_peg=False).gap
    assert air_span(spacer, (0, 0, p.height / 2), (1, 0, 0)) == pytest.approx(
        s.diameter + 2 * gap, abs=1e-5)


def facts_split_two_parts(parts, p, r):
    assert parts["left"].bounding_box().min.X == pytest.approx(-p.length / 2)
    assert parts["right"].bounding_box().min.X == pytest.approx(-8.0)   # the pegs reach in


def facts_teardrop_hole(parts, p, r):
    radius = p.hole / 2
    apex = p.height / 2 + radius / math.sin(math.radians(45.0))
    assert not inside(parts["block"], 0, 0, apex - 0.1)
    assert inside(parts["block"], 0, 0, apex + 0.3)


@pytest.mark.parametrize("name", ["spur_train", "bevel_pair", "threaded_pair"])
def test_named_mechanism_examples_are_available_in_one_lookup(index, name):
    hit, = docs.search(index, name.replace("_", " "), 1)
    assert hit["name"] == f"hotend_fit.recipes.{name}"
    code = (RECIPES / f"{name}.py").read_text()
    assert hit["doc"].endswith(code[code.index("from build123d"):].strip() + "\n")
    if name == "threaded_pair":
        assert docs.search(index, "hotend_fit.threads.threaded_pair", 1)[0]["kind"] == "function"


def facts_spur_train(parts, p, r):
    fit, = r.issued
    for part, x in (("driver", 0), ("driven", 27)):
        solid = parts[part]
        assert solid.bounding_box().size.Z == pytest.approx(p.face, abs=1e-5)
        assert not inside(solid, x + 2 + fit.hole_delta - 0.05, 0, 3)
        assert inside(solid, x + 2 + fit.hole_delta + 0.05, 0, 3)
        assert not inside(solid, x - 3 - fit.hole_delta + 0.05, 0, 3)


def facts_bevel_pair(parts, p, r):
    a, b = parts["pinion"], parts["wheel"]
    assert a.bounding_box().max.Z == pytest.approx(16, abs=1e-5)
    assert b.bounding_box().max.X == pytest.approx(12, abs=1e-5)
    for radius, material in ((p.bore / 2 - 0.1, False), (p.bore / 2 + 0.1, True)):
        assert inside(a, 0, radius, 13.76) == material
        assert inside(b, 10.32, radius, 0) == material


def facts_threaded_pair(parts, p, r):
    from build123d import Pos

    from hotend_fit.threads import ThreadSpec, check_pair

    fit, = r.issued
    assert fit.fit_class == "loose"
    assert parts["rod"].bounding_box().max.X < parts["sleeve"].bounding_box().min.X
    centre = parts["sleeve"].bounding_box().center()
    assembled = {**parts, "sleeve": Pos(-centre.X, -centre.Y, 0) * parts["sleeve"]}
    spec = ThreadSpec(p.major, p.pitch, 2 * p.pitch, 0.225 * p.pitch, 0.225 * p.pitch,
                      angle=100, starts=p.starts)
    assert check_pair(assembled, spec, fit, wall=p.wall)["separation"] > 0


def facts_tube_clip(parts, p, r):
    radius = p.tube / 2 + r.clearance("snug", p.tube, printed_peg=False).hole_delta
    centre = radius + p.wall
    clip = parts["clip"]
    assert not inside(clip, 0, 0, centre + radius + p.wall / 2)   # the mouth at the top
    assert inside(clip, radius + p.wall / 2, 0, centre)            # the ring's side
    # The bore is the tube and a snug gap.
    assert air_span(clip, (0, 0, centre), (1, 0, 0)) == pytest.approx(2 * radius, abs=1e-5)
    # The mouth follows its slider: a point 52 degrees off the top of the ring is in the
    # mouth when it opens 130 degrees, and in the ring when it opens 80.
    for mouth, open_ in ((130.0, True), (80.0, False)):
        built, q, rr = build_here("tube_clip", {"mouth": mouth})
        rq = q.tube / 2 + rr.clearance("snug", q.tube, printed_peg=False).hole_delta
        a, mid = math.radians(52.0), rq + q.wall / 2
        point = (mid * math.sin(a), 0, rq + q.wall + mid * math.cos(a))
        assert inside(built["clip"], *point) is not open_, mouth


def facts_vented_wall(parts, p, r):
    from build123d import GeomType

    # 28 mm slots are split by a tie at the middle height: probe 5 mm above it.
    x, z = p.width / 2 + p.wall / 2, (p.height + p.wall) / 2 + 5.0
    hits = sum(not inside(parts["box"], x, y, z)
               for y in [i * 0.5 for i in range(-20, 21)])
    assert hits >= 10                                   # openings across the end wall
    # Slots have round ends; with `hexagons` the openings are flat-sided only.
    assert parts["box"].faces().filter_by(GeomType.CYLINDER)
    hexed, q, _ = build_here("vented_wall", {"hexagons": 1})
    assert not hexed["box"].faces().filter_by(GeomType.CYLINDER)
    assert hexed["box"].volume < (q.width + 2 * q.wall) * (q.depth + 2 * q.wall) * q.height - (
        q.width * q.depth * (q.height - q.wall)) - 100      # and it has openings


def facts_wall_bracket(parts, p, r):
    from build123d import GeomType

    s = cards.standards.screw("ST4.2")
    d = s.diameter + 2 * r.clearance("thread_free", s.diameter, printed_peg=False).gap
    bracket, t, top, bed = parts["bracket"], p.thick, p.arm - p.thick, -p.width / 2
    # The arm is on top, the leg hangs down, the rib is under the arm on the bed face (-y).
    assert size(bracket)[2] == pytest.approx(p.arm, abs=1e-3)
    assert inside(bracket, p.arm - 1, 0, top + t / 2) and not inside(bracket, p.arm - 1, 0, 1)
    assert inside(bracket, t + 1, bed + 0.5, top - 1)                # the rib ...
    assert inside(bracket, t + 1, bed + t - 0.5, top - 1)            # ... t thick from the bed
    assert not inside(bracket, t + 1, bed + t + 0.5, top - 1)
    assert inside(bracket, 0.4 * p.arm / 2, bed + t / 2, top - 0.5)
    # The holes, where this test puts them: the upper one beside the rib with room for the
    # screw's head under the arm, the lower one near the foot.
    head = s.head_diameter / 2
    upper = (bed + t + head + 0.5, top - head - 0.5)
    lower = (0.0, 1.5 * d)
    for y, z in (upper, lower):
        for x in (0.1, t / 2, t - 0.1):                             # through the leg ...
            assert not inside(bracket, x, y, z), (x, y, z)
        assert air_span(bracket, (t / 2, y, z), (0, 1, 0)) == pytest.approx(d, abs=1e-5)
        # ... and on the room side the head and the screwdriver find air: on the axis and
        # on a ring of the head's radius, in front of the leg.
        for x in (t + 0.2, t + 3.0, t + 10.0):
            assert not inside(bracket, x, y, z), ("axis", x, y, z)
        for k in range(12):
            angle = 2 * math.pi * k / 12
            ring = (y + head * math.cos(angle), z + head * math.sin(angle))
            assert not inside(bracket, t + 0.2, *ring), ("head", ring)
    assert lower[1] < 0.25 * p.arm                                  # near the leg's foot
    # Printed +y up (PRINT): no flat face looks down anywhere above the bed; the holes' round
    # roofs are the only surfaces that face down.
    hanging = [face.area for face in bracket.faces() if face.geom_type == GeomType.PLANE
               and face.normal_at(face.center()).Y < -0.99 and face.center().Y > bed + 1e-6]
    assert hanging == []


@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_measured_facts_of_the_built_recipe(name):
    parts, p, r = build_here(name)
    globals()[f"facts_{name}"](parts, p, r)


# The orientation each part is prepared in when its recipe states one (PRINT), as the check
# results report it: (x, y, z) up.
PRINTED = {"hinge_pin": {"leaf_a": [1, 0, 0], "leaf_b": [-1, 0, 0]},
           "threaded_pair": {"rod": [0, 0, 1], "sleeve": [0, 0, 1]},
           "split_two_parts": {"left": [1, 0, 0], "right": [-1, 0, 0]},
           "wall_bracket": {"bracket": [0, 1, 0]}, "device_stand": {"stand": [0, 1, 0]}}


@pytest.mark.parametrize("name", sorted(PRINTED))
def test_a_stated_print_orientation_is_the_one_prepared(built, name):
    result, _ = built[f"{name}-PLA"]
    found = {c["part"]: c["data"]["orientation"] for c in result["checks"]
             if c["id"] == "overhangs" and "orientation" in c["data"]}
    assert set(found) == set(PRINTED[name]), found
    for part, up in PRINTED[name].items():
        assert found[part]["source"] == "preferred", found[part]
        assert found[part]["up"] == pytest.approx(up, abs=1e-9), found[part]


# --- every declared range -------------------------------------------------------------------


FINER, FINER_SWEEP = {"knob_d_shaft"}, 9


@pytest.fixture(scope="module")
def sampled() -> dict[str, dict]:
    import functools
    import multiprocessing

    from fit_helpers import X2D_CONTEXT

    from hotend_fit.sampler import sample_ranges

    names = list_recipes()
    run = functools.partial(sample_ranges, context=X2D_CONTEXT, seed=1, random_samples=0,
                            sweep=3, max_builds=120)
    # Steps of a few mm through each range where a recipe's shape changes with the size
    # (the knob's groove count follows its diameter).
    finer = functools.partial(sample_ranges, context=X2D_CONTEXT, seed=1, random_samples=0,
                              sweep=FINER_SWEEP, max_builds=120)
    started = time.perf_counter()
    # Spawned, not forked: this process has the CAD kernel loaded and threads running, and a
    # forked child can hang on a lock one of them held.
    spawn = multiprocessing.get_context("spawn")
    with ProcessPoolExecutor(max_workers=4, mp_context=spawn) as pool:
        futures = [pool.submit(finer if name in FINER else run, RECIPES / f"{name}.py")
                   for name in names]
        reports = [future.result() for future in futures]
    print(f"\nrange sampler over {len(names)} recipes in {time.perf_counter() - started:.1f} s")
    return dict(zip(names, reports, strict=True))


@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_every_declared_range_passes_the_sampler(sampled, name):
    report = sampled[name]
    assert report["failures"] == [] and not report["truncated"], report


# --- the text ---------------------------------------------------------------------------------


@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_the_recipe_says_what_it_shows_declares_honest_provenance_and_types_no_gap(name):
    source = (RECIPES / f"{name}.py").read_text(encoding="utf-8")
    tree = ast.parse(source)
    doc = ast.get_docstring(tree)
    assert doc and ": " in doc.split("\n")[0] and "\nTags: " in f"\n{doc}"
    params = next(node.value for node in tree.body if isinstance(node, ast.Assign)
                  and node.targets[0].id == "PARAMS")
    for spec in ast.literal_eval(params).values():
        assert spec["provenance"] in ("measured", "standard", "calibrated", "guessed", "style")
        if spec["provenance"] == "guessed":
            assert "measure" in spec.get("label", "").lower()
    for word in ("clearance=", "gap=", "tolerance="):
        assert word not in source
    card = JOINTS.get(name, (SINGLE.get(name),))[0]
    if card:
        assert f"cards.{card}(" in source


@pytest.fixture(scope="module")
def index():
    return docs.build_index()[0]


@pytest.mark.parametrize("name", sorted(QUESTIONS))
def test_read_docs_finds_the_recipe_by_a_plain_question(index, name):
    hits = docs.search(index, QUESTIONS[name], 5)  # read_docs' default limit
    found = [hit for hit in hits if hit["kind"] == "recipe"]
    assert found and found[0]["name"] == f"hotend_fit.recipes.{name}", [h["name"] for h in hits]
    doc = found[0]["doc"]
    assert docs.MAX_RECIPE_DOC_CHARS == SHOWN_CHARS
    # The answer is the docstring and the whole script, under the gateway's cut, in bytes too.
    assert len(doc.encode()) < SHOWN_CHARS and not doc.endswith("[...]"), len(doc)
    assert "def build(p, ctx):" in doc and "PARAMS = {" in doc
    docstring = ast.get_docstring(ast.parse((RECIPES / f"{name}.py").read_text("utf-8")))
    assert doc.startswith(docstring[:40]), doc[:80]


@pytest.mark.parametrize(("word", "name"), TAG_ONLY.items())
def test_a_word_only_in_the_tags_finds_the_recipe(index, word, name):
    source = (RECIPES / f"{name}.py").read_text(encoding="utf-8")
    assert source.count(word) == 1 and "Tags: " in source.split(word)[0].rsplit("\n", 1)[1]
    hits = [hit["name"] for hit in docs.search(index, word, 5)]
    assert hits and hits[0] == f"hotend_fit.recipes.{name}", hits


@pytest.mark.parametrize(("phrase", "names"), TAG_PHRASES.items())
def test_a_tag_phrase_finds_the_recipes_that_carry_it(index, phrase, names):
    for name in names:
        tags = (RECIPES / f"{name}.py").read_text(encoding="utf-8").split("Tags: ")[1]
        assert phrase in tags.split("\n")[0].split(", "), name
    hits = [hit["name"] for hit in docs.search(index, phrase, 5) if hit["kind"] == "recipe"]
    assert hits[: len(names)] == [f"hotend_fit.recipes.{n}" for n in names], hits


@pytest.mark.parametrize(("width", "height", "what"), [(20.0, 60.0, "wide"),
                                                       (200.0, 5.0, "tall")])
def test_side_text_refuses_text_larger_than_its_face_and_names_the_dimension(width, height,
                                                                             what):
    from types import SimpleNamespace

    from hotend_fit.recipes import side_text

    p = SimpleNamespace(width=width, depth=20.0, height=height, size=12.0, relief=0.8)
    with pytest.raises(ValueError, match=f"mm {what}; use a smaller size"):
        side_text.build(p, None)


def test_dimension_rules_example_is_searchable_by_topic_or_declaration(index):
    topic = docs.search(index, "dimension rules", 1)[0]
    assert topic["name"] == "hotend_fit.recipes.divider_tray"
    assert all(word in topic["doc"] for word in (
        "LAWS =", '"derive"', '"require"', "p.inside", "p.inner_width",
        "one comparison", "literal constants", "return {",
    ))
    assert docs.tokens("LAWS PARAMS TEST_PIECES") == docs.tokens("laws params test_pieces")
    top = docs.search(index, "LAWS", 1)[0]
    assert "dimension rules" in top["doc"].lower()


def test_device_case_plans_the_back_and_preserves_the_guessed_lip(index):
    from hotend_engine.model import load_model
    from hotend_engine.planning import solve_dimensions
    from hotend_engine.request import PlanRequest

    model = load_model(RECIPES / "device_case.py")
    recipe = docs.search(index, QUESTIONS["device_case"], 5)
    doc = next(hit["doc"] for hit in recipe if hit["name"] == "hotend_fit.recipes.device_case")
    assert all(word in doc for word in ('"tolerances"', "p.padding", "slot_floor", 'return {"case": case}'))
    for goal, back in (("min", 1.4), ("nearest", 1.6), ("max", 2.6)):
        request = PlanRequest(op="plan", adjust=("back",), goal=goal)
        values, (rule,) = solve_dimensions(model, request)
        assert values == {"lip": 1.4, "back": back}
        assert rule.status == "pass" and rule.data["left"] == pytest.approx(back - 0.5)
        if goal != "nearest":
            parts, _, resolver = build_here("device_case", values)
            case = parts["case"]
            (pocket,) = resolver.pockets
            assert case.bounding_box().min.Z == pytest.approx(-back, abs=1e-5)
            assert case.bounding_box().max.Z == pytest.approx(pocket.depth * pocket.scale + 1.6, abs=1e-5)
            u, v, du, dv = pocket.spring_lip["at"][0]
            x, y = u + du * (pocket.offset + 0.6), v + dv * (pocket.offset + 0.6)
            assert inside(case, x, y, -back + 0.9)
    with pytest.raises(ValueError, match="bounded style slider"):
        solve_dimensions(model, PlanRequest(op="plan", adjust=("lip",), goal="max"))


def test_divider_dimensions_reach_the_cut_geometry_at_the_tightest_setting():
    parts, p, _ = build_here("divider_tray", {
        "length": 60, "width": 30, "height": 8, "wall": 3, "cells": 8,
    })
    tray = parts["tray"]
    assert "inside" not in p and "inner_width" not in p
    # Eight 4.125 x 24 x 5 cavities. Measure the actual solid independently.
    assert tray.volume == pytest.approx(60 * 30 * 8 - 8 * 4.125 * 24 * 5)
    x = -27 + 4.125 / 2
    assert not inside(tray, x, 11.9, 3.1)
    assert inside(tray, x, 12.1, 3.1) and inside(tray, x, 11.9, 2.9)


def test_divider_rules_and_dynamic_check_guard_widened_sliders(tmp_path):
    from types import SimpleNamespace

    from fit_helpers import resolver

    from hotend_engine.errors import ModelError
    from hotend_engine.model import StdoutCapture, load_model, merge_params, run_build

    source = (RECIPES / "divider_tray.py").read_text("utf-8")
    path = tmp_path / "model.py"
    path.write_text(source.replace('"min": 30.0', '"min": 20.0')
                    .replace('"min": 60.0', '"min": 40.0'), encoding="utf-8")
    model = load_model(path)
    ctx = SimpleNamespace(fit=resolver())
    for settings, kind, message in (
        ({"width": 29.9, "wall": 3}, "LawError", "clear_width"),
        ({"length": 48, "cells": 8, "wall": 3}, "ValueError", "narrower than a wall"),
    ):
        params = merge_params(model.param_specs, settings)
        with pytest.raises(ModelError, match=message) as error:
            run_build(model, params, ctx, StdoutCapture())
        assert error.value.type == kind


def test_tooth_selection_is_discoverable_as_an_api(index):
    hit, = docs.search(index, "spur options", 1)
    assert hit["name"] == "hotend_fit.gearing.spur_options"
    assert "min_module" in hit["signature"] and "spur train" in hit["doc"]


def test_api_questions_are_not_answered_with_recipes(index):
    for query in ("extrude a sketch", "Box align", "Location rotation"):
        assert not [hit for hit in docs.search(index, query, 5) if hit["kind"] == "recipe"]
    assert docs.search(index, "recipes", 3)[0]["name"] == "hotend_fit.recipes.list_recipes"


# The warnings of each recipe at its defaults, the same in PLA and PETG: (check, data kind,
# part). `robustness`: the printer is not calibrated; `unverified`: a gap from ctx.fit
# without a card; `overhangs` on the parts whose openings roof over in the prepared
# orientation; `small_features` on the facets of a fillet and of the phone's outline.
ROBUST, LOOSE = ("fit_pairs", "robustness", ""), ("fit_pairs", "unverified", "")
WARNS: dict[str, list[tuple[str, str, str]]] = {
    "board_on_standoffs": [], "box_screw_lid": [], "divider_tray": [], "heat_set_insert": [],
    "side_text": [], "teardrop_hole": [],
    "box_snap_lid": [ROBUST], "hinge_pin": [ROBUST], "split_two_parts": [ROBUST],
    "cable_slot": [LOOSE], "drawer_organiser": [LOOSE],
    "device_stand": [("contract", "requirement", ""), ("reference_fit", "pocket", ""),
                     ("reference_fit", "provenance", "")],
    "keyhole_hanger": [LOOSE], "label_recess": [LOOSE], "magnet_pocket": [LOOSE],
    "motion_gate": [],
    "spur_train": [("fit_pairs", "undeclared", ""), LOOSE],
    "bevel_pair": [("fit_pairs", "undeclared", "")],
    "spacer_washer": [LOOSE], "threaded_pair": [LOOSE], "tube_clip": [LOOSE],
    "wall_bracket": [LOOSE, ("overhangs", "", "bracket")],
    "fillet_refused": [("small_features", "", "tray")],
    "knob_d_shaft": [LOOSE, ("overhangs", "", "knob")],
    "port_opening": [("overhangs", "", "dock"), ("reference_fit", "pocket", ""),
                     ("reference_fit", "provenance", ""), ("small_features", "", "dock")],
    "snap_hook_closure": [ROBUST, ("overhangs", "", "box"), ("overhangs", "", "lid")],
    "vented_wall": [("overhangs", "", "box")],
    "device_case": [("contract", "requirement", ""), ("overhangs", "", "case"),
                    ("reference_fit", "pocket", ""),
                    ("reference_fit", "provenance", ""), ("small_features", "", "case")],
}
