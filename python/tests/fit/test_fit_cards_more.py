"""The four cards after the first three: `snap_hook` and `standoff` (joints between two parts,
measured like the first three), and `vent_grid` and `port_cutout` (a single half each: they
shape one part and declare no fit). Each is tested on real geometry in this process, at the
edges of its ranges and past them, and through the engine worker the way the core runs a
build (tests/models/vented_box.py, tests/models/phone_dock.py): plain, confined with Landlock
where the kernel has it, and inside the real `hotend-sandbox` engine profile when the
launcher is built (cargo build -p hotend-sandbox)."""

from __future__ import annotations

import itertools
import json
import math
import re
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from build123d import Align, Box, Compound, Cylinder, Plane, Pos
from fit_helpers import (
    EXTREMES,
    MODELS,
    check_env,
    context,
    fit_results,
    resolver,
    write_table,
)

from hotend_engine.checks import run_checks
from hotend_engine.checks.min_wall import min_wall
from hotend_engine.checks.small_features import small_features
from hotend_engine.parts import NamedPart
from hotend_fit import cards, fit
from hotend_fit.cards import CardError, restore_cards
from hotend_fit.materials import SNAP_STRAIN, snap_strain
from hotend_fit.verify import FIT_TOLERANCE_MM, common_volume, measure_pairs

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "engine"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "agent"))

from agent_fake_core import sandbox_launcher
from landlock_exec import landlock_abi
from result_contract import check_job_result

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)
TOP = (Align.CENTER, Align.CENTER, Align.MAX)
SOLID_CHECKS = ("valid_solid", "manifold", "single_solid_per_part", "fits_build_volume",
                "parts_do_not_intersect")
WORKER = (sys.executable, "-I", "-m", "hotend_engine.worker")
LANDLOCK_EXEC = Path(__file__).resolve().parents[1] / "engine" / "landlock_exec.py"


def material(family: str, identifier: str | None = None) -> fit.FitResolver:
    ctx = context()
    ctx["material"] = {"id": identifier or f"{family.lower()}-test", "family": family}
    return fit.resolver_for(ctx)


def nozzle(diameter: float) -> fit.FitResolver:
    ctx = context()
    for entry in ctx["printer"]["nozzles"]:
        entry["diameter"] = diameter
    return fit.resolver_for(ctx)


# --- the two joints -------------------------------------------------------------------


def hooked(r, length=10.0, width=6.0, wall=2.0, thickness=None, apart=0.0):
    """A wall with the catch window and a plate with the hook; `apart` lifts the plate."""
    card = cards.snap_hook(length=length, width=width, wall=wall, thickness=thickness, ctx=r)
    host = Pos(0, wall / 2, 0) * Box(30, wall, length + 8, align=TOP)
    plate = Pos(0, apart, apart) * Box(30, 12, 2.0, align=BOTTOM)
    at_b = Pos(0, apart, apart)
    return {"box": card.apply_a(host), "lid": card.apply_b(plate, at=at_b)}, card


def posted(r, base="fillet", kind="self_tap", screw="M3", fillet=None, height=8.0):
    top = Pos(0, 0, height + 2)
    floor = Box(40, 40, 2, align=BOTTOM)
    cover = top * Box(40, 40, 2.4, align=BOTTOM)
    card = cards.standoff(screw=screw, kind=kind, height=height, plate=2.4, base=base,
                          fillet=fillet, ctx=r)
    return {"base": card.apply_a(floor, at=top), "cover": card.apply_b(cover, at=top)}, card


CASES = {
    "snap_hook": hooked,
    "snap_hook_thin_arm": lambda r: hooked(r, length=8.0, thickness=0.8),
    "snap_hook_drawn_apart": lambda r: hooked(r, apart=25.0),
    "standoff_fillet": posted,
    "standoff_gussets": lambda r: posted(r, "gussets"),
    "standoff_plain": lambda r: posted(r, "plain"),
    "standoff_heat_set": lambda r: posted(r, "gussets", "heat_set"),
    "standoff_tapping_screw": lambda r: posted(r, "fillet", screw="ST2.9", fillet=8.0),
}
PAIR_COUNT = {name: 5 if name.startswith("snap_hook") else 2 for name in CASES}
PAIR_COUNT["standoff_heat_set"] = 3


def independent_gap(extreme: str, clearance: fit.Clearance, **extra) -> float:
    """The same request put to a fresh resolver: what the solids must show."""
    again = resolver(extreme, **extra).clearance(
        clearance.fit_class, clearance.nominal, axis=clearance.axis,
        printed_hole=clearance.printed_hole, printed_peg=clearance.printed_peg,
        datasheet_gap=clearance.target if clearance.target_source == "datasheet" else None,
    )
    return again.gap


@pytest.mark.parametrize("extreme", EXTREMES)
@pytest.mark.parametrize("case", CASES)
def test_measured_clearance_equals_the_resolvers(case, extreme):
    r = resolver(extreme)
    parts, card = CASES[case](r)
    assert r.declared_fits == card.checks() and len(card.checks()) == PAIR_COUNT[case]
    for m in measure_pairs(parts, r.declared_fits, r):
        assert m.ok, m.message
        assert m.measured == pytest.approx(independent_gap(extreme, m.pair.clearance), abs=1e-3)
    results = fit_results(parts, r)
    assert [res.status for res in results] == ["pass"] * PAIR_COUNT[case]
    assert {id(c) for c in r.issued} == {id(p.clearance) for p in r.declared_fits}
    (joint,) = fit_results(parts, r, "joint")
    assert joint.status == "pass", joint.message
    assert joint.data["instance"] == card.name and sorted(joint.data["parts"]) == sorted(parts)
    assert fit_results(parts, r, "unverified") == []


@pytest.mark.parametrize("case", CASES)
def test_the_halves_are_valid_single_solids_that_do_not_overlap(case):
    r = resolver()
    parts, _ = CASES[case](r)
    results = run_checks(check_env(parts, r, mesh=False, only=SOLID_CHECKS))
    assert [(res.id, res.part, res.status) for res in results if res.status != "pass"] == []


@pytest.mark.parametrize("case", CASES)
def test_the_parts_print_their_walls_and_features(case):
    """The engine's `min_wall` and `small_features` on the built halves, on the mesh."""
    r = resolver()
    parts, _ = CASES[case](r)
    env = check_env(parts, r, mesh=True)
    for name, shape in parts.items():
        part = NamedPart(name, shape, "#4c78a8")
        for check in (min_wall, small_features):
            result = check(env, part)
            assert result.status == "pass", (name, result.message)


@pytest.mark.parametrize("case", CASES)
def test_measured_clearance_follows_a_calibration_table(case, tmp_path):
    path = write_table(tmp_path)
    r = fit.resolver_for(context(calibration_path=str(path)))
    parts, _ = CASES[case](r)
    for m in measure_pairs(parts, r.declared_fits, r):
        assert m.ok, m.message
        assert m.pair.clearance.offsets_provenance == "calibrated"
        assert m.measured == pytest.approx(
            independent_gap("nominal", m.pair.clearance, calibration_path=str(path)), abs=1e-3)


@pytest.mark.parametrize("extreme", EXTREMES)
@pytest.mark.parametrize("case", CASES)
def test_the_gauge_is_a_small_valid_print_with_the_products_clearances(case, extreme):
    r = resolver(extreme)
    _, card = CASES[case](r)
    issued, declared = len(r.issued), len(r.declared_fits)
    gauge = card.gauge_set()
    assert (len(r.issued), len(r.declared_fits)) == (issued, declared)
    assert sorted(gauge.parts) == sorted([f"gauge_{card.half_a}", f"gauge_{card.half_b}"])
    results = run_checks(check_env(gauge.parts, r, mesh=False, only=SOLID_CHECKS))
    assert [(res.id, res.part, res.status) for res in results if res.status != "pass"] == []
    for part in gauge.parts.values():
        assert part.bounding_box().min.Z == pytest.approx(0.0, abs=1e-6)
    assert max(gauge.size) < 80.0 and gauge.size[2] < 15.0
    measurements = measure_pairs(gauge.parts, gauge.fits, r)
    assert len(measurements) == PAIR_COUNT[case]
    for m, product in zip(measurements, card.checks(), strict=True):
        assert m.ok, m.message
        assert m.pair.clearance is product.clearance
        assert m.measured == pytest.approx(product.expected, abs=FIT_TOLERANCE_MM)
    assert all(d["what"].endswith(cards.base.ABOVE_THE_BED) for d in gauge.dimensions)
    compound = card.gauge()
    assert isinstance(compound, Compound) and len(compound.solids()) == 2 and compound.is_valid


@pytest.mark.parametrize("case", ["snap_hook", "standoff_fillet", "standoff_heat_set"])
def test_a_declared_joint_is_rebuilt_from_its_data_and_verified_there(case):
    r = resolver()
    parts, card = CASES[case](r)
    declared = json.loads(json.dumps(r.declarations()))
    assert [entry["card"] for entry in declared["cards"]] == [card.kind]
    fresh = resolver()
    fresh.restore(declared)
    assert fresh.restore_problems == []
    assert [res.status for res in fit_results(parts, fresh)] == ["pass"] * PAIR_COUNT[case]
    (joint,) = fit_results(parts, fresh, "joint")
    assert joint.status == "pass", joint.message


def test_the_hooks_keep_out_holds_the_arm_and_a_rib_there_is_caught():
    r = resolver()
    parts, card = hooked(r)
    room = card.ports["catch"].keep_out
    hook = parts["lid"] - Box(30, 12, 2.0, align=BOTTOM)
    window = card._solids_a()[1]
    # Everything of the hook lies in the room or, the lip's crest, in the window.
    assert sum(s.volume for s in (hook - room - window).solids()) < 1e-6
    rib = Pos(0, -1.0, -5.0) * Box(4, 2.0, 4)
    (joint,) = fit_results({"box": parts["box"] + rib, "lid": parts["lid"]}, r, "joint")
    assert joint.status == "fail" and "must leave free" in joint.message


def test_ports_are_named_after_the_halves():
    for case in ("snap_hook", "standoff_gussets"):
        _, card = CASES[case](resolver())
        assert list(card.ports) == [card.half_a, card.half_b]
        for name, port in card.ports.items():
            assert port.name == name and port.note
            assert sum(c * c for c in port.direction) == pytest.approx(1.0)


# --- snap_hook: how far the arm may bend ------------------------------------------------


def needed_length(message: str) -> float:
    return float(message.rsplit("at least ", 1)[1].split(" mm")[0])


@pytest.mark.parametrize(("family", "length"), [("PLA", 5.0), ("PLA", 3.0), ("PETG", 3.5)])
def test_a_hook_that_would_break_on_snapping_in_is_refused_and_the_named_length_is_enough(
        family, length):
    r = material(family)
    with pytest.raises(CardError) as refused:
        cards.snap_hook(length=length, width=6.0, wall=2.0, ctx=r)
    message = str(refused.value)
    limit = SNAP_STRAIN[family]
    assert f"more than the {100 * limit:g} % {family} takes (a guessed figure" in message
    assert r.declared_fits == [] and r.cards == []
    needed = needed_length(message)
    card = cards.snap_hook(length=needed, width=6.0, wall=2.0, ctx=material(family))
    assert card.insertion_strain <= card.strain_limit == limit
    # One tenth less is refused again: the length named is the edge, rounded up.
    with pytest.raises(CardError, match="would be bent by"):
        cards.snap_hook(length=needed - 0.1, width=6.0, wall=2.0, ctx=material(family))
    # The strain is the cantilever's: 1.5 t y / L^2 at the crest.
    arm = -card.z_crest
    assert card.insertion_strain == pytest.approx(1.5 * card.thickness * card.undercut / arm**2)
    assert card.undercut == pytest.approx(0.30)


def test_a_material_without_a_snap_strain_is_refused_not_guessed():
    for family in ("ABS", "ASA", "TPU", "NYLON"):
        assert snap_strain(family=family) is None
        r = material(family)
        with pytest.raises(CardError, match="has no snap strain for") as refused:
            cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=r)
        message = str(refused.value)
        assert "print the hook in PLA or PETG, join the parts with a screw_boss" in message
        assert "draw the joint by hand" in message and "bending strain the maker" not in message
        assert r.issued == [] and r.cards == []
    unknown = context()
    unknown["material"] = {"id": "mystery"}
    with pytest.raises(CardError, match=r"no snap strain for 'mystery' \(a filled or "):
        cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=fit.resolver_for(unknown))
    nothing = context()
    nothing["material"] = {}
    with pytest.raises(CardError, match="no snap strain for an unknown material"):
        cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=fit.resolver_for(nothing))
    # A material without a family is recognised by its id.
    by_id = context()
    by_id["material"] = {"id": "petg-hf"}
    card = cards.snap_hook(length=6.0, width=6.0, wall=2.0, ctx=fit.resolver_for(by_id))
    assert card.strain_limit == 0.04 and card.strain_provenance == "guessed"


@pytest.mark.parametrize(("material_data", "expected"), [
    ({"id": "pla-basic", "family": "PLA"}, 0.02),
    ({"id": "petg-hf", "family": "PETG"}, 0.04),
    ({"id": "pla-basic"}, 0.02),
    ({"id": "petg-hf"}, 0.04),
    # A stated family is looked up as stated, not by its prefix ...
    ({"id": "petg-cf", "family": "PETG-CF"}, None),
    ({"id": "pla-cf", "family": "PLA-CF"}, None),
    # ... the id is read only without a family: a family's name or a family and a plain
    # grade; anything else gets nothing.
    ({"id": "pla"}, 0.02),
    ({"id": "pla-generic"}, 0.02),
    ({"id": "petg-generic"}, 0.04),
    ({"id": "pla-cf"}, None),
    ({"id": "petg-gf"}, None),
    ({"id": "pla-cf10"}, None),
    ({"id": "petg-gf30"}, None),
    ({"id": "pla-carbon"}, None),
    ({"id": "petg carbon fiber"}, None),
    ({"id": "pla-wood"}, None),
    ({"id": "pla_aero"}, None),
    ({"id": "pla-tpu"}, None),
    ({"id": "pla-basic", "family": "TPU"}, None),
    # A fill code in the id makes the filament filled whatever family is stated; a filler
    # word counts only without a family (with one it is a colour).
    ({"id": "pla-cf", "family": "PLA"}, None),
    ({"id": "petg-gf30", "family": "PETG"}, None),
    ({"id": "pla carbon black", "family": "PLA"}, 0.02),
    ({"id": "petg glass blue", "family": "PETG"}, 0.04),
])
def test_the_snap_strain_follows_the_stated_family(material_data, expected):
    from hotend_fit.materials import is_filled

    assert snap_strain(material_data) == expected
    ctx = context()
    ctx["material"] = material_data
    r = fit.resolver_for(ctx)
    if expected is None:
        with pytest.raises(CardError, match="has no snap strain") as refused:
            cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=r)
        # Never a family guessed from the id's prefix; a filled filament is said to be one,
        # named by the field that makes it filled.
        message, filled = str(refused.value), is_filled(material_data)
        identifier, stated = material_data["id"], material_data.get("family")
        if filled and stated and is_filled({"family": stated}):
            assert f"{stated} is a filled filament: Hotend has no snap strain for it" in message
        elif filled and stated:
            assert f"'{identifier}' (stated as {stated}) is a filled filament" in message
        elif filled:
            assert f"'{identifier}' is a filled filament" in message
        elif not stated:
            assert f"'{identifier}' (a filled or unrecognised filament)" in message
        else:
            assert f"no snap strain for {stated}," in message
        if filled:
            # snap_lid refuses a filled filament like snap_hook ...
            with pytest.raises(CardError, match="is a filled filament"):
                cards.snap_lid(opening=(80, 60), wall=2.0, depth=10.0, ctx=fit.resolver_for(ctx))
        else:
            # ... and gives any other material without a figure the lowest, saying so.
            assert cards.snap_lid(opening=(80, 60), wall=2.0, depth=10.0, ctx=fit.resolver_for(
                ctx)).strain_limit == min(SNAP_STRAIN.values())
    else:
        assert cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=r).strain_limit == expected
        assert cards.snap_lid(opening=(80, 60), wall=2.0, depth=10.0, ctx=fit.resolver_for(
            ctx)).strain_limit == expected


def test_snap_lid_says_when_it_takes_the_lowest_figure_and_refuses_filled_filaments():
    # A filled PETG was given PETG's 4 % from its id; it is refused now, as snap_hook does.
    gf30 = context()
    gf30["material"] = {"id": "petg-gf30"}
    with pytest.raises(CardError, match="'petg-gf30' is a filled filament"):
        cards.snap_lid(opening=(80.0, 60.0), wall=2.0, depth=5.1, ctx=fit.resolver_for(gf30))
    with pytest.raises(CardError, match="PLA-CF is a filled filament"):
        cards.snap_lid(opening=(80.0, 60.0), wall=2.0, depth=10.0,
                       ctx=material("PLA-CF", "pla-cf"))
    # A family with no figure takes the lowest and the message says so.
    with pytest.raises(CardError, match=(
            "Hotend has no snap strain for TPU and uses the lowest it has, 2 %, guessed")):
        cards.snap_lid(opening=(80.0, 60.0), wall=2.0, depth=5.1, ctx=material("TPU", "tpu-95a"))


def test_the_snap_lid_keeps_its_strain_limits_and_calls_them_guessed():
    from hotend_fit.cards.snap_lid import STRAIN_LIMITS

    assert STRAIN_LIMITS is SNAP_STRAIN and STRAIN_LIMITS == {"PLA": 0.02, "PETG": 0.04}
    with pytest.raises(CardError) as refused:
        cards.snap_lid(opening=(80.0, 60.0), wall=2.0, depth=3.0, ctx=resolver())
    assert "2 % PLA takes (a guessed figure, not a measured one)" in str(refused.value)


@pytest.mark.parametrize(("make", "needle"), [
    (lambda r: cards.snap_hook(length=10.0, width=6.0, wall=2.0, thickness=0.79, ctx=r),
     "thinner than PLA prints; use at least 0.8 mm"),
    (lambda r: cards.snap_hook(length=10.0, width=0.79, wall=2.0, ctx=r),
     "thinner than PLA prints; use at least 0.8 mm"),
    (lambda r: cards.snap_hook(length=10.0, width=6.0, wall=0.79, ctx=r),
     "a catch wall of 0.79 mm is thinner than PLA prints; use at least 0.8 mm"),
    (lambda r: cards.snap_hook(length=0.0, width=6.0, wall=2.0, ctx=r), "must be positive"),
    (lambda r: cards.snap_hook(length=10.0, width=6.0, wall=2.0, thickness=-1, ctx=r),
     "thickness must be positive"),
    (lambda r: cards.snap_hook(length=10.0, width=19.2, wall=2.0, ctx=r),
     "more than the 20 mm its roof bridges without support; use a width of at most 19.1 mm"),
    (lambda r: cards.snap_hook(length=float("nan"), width=6.0, wall=2.0, ctx=r),
     "length must be a finite number"),
    (lambda r: cards.snap_hook(length=10.0, width=True, wall=2.0, ctx=r),
     "width must be a finite number"),
])
def test_impossible_hooks_raise_a_card_error_that_names_the_fix(make, needle):
    r = resolver()
    with pytest.raises(CardError, match=needle):
        make(r)
    assert r.declared_fits == [] and r.cards == []


@pytest.mark.parametrize("family", ["PLA", "PETG"])
@pytest.mark.parametrize("width", [0.8, 6.0, 12.0, 19.1])
@pytest.mark.parametrize("thickness", [0.8, None, 2.0])
def test_the_length_a_refusal_names_is_the_larger_minimum_rounded_up_and_is_enough(
        family, width, thickness):
    from hotend_fit.cards.snap_lid import CREST_MM, MIN_LIP_MM

    with pytest.raises(CardError) as refused:
        cards.snap_hook(length=1.0, width=width, wall=2.0, thickness=thickness,
                        ctx=material(family))
    named = needed_length(str(refused.value))
    card = cards.snap_hook(length=named, width=width, wall=2.0, thickness=thickness,
                           ctx=material(family))
    assert card.min_length == named
    rise = card.lip / math.tan(math.radians(card.lead_angle))
    lip_needed = rise + CREST_MM + card.c_latch.gap + MIN_LIP_MM
    strain_needed = math.sqrt(1.5 * card.thickness * card.undercut / card.strain_limit) \
        + rise + CREST_MM / 2
    assert named == math.ceil(max(lip_needed, strain_needed) * 10 - 1e-9) / 10
    assert card.insertion_strain <= card.strain_limit + 1e-9
    with pytest.raises(CardError, match=f"at least {named:g} mm"):
        cards.snap_hook(length=named - 0.1, width=width, wall=2.0, thickness=thickness,
                        ctx=material(family))


def test_the_hooks_edges_are_accepted():
    from hotend_fit.cards.rules import LAYER_MAX_MM

    r = resolver()
    thin = cards.snap_hook(length=8.0, width=0.8, wall=0.8, thickness=0.8, ctx=r)
    assert thin.thickness == 0.8 and thin.width == 0.8 and thin.y_crest < thin.wall
    # The default arm is the thinnest snap rail Hotend draws.
    hook = cards.snap_hook(length=10.0, width=6.0, wall=2.0, ctx=resolver())
    assert hook.thickness == 1.2 and thin.lead_angle == 45.0
    # The latch keeps at least one layer of the coarsest preset open along Z.
    assert hook.c_latch.fit_class == "loose" and hook.c_latch.gap >= LAYER_MAX_MM
    assert cards.snap_hook(length=10.0, width=19.1, wall=2.0, ctx=resolver())


def test_the_hooks_root_is_rounded_on_its_inner_side():
    from build123d import Vector

    r = resolver()
    parts, card = hooked(r)
    lid = parts["lid"]
    back, rad = card.y_arm - card.thickness, card.root_fillet
    assert rad == pytest.approx(card.thickness / 2)
    # Material in the corner the fillet fills, none beyond its curve, none on the wall side.
    assert lid.is_inside(Vector(0, back - 0.1 * rad, -0.1 * rad))
    assert not lid.is_inside(Vector(0, back - 0.9 * rad, -0.9 * rad))
    assert not lid.is_inside(Vector(0, card.y_arm + 0.05, -0.05))


# --- standoff: the screw boss with a foot ----------------------------------------------


def test_the_standoff_reuses_the_screw_boss_and_its_tables():
    r = resolver()
    post = cards.standoff(screw="M3", kind="heat_set", height=8.0, ctx=r)
    boss = cards.screw_boss(screw="M3", kind="heat_set", height=8.0, ctx=resolver())
    assert isinstance(post, cards.ScrewBoss)
    assert post.insert == boss.insert and post.insert.source.startswith("bd_warehouse HeatSetNut")
    assert post.hole_radius == pytest.approx(boss.hole_radius)
    assert post.boss_diameter == pytest.approx(boss.boss_diameter)
    assert post.screw is not None and post.screw.source == boss.screw.source


def test_the_standoffs_foot():
    fillet = posted(resolver())[1]
    assert fillet.fillet == pytest.approx(fillet.boss_diameter / 2 - fillet.hole_radius)
    assert fillet.foot_diameter == pytest.approx(fillet.boss_diameter + 2 * fillet.fillet)
    ribs = posted(resolver(), "gussets")[1]
    assert ribs.gusset_reach == pytest.approx(ribs.boss_diameter / 2)
    assert ribs.gusset_height == pytest.approx(ribs.gusset_reach)  # 45 degrees in PLA
    assert ribs.gusset_thickness >= 0.8
    assert ribs.foot_diameter == pytest.approx(2 * ribs.boss_diameter)
    plain = posted(resolver(), "plain")[1]
    assert plain.foot_diameter == plain.boss_diameter and plain.fillet is None
    # More material at the foot than the plain post, the hole unchanged.
    volumes = {base: posted(resolver(), base)[0]["base"].volume
               for base in ("fillet", "gussets", "plain")}
    assert volumes["fillet"] > volumes["plain"] and volumes["gussets"] > volumes["plain"]
    # The shortest heat-set post: the ribs' slope runs out at the post's top.
    r = resolver()
    parts, short = posted(r, "gussets", "heat_set", height=4.5)
    assert short.gusset_height == pytest.approx(short.gusset_reach)
    assert short.gusset_reach < short.height
    assert [res.status for res in fit_results(parts, r)] == ["pass"] * 3
    assert parts["base"].bounding_box().max.Z == pytest.approx(6.5)


@pytest.mark.parametrize("fillet", [0.1, 8.0])
def test_the_fillet_edges_build_and_verify(fillet):
    r = resolver()
    parts, card = posted(r, fillet=fillet)
    assert card.fillet == fillet
    assert [res.status for res in fit_results(parts, r)] == ["pass", "pass"]


@pytest.mark.parametrize(("make", "needle"), [
    (lambda r: cards.standoff(base="glue", ctx=r), "base must be one of"),
    (lambda r: cards.standoff(base="gussets", fillet=2.0, ctx=r), "leave it out"),
    (lambda r: cards.standoff(fillet=8.01, ctx=r), "at most 8 mm \\(the height\\)"),
    (lambda r: cards.standoff(fillet=0.0, ctx=r), "more than 0"),
    (lambda r: cards.standoff("M77", ctx=r), "unknown screw"),
    (lambda r: cards.standoff("M3", "glue", ctx=r), "standoff kind must be one of"),
    (lambda r: cards.standoff("M3", height=3.0, ctx=r), "too little thread"),
    (lambda r: cards.standoff("M3", "heat_set", height=2.0, ctx=r), "make the boss taller"),
    (lambda r: cards.standoff("M3", "heat_set", insert="M3-0.5-99", ctx=r),
     "unknown CNCKitchen insert"),
    (lambda r: cards.standoff("M3", "heat_set", maker="Acme", ctx=r), "unknown insert maker"),
])
def test_impossible_standoffs_raise_a_card_error_that_names_the_fix(make, needle):
    r = resolver()
    with pytest.raises(CardError, match=needle):
        make(r)
    assert r.declared_fits == [] and r.cards == []


# --- vent_grid ------------------------------------------------------------------------


def vented(r, size=(40.0, 20.0), wall=2.0, opening=2.5, pattern="slots", web=None):
    card = cards.vent_grid(size=size, wall=wall, opening=opening, pattern=pattern, web=web, ctx=r)
    plate = Box(size[0] + 20, size[1] + 20, wall, align=TOP)
    return plate, card.apply_a(plate), card


@pytest.mark.parametrize(("pattern", "count", "area"), [
    # 12 slots 2.5 mm wide on a 3.3 mm pitch in 40 mm; each a 20 mm stadium.
    ("slots", 12, 12 * (17.5 * 2.5 + math.pi * 2.5**2 / 4)),
    # Flats along X: 13 columns 2.858 mm apart in 40 mm, 5 and 6 hexagons in turn in 20 mm.
    ("hex", 71, 71 * math.sqrt(3) / 2 * 2.5**2),
])
def test_the_grid_cuts_whole_openings_and_reports_what_it_lets_through(pattern, count, area):
    r = resolver()
    plate, vented_plate, card = vented(r, pattern=pattern)
    assert card.count == count and card.open_area == pytest.approx(area)
    assert card.open_ratio == pytest.approx(area / 800.0)
    # What the solid lost is the reported open area through the wall.
    assert (plate.volume - vented_plate.volume) / 2.0 == pytest.approx(card.open_area, rel=1e-4)
    assert vented_plate.is_valid and len(vented_plate.solids()) == 1
    # Every opening lies inside `size`.
    cut = card._cut().bounding_box()
    assert cut.size.X <= 40.0 + 1e-6 and cut.size.Y <= 20.0 + 1e-6
    # A single half: no pair, nothing registered, nothing declared.
    assert card.checks() == [] and r.cards == [] and r.declarations()["cards"] == []


def material_context(family: str, identifier: str) -> dict:
    ctx = context()
    ctx["material"] = {"id": identifier, "family": family}
    return ctx


def nozzle_context(diameter: float) -> dict:
    ctx = context()
    for entry in ctx["printer"]["nozzles"]:
        entry["diameter"] = diameter
    return ctx


@pytest.mark.parametrize("pattern", ["slots", "hex"])
@pytest.mark.parametrize(("make_context", "web", "opening"), [
    (context, 0.8, 0.8),                                        # PLA on 0.4 mm: the edges
    (lambda: material_context("TPU", "tpu-95a"), 1.2, 0.8),     # TPU's thinnest wall
    (lambda: nozzle_context(0.6), 1.2, 1.2),                    # 0.6 mm nozzle: two lines
])
def test_webs_and_openings_at_the_print_rules_pass_the_engine_checks(pattern, make_context,
                                                                    web, opening):
    from hotend_fit.cards.vent_grid import print_rules

    request_context = make_context()
    r = fit.resolver_for(request_context)
    assert print_rules(r)["web"] == web and print_rules(r)["opening"] == opening
    _, vented_plate, card = vented(r, size=(12.0, 10.0), opening=opening, pattern=pattern)
    assert card.web == web  # the default is the minimum
    # The checks read the case's own nozzle and material, and the wall rule is its web.
    env = check_env({"panel": vented_plate}, r, mesh=True, request_context=request_context,
                    min_wall=web)
    assert env.ctx.printer.main_nozzle.diameter == r.calibration.nozzle_diameter
    part = NamedPart("panel", vented_plate, "#4c78a8")
    walls = min_wall(env, part)
    assert walls.status == "pass", walls.message
    assert walls.data["min_wall"] == web and walls.data["thinnest"] >= web - 1e-3
    assert small_features(env, part).status == "pass"
    # Just under either rule is refused, naming the number.
    with pytest.raises(CardError, match=f"use a web of at least {web:g} mm"):
        cards.vent_grid(size=(12, 10), wall=2, opening=opening, web=web - 0.01, pattern=pattern,
                        ctx=r)
    with pytest.raises(CardError, match=f"use at least {opening:g} mm"):
        cards.vent_grid(size=(12, 10), wall=2, opening=opening - 0.01, pattern=pattern, ctx=r)


def test_the_min_wall_check_would_catch_a_web_drawn_thinner():
    """The card refuses a thin web; the same grid drawn by hand with 0.5 mm webs fails the
    engine's `min_wall` check, so the rule the card keeps is the check's own."""
    r = resolver()
    plate = Box(30, 20, 2.0, align=TOP)
    for x in range(-5, 6):
        plate -= Pos(x * 2.5, 0, -1) * Box(2.0, 10.0, 3.0)
    env = check_env({"panel": plate}, r, mesh=True)
    assert min_wall(env, NamedPart("panel", plate, "#4c78a8")).status == "fail"


@pytest.mark.parametrize(("make", "needle"), [
    (lambda r: cards.vent_grid(size=(2.0, 20.0), wall=2.0, opening=2.5, ctx=r),
     "holds no whole opening; make it at least 2.5 x 2.5 mm"),
    (lambda r: cards.vent_grid(size=(20.0, 2.0), wall=2.0, opening=2.5, pattern="hex", ctx=r),
     "holds no whole opening"),
    (lambda r: cards.vent_grid(size=(200.0, 200.0), wall=2.0, opening=0.8, pattern="hex",
                               ctx=r), "more than the 400 one card cuts"),
    (lambda r: cards.vent_grid(size=(20.0, 20.0), wall=2.0, opening=2.5, pattern="round",
                               ctx=r), "pattern must be one of"),
    (lambda r: cards.vent_grid(size=20.0, wall=2.0, opening=2.5, ctx=r), "size must be"),
    (lambda r: cards.vent_grid(size=(20.0, 20.0), wall=0.0, opening=2.5, ctx=r),
     "must be positive"),
])
def test_impossible_grids_raise_a_card_error_that_names_the_fix(make, needle):
    with pytest.raises(CardError, match=needle):
        make(resolver())


def test_the_grid_goes_on_a_flat_face_of_the_wall_it_was_told():
    r = resolver()
    plate = Box(60, 40, 2.0, align=TOP)
    card = cards.vent_grid(size=(40.0, 20.0), wall=2.0, opening=2.5, ctx=r)
    with pytest.raises(CardError, match="is not on a flat face"):
        card.apply_a(plate, at=Pos(0, 0, 5))           # in the air above the plate
    with pytest.raises(CardError, match="is not on a flat face"):
        card.apply_a(plate, at=Pos(15, 0, 0))          # runs off the plate's edge
    with pytest.raises(CardError, match="needs air behind"):
        card.apply_a(Box(60, 40, 3.0, align=TOP))      # the wall is thicker than 2 mm
    with pytest.raises(CardError, match="needs air in front"):
        card.apply_a(plate + Pos(0, 0, 0) * Box(10, 10, 4, align=BOTTOM))
    # The wall of an upright face works with the card turned onto it.
    upright = Pos(0, 1, 0) * Box(60, 2.0, 40)
    turned = card.apply_a(upright, at=Plane.XZ)
    assert turned.volume < upright.volume and len(turned.solids()) == 1
    with pytest.raises(CardError, match="single half"):
        card.apply_b(plate)


def test_a_single_half_card_has_a_flat_coupon_and_is_never_restored():
    r = resolver()
    _, _, card = vented(r, size=(60.0, 40.0), pattern="hex")
    gauge = card.gauge_set()
    assert list(gauge.parts) == ["gauge_wall"] and gauge.fits == [] and gauge.dimensions == []
    (coupon,) = gauge.parts.values()
    assert coupon.bounding_box().min.Z == pytest.approx(0.0, abs=1e-6)
    assert gauge.size[2] == pytest.approx(2.0) and max(gauge.size) < 25.0
    assert coupon.is_valid and len(coupon.solids()) == 1
    entry = {"card": "vent_grid", "name": "vent_grid_1", "args": card._args(),
             "frames": {"a": None, "b": None}}
    (problem,) = restore_cards(resolver(), [entry])
    assert "single half and makes no fit to verify or gauge" in problem


# --- port_cutout ----------------------------------------------------------------------


def wall_in_front(feature, thickness=2.0, gap=0.0):
    """A slab `thickness` thick right in front of a -y face feature, `gap` from the face."""
    center = feature.center
    return Pos(center[0], center[1] - gap - thickness / 2, center[2]) * Box(30, thickness, 16)


def test_the_opening_is_the_features_outline_grown_by_the_resolvers_clearance():
    r = resolver()
    card = cards.port_cutout("sample_phone", "usb_c", wall=2.0, ctx=r)
    phone = r.components["sample_phone"]
    assert "usb_c" in phone.used_features
    assert card.clearance in phone.clearances and card.clearance.fit_class == "loose"
    assert card.clearance.printed_peg is False
    # Only the printed side is compensated: the target plus this printer's hole offset.
    assert card.clearance.gap == pytest.approx(
        r.clearance("loose", 9.0, printed_peg=False).gap)
    assert card.size == pytest.approx((9.0 + 2 * card.clearance.gap, 3.2 + 2 * card.clearance.gap))
    # The clearance is the component's: covered, so fit_pairs reports nothing loose.
    assert id(card.clearance) in r.covered_clearances()
    slab = wall_in_front(card.feature)
    holed = card.apply_a(slab)
    assert holed.is_valid and len(holed.solids()) == 1
    # The maker's keep-out (13 x 10.6, R5) is cut as stated, larger than the opening.
    keep_out = card.feature._keep_out(10.0, 1.0)
    assert common_volume(holed, keep_out) == pytest.approx(0.0, abs=1e-6)
    assert slab.volume - holed.volume == pytest.approx(common_volume(slab, keep_out), rel=1e-5)


def test_an_opening_without_a_stated_keep_out_and_the_fit_classes():
    r = resolver()
    loose = cards.port_cutout("sample_phone", "side_button", wall=2.0, ctx=r)
    snug = cards.port_cutout("sample_phone", "side_button", wall=2.0, fit="snug", ctx=r)
    assert not loose.feature.keep_outs
    assert loose.size[0] > snug.size[0] > 14.0
    # A wall 2 mm thick in front of the button, which stands 0.6 mm proud of the side.
    slab = Pos(40.6 + 1.0, 10.0, 5.0) * Box(2.0, 30, 12)
    holed = loose.apply_a(slab)
    removed = slab.volume - holed.volume
    assert removed == pytest.approx(loose.size[0] * loose.size[1] * 2.0, rel=0.02)


@pytest.mark.parametrize("flare", [0.0, 30.0, 45.0, 59.9])
def test_the_flare_widens_the_opening_outside_the_face(flare):
    r = resolver()
    card = cards.port_cutout("sample_phone", "bottom_mic_1", wall=2.0, flare=flare, ctx=r)
    assert card.widening == pytest.approx(card.length * math.tan(math.radians(flare)))
    cut = card._cut()
    outer = cut & (Pos(-18.0, -65.0 - card.length + 0.25, 4.0) * Box(400, 0.5, 400))
    inner = cut & (Pos(-18.0, -65.0 + 0.25, 4.0) * Box(400, 0.5, 400))
    assert outer.volume >= inner.volume - 1e-6
    if flare >= 45.0:
        assert outer.volume > 2 * inner.volume
    slab = Pos(-18.0, -66.0, 4.0) * Box(30, 2.0, 12)
    holed = card.apply_a(slab)
    assert holed.is_valid and len(holed.solids()) == 1


@pytest.mark.parametrize("feature", ["usb_c", "bottom_mic_1"])
@pytest.mark.parametrize("flare", [0.0, 30.0, 59.9])
def test_the_cards_own_cut_leaves_no_thin_wall(feature, flare):
    """On its coupon, where nothing else is cut, a flared opening and the maker's keep-out
    it widens from leave no wall thinner than the check allows: the flare grows from the
    outline that holds the keep-out, so their walls never cross at a slant."""
    r = resolver()
    card = cards.port_cutout("sample_phone", feature, wall=2.4, flare=flare, ctx=r)
    (coupon,) = card.gauge_set().parts.values()
    env = check_env({"coupon": coupon}, r, mesh=True)
    result = min_wall(env, NamedPart("coupon", coupon, "#4c78a8"))
    assert result.status == "pass", result.message


def test_the_steepest_flare_is_the_min_wall_checks_own_angle():
    from hotend_engine.checks.min_wall import OPPOSING_COS
    from hotend_fit.cards.port_cutout import MAX_FLARE_DEG

    assert 90.0 - MAX_FLARE_DEG == pytest.approx(math.degrees(math.acos(-OPPOSING_COS)), abs=0.01)
    # Drawn by hand at 60 degrees, the opening's rim is the knife edge the check fails.
    r = resolver()
    card = cards.port_cutout("sample_phone", "usb_c", wall=2.4, flare=59.9, ctx=r)
    from hotend_fit.components import _flared

    steep = _flared([card._flare_outline()], card.inward, card.length,
                    math.tan(math.radians(61.0)))
    holed = card._coupon_turn() * ((card._hosts()[0]) - card._place() * steep)
    env = check_env({"coupon": holed}, r, mesh=True)
    assert min_wall(env, NamedPart("coupon", holed, "#4c78a8")).status == "fail"


def test_the_coupon_lies_flat_with_the_opening_through_it():
    r = resolver()
    card = cards.port_cutout("sample_phone", "usb_c", wall=2.4, flare=30.0, ctx=r)
    issued = len(r.issued)
    gauge = card.gauge_set()
    assert len(r.issued) == issued  # the coupon takes the card's own clearance
    (coupon,) = gauge.parts.values()
    assert gauge.size[2] == pytest.approx(2.4) and coupon.is_valid
    assert len(coupon.solids()) == 1 and coupon.faces().filter_by(Plane.XY)


@pytest.mark.parametrize(("make", "needle"), [
    (lambda r: cards.port_cutout("no_such_phone", "usb_c", wall=2.0, ctx=r), "no_such_phone"),
    (lambda r: cards.port_cutout("sample_phone", "lightning", wall=2.0, ctx=r), "lightning"),
    (lambda r: cards.port_cutout("sample_phone", "back_area_plateau", wall=2.0, ctx=r),
     r"\(area\) has no outline"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=2.0, fit="press", ctx=r),
     "fit must be one of loose, slide, snug"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=0.0, ctx=r), "wall must be"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=1000.01, ctx=r),
     "wall must be at most 1000 mm"),
    (lambda r: cards.port_cutout("sample_phone", ["usb_c"], wall=2.0, ctx=r),
     "component and feature must be names"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=2.0, flare=60.0, ctx=r),
     "less than 60 degrees"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=2.0, flare=-1.0, ctx=r),
     "flare must be 0 or more"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=2.0, inward=100.01, ctx=r),
     "inward must be 0 to 100 mm"),
])
def test_impossible_openings_raise_a_card_error_that_names_the_fix(make, needle):
    r = resolver()
    with pytest.raises(CardError, match=needle):
        make(r)
    phone = r.components.get("sample_phone")
    assert phone is None or not phone.used_features


def test_the_openings_edges_are_accepted_and_apply():
    # The cut reaches the wall and 0.5 mm on; its length may be 1000 mm (Feature's limit).
    slab = Pos(0, -66.0, 5.0) * Box(30, 2.0, 14)
    longest = cards.port_cutout("sample_phone", "usb_c", wall=999.5, inward=100.0, ctx=resolver())
    assert longest.length == pytest.approx(1000.0)
    assert longest.apply_a(slab).is_valid
    with pytest.raises(CardError, match="reaches past the 1000 mm .* use at most 999.5 mm"):
        cards.port_cutout("sample_phone", "usb_c", wall=999.51, ctx=resolver())
    shortest = cards.port_cutout("sample_phone", "usb_c", wall=0.01, inward=0.0, ctx=resolver())
    assert shortest.length == pytest.approx(0.51)
    # A proud button reaches its proud length further: its limit is lower by that.
    with pytest.raises(CardError, match="use at most 998.9 mm"):
        cards.port_cutout("sample_phone", "side_button", wall=999.5, ctx=resolver())


# --- review round: what the docstrings promise, measured on the solids --------------------


def docstring_example(card: type) -> str:
    """The indented example lines at the top of a card's docstring."""
    import inspect
    import textwrap

    blocks = inspect.getdoc(card).split("\n\n")
    example = next(block for block in blocks
                   if all(line.startswith("    ") for line in block.splitlines()))
    return textwrap.dedent(example)


def centred_box(width=80.0, depth=60.0, height=30.0, wall=2.0):
    box = Box(width + 2 * wall, depth + 2 * wall, height, align=BOTTOM) - Pos(0, 0, wall) * Box(
        width, depth, height, align=BOTTOM)
    lid = Pos(0, 0, height) * Box(width + 2 * wall, depth + 2 * wall, 2.0, align=BOTTOM)
    return box, lid


@pytest.mark.parametrize("name", list(cards.CARDS))
def test_every_cards_docstring_example_builds_on_a_centred_box_and_passes_the_checks(name):
    """The example a model copies must work as written on the obvious host: a box centred on
    the origin, its inner walls at x = +/-40 and y = +/-30, its rim at z = 30."""
    from build123d import Plane, Rot

    r = resolver()
    box, lid = centred_box()
    floor = 2.0
    block = Box(30, 30, 10, align=TOP)
    namespace = {
        "cards": cards, "ctx": r, "Pos": Pos, "Rot": Rot, "Plane": Plane,
        "box": box, "lid": lid, "height": 30.0, "h": 30.0,
        # peg_hole and screw_boss: a base block and a cover on it, at the origin.
        "base": block, "cover": Box(30, 30, 3, align=BOTTOM), "x": 0.0, "y": 0.0,
        "top_of_base": 0.0, "floor": floor - 8.0,
        # standoff: a floor and a plate 6 mm above it.
        "plate": Pos(0, 0, floor) * Box(30, 30, 1.6, align=BOTTOM),
        # vent_grid: the box itself, -Y face 32 mm out; port_cutout: a wall in front of the
        # phone's USB-C port, where the phone sits at the origin.
        "case": Pos(0, -65 - 1.0, 5) * Box(30, 2, 14),
    }
    if name == "vent_grid":
        # A closed box 80 x 60 x 40 centred on the origin: its -Y face is 30 mm out.
        namespace["case"] = Box(80, 60, 40) - Box(76, 56, 36)
    if name == "standoff":
        namespace["base"] = Pos(0, 0, -6) * Box(30, 30, 2, align=TOP)
        namespace["floor"] = -6.0
        namespace["plate"] = Box(30, 30, 1.6, align=BOTTOM)
    if name == "screw_boss":
        namespace["base"] = Pos(0, 0, -8) * Box(30, 30, 2, align=TOP)
        namespace["floor"] = -8.0
        namespace["lid"] = Box(30, 30, 2.4, align=BOTTOM)
    if name == "spring_lip":
        # A box around the sample phone with the room of a hold pocket cut from it.
        from types import SimpleNamespace

        from hotend_fit.components import use_component

        pocket = use_component(r, "sample_phone").reference.pocket("hold", ctx=r, name="phone")
        namespace["pocket"] = pocket
        namespace["case"] = pocket.cut(Pos(0, 0, -1.6) * Box(84, 134, 14, align=BOTTOM))
        namespace["p"] = SimpleNamespace(wall=1.6, cut_depth=9.0)
    if name == "port_cutout":
        namespace["phone"] = None
        example = docstring_example(cards.CARDS[name]).replace(
            'phone = ctx.component("sample_phone")\n', "")
    else:
        example = docstring_example(cards.CARDS[name])
    import ast

    exec(example, namespace)  # noqa: S102 - the card's own docstring
    assigned = {node.targets[0].id for node in ast.parse(example).body
                if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)}
    built = {key: namespace[key] for key in ("box", "lid", "base", "cover", "plate", "case")
             if key in assigned}
    assert built, example
    results = run_checks(check_env(built, r, mesh=False, only=SOLID_CHECKS + ("fit_pairs",)))
    assert [(res.id, res.part, res.message[:120]) for res in results
            if res.status == "fail"] == []
    if cards.CARDS[name].half_b is not None:
        assert [res for res in results if res.data.get("kind") == "joint"
                and res.status == "pass"]


@pytest.mark.parametrize(("size", "segments"), [(20.0, 1), (20.1, 2), (40.8, 2), (41.6, 3), (50.0, 3)])
def test_long_slots_are_split_into_bridges_of_at_most_20_mm(size, segments):
    from hotend_fit.cards.rules import BRIDGE_MAX_MM

    r = resolver()
    plate, holed, card = vented(r, size=(20.0, size))
    assert card.segments == segments and card.slot_length <= BRIDGE_MAX_MM + 1e-9
    assert card.count == 6 * segments
    assert (plate.volume - holed.volume) / 2.0 == pytest.approx(card.open_area, rel=1e-4)
    # Measured on the cut: the slots of one column are one web apart (the tie), and the
    # column fills the grid's height exactly.
    cut = card._cut()
    assert cut.bounding_box().size.Y == pytest.approx(size, abs=1e-6)
    first = min(solid.bounding_box().center().X for solid in cut.solids())
    column = sorted((solid.bounding_box() for solid in cut.solids()
                     if abs(solid.bounding_box().center().X - first) < 1e-6),
                    key=lambda box: box.min.Y)
    assert len(column) == segments
    for low, high in itertools.pairwise(column):
        assert high.min.Y - low.max.Y == pytest.approx(card.web, abs=1e-6)


def test_a_grid_too_short_for_two_rows_of_slots_keeps_one_row_of_20_mm():
    """20 mm < height < two slots and a tie: one centred row of 20 mm slots, as before the
    split (5 slots of 8 mm in 60 x 20.5 mm with 5 mm webs)."""
    r = resolver()
    plate, holed, card = vented(r, size=(60.0, 20.5), opening=8.0, web=5.0)
    assert card.segments == 1 and card.slot_length == 20.0 and card.count == 5
    cut = card._cut().bounding_box()
    assert cut.size.Y == pytest.approx(20.0) and (cut.min.Y + cut.max.Y) / 2 == pytest.approx(0)
    assert (plate.volume - holed.volume) / 2.0 == pytest.approx(card.open_area, rel=1e-4)


def test_every_screws_named_minimum_boss_height_is_accepted():
    from hotend_fit.cards import standards

    for screw in standards.screw_designations():
        with pytest.raises(CardError, match="too little thread") as refused:
            cards.screw_boss(screw, height=1.0, ctx=resolver())
        named = needed_length(str(refused.value))
        assert cards.screw_boss(screw, height=named, ctx=resolver()).height == named, screw


def _named_value_cases():
    """(label, make(r, value...), the values that provoke the refusal): every refusal of the
    seven cards that names a value to use (at least, at most, use a ... of), provoked."""
    from hotend_fit.cards import standards

    def vent(size=(40.0, 20.0), wall=2.0, opening=2.5, pattern="slots", web=None):
        return lambda r: cards.vent_grid(size=size, wall=wall, opening=opening,
                                         pattern=pattern, web=web, ctx=r)

    cases = [
        ("vent web", lambda v: vent(web=v), [0.1]),
        ("vent opening", lambda v: vent(opening=v), [0.1]),
        ("vent slot opening", lambda v: vent(opening=v, size=(60.0, 20.0)), [9.0]),
        ("vent hex opening", lambda v: vent(opening=v, pattern="hex", size=(200.0, 200.0)),
         [40.0]),
        ("hook arm", lambda v: lambda r: cards.snap_hook(10.0, 6.0, 2.0, thickness=v, ctx=r),
         [0.1]),
        ("hook width small", lambda v: lambda r: cards.snap_hook(10.0, v, 2.0, ctx=r), [0.1]),
        ("hook width large", lambda v: lambda r: cards.snap_hook(10.0, v, 2.0, ctx=r), [30.0]),
        ("hook wall", lambda v: lambda r: cards.snap_hook(10.0, 6.0, v, ctx=r), [0.1]),
        ("lid wall", lambda v: lambda r: cards.snap_lid((80.0, 60.0), v, ctx=r), [0.3]),
        ("lid short side", lambda v: lambda r: cards.snap_lid((80.0, v), 2.0, ctx=r), [3.0]),
        ("lid short side turned", lambda v: lambda r: cards.snap_lid((v, 60.0), 2.0, ctx=r),
         [3.0]),
        ("peg diameter", lambda v: lambda r: cards.peg_hole(v, 10.0, ctx=r), [0.5]),
        ("standoff fillet", lambda v: lambda r: cards.standoff(height=4.0, fillet=v, ctx=r),
         [5.0]),
        ("port wall", lambda v: lambda r: cards.port_cutout("sample_phone", "usb_c", wall=v,
                                                            ctx=r), [999.9]),
        ("port inward", lambda v: lambda r: cards.port_cutout("sample_phone", "usb_c",
                                                              wall=2.0, inward=v, ctx=r),
         [500.0]),
    ]
    for depth in (0.5, 1.0, 2.0, 3.0, 4.0, 5.0):
        cases.append((f"lid depth {depth}",
                      lambda v: lambda r: cards.snap_lid((80.0, 60.0), 2.0, depth=v, ctx=r),
                      [depth]))
    for length in (1.0, 3.0):
        for thickness in (None, 2.0):
            cases.append((f"hook length {length} t {thickness}",
                          lambda v, t=thickness: lambda r: cards.snap_hook(v, 6.0, 2.0,
                                                                           thickness=t, ctx=r),
                          [length]))
    for diameter in (3.0, 3.33333, 7.77777):
        cases.append((f"peg length d {diameter}",
                      lambda v, d=diameter: lambda r: cards.peg_hole(d, v, ctx=r), [0.1]))
    for opening in (2.5, 3.0, 3.33333, 4.0, 7.0, 8.0):
        for pattern in ("slots", "hex"):
            cases.append((f"vent size {pattern} {opening}",
                          lambda x, y, o=opening, pt=pattern: vent(size=(x, y), opening=o,
                                                                   pattern=pt),
                          [1.0, 1.0]))
    for screw in standards.screw_designations():
        for card in (cards.screw_boss, cards.standoff):
            cases.append((f"{card.__name__} {screw} self_tap",
                          lambda v, s=screw, c=card: lambda r: c(s, height=v, ctx=r), [0.5]))
    for maker in standards.INSERT_MAKERS:
        for screw in standards.screw_designations():
            try:
                inserts = standards.heat_set_inserts(screw, maker)
            except CardError:
                continue
            for spec in inserts:
                for card in (cards.screw_boss, cards.standoff):
                    cases.append((
                        f"{card.__name__} {maker} {spec.size}",
                        lambda v, s=screw, m=maker, i=spec.size, c=card: lambda r: c(
                            s, "heat_set", height=v, insert=i, maker=m, ctx=r),
                        [spec.length]))
    return cases


NAMED = re.compile(r"(?:at least|at most|more than|"
                   r"0 to) (\d+(?:\.\d+)?)(?: x (\d+(?:\.\d+)?))?")


def _sentence(message: str) -> str:
    return re.sub(r"\d+(?:\.\d+)?", "#", message)


@pytest.mark.parametrize(("label", "make", "values"), _named_value_cases(),
                         ids=[case[0] for case in _named_value_cases()])
def test_a_value_a_refusal_names_is_accepted_when_given_back(label, make, values):
    """Each refusal that names a value is provoked; the value it names, typed back as it
    is printed, is accepted, or at least not refused with the same sentence."""
    r = resolver()
    try:
        make(*values)(r)
    except CardError as exc:
        refused = str(exc)
    else:
        pytest.fail(f"{label}: {values} is accepted: nothing provoked")
    found = NAMED.findall(refused)
    if not found:
        assert not re.search(r"\b(at least|at most|use a)\b.*\d", refused), refused
        return
    named = [float(v) for v in found[-1] if v]
    try:
        make(*named)(resolver())
    except CardError as again:
        assert _sentence(str(again)) != _sentence(refused), (label, refused, str(again))


def test_the_web_is_never_thinner_than_the_nozzle():
    """`print_rules`: the web is the material's thinnest wall, but at least two nozzles wide
    (two extrusion lines, the wall the core holds the `min_wall` check to)."""
    from types import SimpleNamespace

    from hotend_fit.cards.rules import print_rules

    def rules(nozzle, thinnest):
        return print_rules(SimpleNamespace(
            calibration=SimpleNamespace(nozzle_diameter=nozzle),
            material=SimpleNamespace(wall_mm=(thinnest, 3.0))))

    assert rules(0.8, 0.5) == {"web": 1.6, "opening": 1.6, "nozzle": 0.8}
    assert rules(0.4, 0.5)["web"] == 0.8
    assert rules(0.4, 1.2)["web"] == 1.2  # TPU's thinnest wall is above two lines
    # Through a card: a 0.8 mm nozzle with PLA draws webs of two lines, 1.6 mm.
    assert cards.vent_grid(size=(40.0, 20.0), wall=2.0, opening=2.5, ctx=nozzle(0.8)).web == 1.6
    # And `ctx.fit.thinnest_wall` gives a model the same number.
    assert nozzle(0.8).thinnest_wall == 1.6 and nozzle(0.4).thinnest_wall == 0.8


def _doctored(monkeypatch, card_class, **changes):
    """Make `card_class` resolve some of its clearances doctored: {key: {field: value}}."""
    import dataclasses

    original = card_class._clearance

    def clearance(self, shared, key, *args, **options):
        found = original(self, shared, key, *args, **options)
        return dataclasses.replace(found, **changes[key]) if key in changes else found

    monkeypatch.setattr(card_class, "_clearance", clearance)


def test_the_guard_refusals_are_reached_with_a_doctored_calibration(monkeypatch):
    """The refusals no calibration Hotend writes can reach, reached with doctored gaps: each
    says what is wrong and what to do."""
    from hotend_fit.cards.snap_hook import SnapHook
    from hotend_fit.cards.snap_lid import SnapLid

    with monkeypatch.context() as m:
        _doctored(m, SnapHook, latch={"gap": 0.1})
        with pytest.raises(CardError, match=r"latch gap of 0.10 mm, less than one 0.24 mm "
                                            r"layer; check the printer's calibration"):
            cards.snap_hook(length=10.0, width=6.0, wall=2.0, ctx=resolver())
    with monkeypatch.context() as m:
        _doctored(m, SnapHook, snap={"gap": 1.0})
        with pytest.raises(CardError, match="leaves no snap undercut to build"):
            cards.snap_hook(length=10.0, width=6.0, wall=2.0, ctx=resolver())
    with monkeypatch.context() as m:
        _doctored(m, SnapLid, snap={"gap": 1.0})
        with pytest.raises(CardError, match="leaves no snap undercut to build"):
            cards.snap_lid(opening=(80.0, 60.0), wall=2.0, ctx=resolver())
    with monkeypatch.context() as m:
        # No undercut to ride over (target 0): no strain, so a short arm meets the wall rule.
        _doctored(m, SnapHook, snap={"target": 0.0})
        with pytest.raises(CardError, match=r"a hook arm 1 mm long leaves no wall above its "
                                            r"catch window; use a length of at least"):
            cards.snap_hook(length=1.0, width=6.0, wall=2.0, ctx=resolver())


def test_the_print_rule_numbers_are_those_of_the_settings_data():
    import tomllib

    from hotend_fit.cards import rules

    data = Path(__file__).resolve().parents[3] / "crates/hotend-settings/data"
    supports = tomllib.loads((data / "print-rules.toml").read_text("utf-8"))["supports"]
    assert rules.BRIDGE_MAX_MM == supports["bridge_max_mm"]
    assert rules.HOLE_CEILING_MAX_MM == supports["hole_max_mm"]
    intents = tomllib.loads((data / "intents.toml").read_text("utf-8"))["intent"]
    layers = [float(item["process"].rsplit("-", 1)[1].removesuffix("mm")) for item in intents]
    assert rules.LAYER_MAX_MM == max(layers)
    assert rules.MAX_SIZE_MM == fit.MAX_NOMINAL_MM
    # The module says where each number is copied from.
    assert "copied from" in rules.__doc__ and "read from" not in rules.__doc__


def test_vent_roofs_print_with_y_up():
    r = resolver()
    with pytest.raises(CardError, match="round ends wider than the 8 mm"):
        cards.vent_grid(size=(40, 20), wall=2, opening=8.1, ctx=r)
    with pytest.raises(CardError, match="flat roof longer than the 20 mm bridge"):
        cards.vent_grid(size=(200, 200), wall=2, opening=34.7, pattern="hex", ctx=r)
    hexes = cards.vent_grid(size=(40, 20), wall=2, opening=2.5, pattern="hex", ctx=r)
    # Flats along X: every hexagon has faces whose normals point straight up and down.
    from build123d import Axis

    walls = [face for face in hexes._cut().faces() if abs(face.normal_at().Z) < 1e-6]
    ups = [face for face in walls if abs(abs(face.normal_at().Y) - 1.0) < 1e-6]
    assert len(ups) == 2 * hexes.count
    assert hexes._cut().faces().filter_by(Axis.Y)


@pytest.mark.parametrize("pattern", ["slots", "hex"])
def test_the_grid_is_centred_on_its_frame_and_neighbours_are_one_web_apart(pattern):
    from OCP.BRepExtrema import BRepExtrema_DistShapeShape

    r = resolver()
    card = cards.vent_grid(size=(40.0, 20.0), wall=2.0, opening=2.5, pattern=pattern,
                           web=1.0, ctx=r)
    cut = card._cut()
    box = cut.bounding_box()
    assert (box.min.X + box.max.X) / 2 == pytest.approx(0.0, abs=1e-6)
    assert (box.min.Y + box.max.Y) / 2 == pytest.approx(0.0, abs=1e-6)
    solids = sorted(cut.solids(), key=lambda s: (round(s.center().X, 3), round(s.center().Y, 3)))
    nearest = min(
        BRepExtrema_DistShapeShape(a.wrapped, b.wrapped).Value()
        for i, a in enumerate(solids) for b in solids[i + 1:])
    assert nearest == pytest.approx(1.0, abs=1e-6)


def test_the_opening_limit_is_counted_before_any_opening_is_listed():
    import time

    r = resolver()
    started = time.perf_counter()
    for pattern in ("slots", "hex"):
        with pytest.raises(CardError, match="more than the 400 one card cuts"):
            cards.vent_grid(size=(999.0, 999.0), wall=2.0, opening=0.8, pattern=pattern, ctx=r)
    assert time.perf_counter() - started < 2.0


@pytest.mark.parametrize(("make", "needle"), [
    (lambda r: cards.vent_grid(size=(20.0, float("inf")), wall=2.0, opening=2.5, ctx=r),
     "size_y must be a finite number"),
    (lambda r: cards.vent_grid(size=(20.0, 20.0), wall=2.0, opening=2.5, web=float("nan"),
                               ctx=r), "web must be a finite number"),
    (lambda r: cards.standoff(height=float("nan"), ctx=r), "height must be a finite number"),
    (lambda r: cards.standoff(plate=True, ctx=r), "plate must be a finite number"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=float("inf"), ctx=r),
     "wall must be a finite number"),
    (lambda r: cards.port_cutout("sample_phone", "usb_c", wall=2.0, flare="30", ctx=r),
     "flare must be a finite number in degrees"),
    # Too large for a float, or larger than the fit resolver takes, names the argument.
    (lambda r: cards.vent_grid(size=(10**400, 20.0), wall=2.0, opening=2.5, ctx=r),
     "size_x must be a finite number"),
    (lambda r: cards.vent_grid(size=(1.7e308, 20.0), wall=2.0, opening=2.5, ctx=r),
     "size_x must be at most 1000 mm"),
    (lambda r: cards.snap_hook(length=10.0, width=6.0, wall=1e12, ctx=r),
     "wall must be at most 1000 mm"),
    (lambda r: cards.snap_hook(length=10.0, width=2000.0, wall=2.0, ctx=r),
     "width must be at most 1000 mm"),
    (lambda r: cards.standoff(height=1e12, ctx=r), "height must be at most 1000 mm"),
    # None is refused where the argument is required.
    (lambda r: cards.vent_grid(size=(40.0, 20.0), wall=None, opening=2.5, ctx=r),
     "wall must be given"),
    (lambda r: cards.vent_grid(size=(None, 20.0), wall=2.0, opening=2.5, ctx=r),
     "size_x must be given"),
    (lambda r: cards.snap_lid(opening=(80.0, 60.0), wall=float("inf"), ctx=r),
     "wall must be a finite number"),
    (lambda r: cards.snap_lid(opening=(80.0, 60.0), wall=2.0, depth=float("inf"), ctx=r),
     "depth must be a finite number"),
    (lambda r: cards.snap_lid(opening=(float("nan"), 60.0), wall=2.0, ctx=r),
     "opening_x must be a finite number"),
])
def test_arguments_must_be_finite_numbers(make, needle):
    with pytest.raises(CardError, match=needle):
        make(resolver())


def test_any_real_number_is_taken_numpy_too():
    import numpy as np

    r = resolver()
    f32, i64 = np.float32, np.int64
    assert cards.vent_grid(size=(f32(40), i64(20)), wall=f32(2), opening=f32(2.5), ctx=r).count
    assert cards.snap_hook(length=i64(10), width=f32(6), wall=f32(2), ctx=r).length == 10
    assert cards.standoff(height=f32(8), plate=f32(2.4), ctx=r).height == 8
    assert cards.snap_lid(opening=(i64(80), f32(60)), wall=f32(2), depth=i64(8), ctx=r)
    assert cards.port_cutout("sample_phone", "usb_c", wall=f32(2), flare=i64(30), ctx=r)
    assert cards.peg_hole(diameter=f32(5), length=i64(6), ctx=r)
    assert cards.screw_boss("M3", height=f32(8), plate=f32(2.4), ctx=r)
    # Optional arguments may be None.
    assert cards.snap_hook(length=10, width=6, wall=2, thickness=None, ctx=r).thickness == 1.2


def test_the_standoffs_foot_and_ribs_measured_on_the_solid():
    for base in ("fillet", "gussets"):
        r = resolver()
        parts, card = posted(r, base)
        post = parts["base"]
        floor_top = 2.0
        sliver = post & (Pos(0, 0, floor_top) * Box(40, 40, 0.01, align=BOTTOM))
        width = sliver.bounding_box().size.X
        if base == "fillet":
            # A fillet meets the floor at its full radius (less what 0.01 mm of rise takes) ...
            assert width == pytest.approx(card.foot_diameter, abs=2 * math.sqrt(
                2 * card.fillet * 0.01) + 1e-3)
            # ... and is concave: at half its radius up it has come in to r + R (1 - 0.866),
            # where a plain disc would still be r + R wide.
            half = card.fillet / 2
            at_half = post & (Pos(0, 0, floor_top + half) * Box(40, 40, 0.01, align=BOTTOM))
            expected = 2 * (card.boss_diameter / 2 + card.fillet * (1 - math.sqrt(3) / 2))
            assert at_half.bounding_box().size.X == pytest.approx(expected, abs=0.02)
        else:
            assert width == pytest.approx(card.foot_diameter, abs=1e-3)
            radius = card.boss_diameter / 2
            ring = Pos(0, 0, floor_top + 0.2) * (
                Cylinder(radius + 0.9 * card.gusset_reach, 0.01, align=BOTTOM)
                - Cylinder(radius + 0.1, 0.01, align=BOTTOM))
            assert len((post & ring).solids()) == 4


@pytest.mark.parametrize("fit_class", ["loose", "slide", "snug"])
def test_the_opening_cut_is_its_size_through_the_wall(fit_class):
    r = resolver()
    card = cards.port_cutout("sample_phone", "side_button", wall=2.0, fit=fit_class, ctx=r)
    slab = Pos(40.6 + 1.0, 10.0, 5.0) * Box(2.0, 30, 12)
    card.apply_a(slab)
    # A button on +X: across Y and Z the opening is its size; along X the wall's 2 mm.
    assert card.cut_extent[1] == pytest.approx(card.size[0], abs=0.01)
    assert card.cut_extent[2] == pytest.approx(card.size[1], abs=0.01)
    assert card.cut_extent[0] == pytest.approx(2.0, abs=1e-6)


def test_a_flared_opening_is_wider_at_the_outer_face_by_the_flare():
    r = resolver()
    card = cards.port_cutout("sample_phone", "side_button", wall=2.0, flare=30.0, ctx=r)
    slab = Pos(40.6 + 1.0, 10.0, 5.0) * Box(2.0, 30, 12)
    card.apply_a(slab)
    # The flare starts at the side of the phone (x = 40); the slab's outer face is 2.6 mm out.
    widening = 2.6 * math.tan(math.radians(30.0))
    assert card.cut_extent[1] == pytest.approx(card.size[0] + 2 * widening, abs=0.05)


def test_an_opening_that_removes_nothing_or_leaves_a_skin_is_refused():
    r = resolver()
    card = cards.port_cutout("sample_phone", "side_button", wall=2.0, ctx=r)
    with pytest.raises(CardError, match="removes nothing"):
        card.apply_a(Pos(0, 80, 5) * Box(2.0, 30, 12))
    thick = Pos(40.6 + 2.5, 10.0, 5.0) * Box(5.0, 30, 12)
    with pytest.raises(CardError, match="does not go through: the part is thicker than 2 mm"):
        cards.port_cutout("sample_phone", "side_button", wall=2.0, ctx=r).apply_a(thick)


def test_a_contract_that_names_the_card_under_the_standoff_kind_gets_a_hint():
    from pydantic import ValidationError

    from hotend_fit.contract import parse_contract

    raw = {"protocol": 0, "name": "box", "parts": ["box", "lid"], "requirements": [
        {"id": "posts", "kind": "standoff", "card": "standoff", "between": ["box", "lid"],
         "fit_class": "thread_tap", "provenance": "standard"}]}
    with pytest.raises(ValidationError, match="write kind 'fit' with card 'standoff'"):
        parse_contract(raw)
    raw["requirements"][0]["kind"] = "fit"
    assert parse_contract(raw).requirements[0].card == "standoff"


# --- the listing ------------------------------------------------------------------------


def test_every_card_is_listed_with_its_halves_and_documents_every_argument():
    listing = {entry["name"]: entry for entry in cards.list_cards()}
    assert list(listing) == ["snap_lid", "peg_hole", "screw_boss", "snap_hook", "standoff",
                             "vent_grid", "port_cutout", "spring_lip"]
    assert listing["spring_lip"]["ports"] == ["wall"] and listing["spring_lip"]["half_b"] is None
    assert listing["vent_grid"]["ports"] == ["wall"] and listing["vent_grid"]["half_b"] is None
    assert listing["port_cutout"]["ports"] == ["wall"]
    assert listing["snap_hook"]["ports"] == ["catch", "hook"]
    assert listing["standoff"]["ports"] == ["standoff", "plate"]
    import inspect

    for name in ("snap_hook", "standoff", "vent_grid", "port_cutout", "spring_lip"):
        doc = listing[name]["doc"]
        # The gateway shows at most 1500 characters of a card's documentation.
        assert len(doc) < 1500, name
        for argument in inspect.signature(cards.CARDS[name].__init__).parameters:
            if argument in ("self", "ctx", "name") or argument.startswith("_"):
                continue
            assert f"`{argument}`" in doc, (name, argument)


# --- through the engine worker ------------------------------------------------------------


def run_job(job_dir: Path, model: str, confined: bool = False, sandboxed: bool = False,
            **overrides) -> dict:
    """One build the way the core runs it: job folder, request.json, isolated worker."""
    job_dir.mkdir(parents=True)
    shutil.copy(MODELS / model, job_dir / "model.py")
    request = {
        "protocol": 0, "op": "build", "model_path": "model.py", "params": {},
        "context": context(),
        "outputs": {"step": False, "brep": True, "mesh": True, "views": []},
        "checks": {"enabled": True, "min_wall": 0.8, "verify_determinism": True,
                   "contract": True},
    }
    request.update(overrides)
    (job_dir / "request.json").write_text(json.dumps(request), encoding="utf-8")
    command = [*WORKER, str(job_dir)]
    env = None
    if confined:
        command = [sys.executable, "-I", str(LANDLOCK_EXEC), str(job_dir), "--", *command]
    if sandboxed:
        # As the core starts the engine: the launcher's engine profile, the interpreter and
        # the editable python/ folder readable, nothing of the test's environment.
        launcher = sandbox_launcher()
        assert launcher is not None
        prefix = [str(launcher), "run", "--profile", "engine", "--job", str(job_dir)]
        for path in (Path(sys.prefix), Path(sys.base_prefix), Path(__file__).resolve().parents[2]):
            prefix += ["--ro", str(path.resolve())]
        command = [*prefix, "--", *command]
        env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
    done = subprocess.run(command, capture_output=True, text=True, timeout=300,
                          cwd=job_dir.parent, check=False, env=env)
    assert done.returncode == 0, done.stderr[-2000:]
    check_job_result(job_dir)
    return json.loads((job_dir / "result.json").read_text(encoding="utf-8"))


def edge_length(family: str, width: float) -> float:
    """The shortest arm the card accepts for this material and width (from its refusal)."""
    with pytest.raises(CardError) as refused:
        cards.snap_hook(length=3.0, width=width, wall=2.0, ctx=material(family))
    return needed_length(str(refused.value))


def refusal(make) -> str:
    with pytest.raises(CardError) as refused:
        make(resolver())
    return str(refused.value)


PLA_EDGE = edge_length("PLA", 0.8)
PETG_EDGE = edge_length("PETG", 8.0)
JOBS = {
    "box": ("vented_box.py", {}),
    # Hexagons, gussets, the thinnest web and opening, a PETG box with the shortest arms.
    "box_hex": ("vented_box.py", {"params": {"pattern": 1, "base": 1, "web": 0.8,
                                             "opening": 0.8}}),
    "box_plain": ("vented_box.py", {"params": {"base": 2, "hook_length": PLA_EDGE,
                                               "hook_width": 0.8}}),
    "box_petg": ("vented_box.py", {"params": {"hook_length": PETG_EDGE},
                                   "context": {**context(), "material": {
                                       "id": "petg-hf", "family": "PETG"}}}),
    # Past the edges: the card's refusal is the build's error.
    "box_short_hook": ("vented_box.py", {"params": {"hook_length": 4.0}}),
    "box_thin_web": ("vented_box.py", {"params": {"web": 0.7}}),
    "box_abs": ("vented_box.py", {"context": {**context(), "material": {
        "id": "abs-gf", "family": "ABS"}}}),
    "dock": ("phone_dock.py", {}),
    "dock_straight": ("phone_dock.py", {"params": {"flare": 0.0, "back": 2.0, "wall": 1.2}}),
    "dock_wide": ("phone_dock.py", {"params": {"flare": 50.0, "back": 6.0, "wall": 2.5}}),
    # A flare that runs out through a thin floor leaves a knife edge: the check says so.
    "dock_thin_floor": ("phone_dock.py", {"params": {"flare": 30.0, "back": 2.0}}),
}
REFUSED = {
    # The worker's error is the card's own sentence, as the card says it in this process.
    "box_short_hook": refusal(lambda r: cards.snap_hook(length=4.0, width=8.0, wall=2.0, ctx=r)),
    "box_thin_web": "use a web of at least 0.8 mm",
    "box_abs": "'abs-gf' (stated as ABS) is a filled filament: Hotend has no snap strain",
}


@pytest.fixture(scope="module")
def jobs(tmp_path_factory) -> dict[str, dict]:
    root = tmp_path_factory.mktemp("more_card_jobs")
    specs = {name: (lambda n=name, m=model, o=overrides: run_job(root / n, m, **o))
             for name, (model, overrides) in JOBS.items()}
    if landlock_abi() > 0:
        specs["box_confined"] = lambda: run_job(root / "box_confined", "vented_box.py",
                                                confined=True)
        specs["dock_confined"] = lambda: run_job(root / "dock_confined", "phone_dock.py",
                                                 confined=True)
    if sandbox_launcher() is not None:
        specs["box_sandboxed"] = lambda: run_job(root / "box_sandboxed", "vented_box.py",
                                                 sandboxed=True)
        specs["dock_sandboxed"] = lambda: run_job(root / "dock_sandboxed", "phone_dock.py",
                                                  sandboxed=True)
    with ThreadPoolExecutor(max_workers=4) as pool:
        return dict(zip(specs, pool.map(lambda start: start(), specs.values()), strict=True))


def failures(result: dict) -> list:
    return [(c["id"], c["part"], c["message"][:200]) for c in result["checks"]
            if c["status"] == "fail"]


BOX_JOBS = ["box", "box_hex", "box_plain", "box_petg", "box_confined", "box_sandboxed"]


@pytest.mark.parametrize("name", BOX_JOBS)
def test_the_vented_box_builds_in_the_worker_and_passes_every_check(jobs, name):
    if name not in jobs:
        pytest.skip("Landlock is not available here or the sandbox launcher is not built")
    result = jobs[name]
    assert result["status"] == "ok" and result["error"] is None, result["error"]
    assert failures(result) == []
    by_id = {}
    for check in result["checks"]:
        by_id.setdefault(check["id"], []).append(check)
    for check_id in ("valid_solid", "manifold", "single_solid_per_part", "min_wall",
                     "small_features", "parts_do_not_intersect"):
        assert {c["status"] for c in by_id[check_id]} == {"pass"}, by_id[check_id]
    pairs = [c for c in by_id["fit_pairs"] if c["data"].get("kind") == "pair"]
    joints = [c for c in by_id["fit_pairs"] if c["data"].get("kind") == "joint"]
    # Two hooks of five pairs each and a standoff of two.
    assert len(pairs) == 12 and {c["status"] for c in pairs} == {"pass"}
    assert sorted(c["data"]["card"] for c in joints) == ["snap_hook", "snap_hook", "standoff"]
    assert {c["status"] for c in joints} == {"pass"}
    contract = by_id["contract"]
    assert len(contract) == 2 and all(c["status"] in ("pass", "warn") for c in contract)
    assert all("is met" in c["message"] for c in contract)


def test_the_vents_count_comes_back_with_the_build(jobs):
    assert "vent 12 583.9 0.73" in jobs["box"]["stdout"]
    # The hexagon job prints what the card counts in this process for the same arguments
    # (the box's 40 x 20 mm grid; 0.8 mm openings and webs).
    hexes = cards.vent_grid(size=(40.0, 20.0), wall=2.0, opening=0.8, pattern="hex", web=0.8,
                            ctx=resolver())
    assert f"vent {hexes.count} {round(hexes.open_area, 1)} " in jobs["box_hex"]["stdout"]


@pytest.mark.parametrize("name", REFUSED)
def test_past_the_edges_the_card_refuses_the_build(jobs, name):
    result = jobs[name]
    assert result["status"] == "model_error"
    assert REFUSED[name] in result["error"]["message"]


def test_a_flare_that_runs_out_through_a_thin_floor_is_caught_by_min_wall(jobs):
    result = jobs["dock_thin_floor"]
    assert result["status"] == "check_error"
    assert [(c["id"], c["part"]) for c in result["checks"] if c["status"] == "fail"] == [
        ("min_wall", "dock")]


@pytest.mark.parametrize("name", ["dock", "dock_straight", "dock_wide", "dock_confined",
                                  "dock_sandboxed"])
def test_the_phone_dock_builds_and_keeps_the_makers_keep_outs_free(jobs, name):
    if name not in jobs:
        pytest.skip("Landlock is not available here or the sandbox launcher is not built")
    result = jobs[name]
    assert result["status"] == "ok" and result["error"] is None, result["error"]
    assert failures(result) == []
    for check_id in ("valid_solid", "manifold", "single_solid_per_part", "min_wall"):
        assert {c["status"] for c in result["checks"] if c["id"] == check_id} == {"pass"}
    reference = [c for c in result["checks"] if c["id"] == "reference_fit"]
    (component,) = [c for c in reference if c["data"].get("kind") == "component"]
    assert component["status"] == "pass", component["message"]
    assert sorted(component["data"]["used_features"]) == sorted(
        ["usb_c", "bottom_mic_1", "bottom_mic_2", "bottom_port_1", "bottom_port_2"])
    # The numbers of the sample phone that are not verified come back as questions.
    (provenance,) = [c for c in reference if c["data"].get("kind") == "provenance"]
    assert provenance["status"] == "warn"
    # No clearance was taken without a card or a component.
    assert not [c for c in result["checks"] if c["id"] == "fit_pairs"
                and c["data"].get("kind") == "unverified"]


def test_the_standoff_docstring_names_the_insert_its_example_takes():
    import inspect

    card = cards.standoff(screw="M3", kind="heat_set", height=6.0, plate=1.6, ctx=resolver())
    assert card.insert.size == "M3-0.5-4"
    assert f"takes the {card.insert.size} insert" in inspect.getdoc(cards.CARDS["standoff"])
    with pytest.raises(CardError, match="needs a boss at least 6.02 mm tall"):
        cards.standoff(screw="M3", kind="heat_set", height=6.0, insert="M3-0.5-5.7",
                       ctx=resolver())


def test_a_fill_code_in_the_id_is_refused_by_both_cards_whatever_family_is_stated():
    from hotend_fit.materials import is_filled

    stated = context()
    stated["material"] = {"id": "pla-cf", "family": "PLA"}
    for make in (lambda r: cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=r),
                 lambda r: cards.snap_lid(opening=(80.0, 60.0), wall=2.0, ctx=r)):
        with pytest.raises(CardError, match=r"'pla-cf' \(stated as PLA\) is a filled filament"):
            make(fit.resolver_for(stated))
    no_family = context()
    no_family["material"] = {"id": "pla-cf10"}
    with pytest.raises(CardError, match="'pla-cf10' is a filled filament"):
        cards.snap_hook(length=20.0, width=6.0, wall=2.0, ctx=fit.resolver_for(no_family))
    colour = context()
    colour["material"] = {"id": "pla carbon black", "family": "PLA"}
    assert cards.snap_hook(length=20.0, width=6.0, wall=2.0,
                           ctx=fit.resolver_for(colour)).strain_limit == 0.02
    # A fill code is a whole word with digits at most; other words are not fill codes.
    for word, filled in (("pla-cf", True), ("pla-gf30", True), ("PA6-GF", True),
                         ("pla-cfx", False), ("pla-scf", False), ("cfpla", False)):
        assert is_filled({"id": word, "family": "PLA"}) is filled, word
