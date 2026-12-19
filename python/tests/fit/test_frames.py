"""Rigid feature placement and independent checks of the example's actual solids."""

import math
from pathlib import Path
from textwrap import dedent

import pytest
from build123d import Location, Pos, Rot

from hotend_engine import docs
from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.context import BuildContext
from hotend_engine.model import Params, StdoutCapture, parse_model, run_build
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_fit.frames import solve_frames

ORIGIN = {"origin": (0, 0, 0), "axis": (0, 0, 1), "clock": (1, 0, 0)}


def test_indexed_example_places_a_clocked_lug_and_checks_its_real_seat():
    entries, _ = docs.build_index()
    hit, = docs.search(entries, "solve_frames", 1)
    assert hit["name"] == "hotend_fit.frames.solve_frames"
    assert len(hit["doc"].encode()) < 1500 and "[...]" not in hit["doc"]
    src = dedent("\n".join(line for line in hit["doc"].splitlines() if line.startswith("    ")))
    model, _ = parse_model(Path("lug.py"), src.encode())
    ctx = BuildContext(None, None, None)
    parts = run_build(model, Params(), ctx, StdoutCapture())
    box = parts["lug"].bounding_box()
    assert tuple(box.center()) == pytest.approx((8, 2, 0))
    assert tuple(box.size) == pytest.approx((4, 2, 6))
    assert parts["plate"].distance_to(parts["lug"]) == pytest.approx(0)

    # The same frame declarations must not certify a subsequently displaced solid.
    for shift, status in [(0, "pass"), (0.5, "fail")]:
        named = [NamedPart("plate", parts["plate"], "#aaaaaa"),
                 NamedPart("lug", Pos(shift, 0, 0) * parts["lug"], "#bbbbbb")]
        env = CheckEnv(named, ctx, CheckOptions(only=["fit_pairs"]), assembly=model.assembly)
        row, = run_checks(env)
        assert row.status == status
        if shift:
            assert "facing surface" in row.message
        else:
            assert row.data["gap_mm"] == pytest.approx(0)


def test_noncentral_datums_oblique_axis_signed_roll_and_reversed_chain():
    frames = {
        "base": {"pad": {"origin": [4, -1, 6], "axis": [0, 3, 4], "clock": [2, 0, 0]}},
        "link": {"tail": {**ORIGIN, "origin": (1, 2, 3)},
                 "nose": {"origin": (1, 6, 3), "axis": (0, 1, 0), "clock": (0, 0, 1)}},
        "cap": {"seat": {"origin": (0, -1, 0), "axis": (0, -1, 0), "clock": (0, 0, 1)}},
    }
    mates = {"lock": {"base": "link.nose", "moving": "cap.seat", "offset_mm": 2, "roll_deg": -90},
             "mount": {"base": "base.pad", "moving": "link.tail", "offset_mm": -5, "roll_deg": 90}}
    pose = solve_frames(frames, mates, anchor="base")
    assert pose["base"] == Location()
    link = pose["link"]
    assert tuple(link.position) == pytest.approx((6, -6.6, 0.2))
    assert tuple(link.x_axis.direction) == pytest.approx((0, 0.8, -0.6))
    assert tuple(link.z_axis.direction) == pytest.approx((0, 0.6, 0.8))
    cap = pose["cap"]
    assert tuple(cap.position) == pytest.approx((-1, -4, 2))
    assert tuple(cap.y_axis.direction) == pytest.approx((1, 0, 0))
    assert tuple(cap.z_axis.direction) == pytest.approx((0, -0.8, 0.6))
    for fixed in ("cap", "link"):
        reverse = solve_frames(frames, mates, anchor=fixed)
        assert reverse == {part: pose[fixed].inverse() * loc for part, loc in pose.items()}


def test_closed_loop_is_order_independent_and_conflicts_identify_the_constraint():
    frames = {part: {"seat": ORIGIN} for part in ("a", "b", "c")}
    mates = {"ab": {"base": "a.seat", "moving": "b.seat", "offset_mm": 3, "roll_deg": 100},
             "bc": {"base": "b.seat", "moving": "c.seat", "offset_mm": 5, "roll_deg": -220},
             "ca": {"base": "c.seat", "moving": "a.seat", "offset_mm": -8, "roll_deg": 480}}
    pose = solve_frames(frames, mates, anchor="a")
    assert pose["c"] == Pos(0, 0, 8) * Rot(0, 0, -120)
    reordered = solve_frames(dict(reversed(frames.items())), dict(reversed(mates.items())), anchor="a")
    assert list(pose.items()) == list(reordered.items())
    for change in ({"offset_mm": 5.001}, {"roll_deg": -219.99}, {"roll_deg": -39}):
        bad = {**mates, "bc": {**mates["bc"], **change}}
        with pytest.raises(ValueError, match=r"conflicting mate 'bc'.*b.seat.*c.seat.*mm.*degrees"):
            solve_frames(frames, bad, anchor="a")


def test_only_one_named_anchor_and_no_floating_subassemblies():
    frames = {part: {"seat": ORIGIN} for part in ("a", "b", "c")}
    with pytest.raises(ValueError, match="disconnected.*'a'.*b, c"):
        solve_frames(frames, {"pair": {"base": "b.seat", "moving": "c.seat"}}, anchor="a")
    with pytest.raises(ValueError, match="unknown anchor"):
        solve_frames(frames, {}, anchor="unknown")
    with pytest.raises(ValueError, match="anchor"):
        solve_frames(frames, {}, anchor=["a", "b"])
    assert solve_frames({"a": frames["a"]}, {}, anchor="a") == {"a": Location()}


@pytest.mark.parametrize("change", [
    {"axis": (0, 0, 0)}, {"clock": (0, 0, 0)}, {"clock": (0, 0, -1)}, {"clock": (1, 0, 1)},
    {"origin": (math.inf, 0, 0)}, {"axis": (1, math.nan, 0)}, {"origin": (1, 0, True)},
    {"origin": {0, 1, 2}}, {"origin": (0, 1)}, {"origin": ("1", 2, 3)}, {"extra": 1},
])
def test_reject_bad_or_underdefined_local_frames(change):
    with pytest.raises(ValueError, match=r"frames\.base\.pad"):
        solve_frames({"base": {"pad": {**ORIGIN, **change}}}, {}, anchor="base")


def test_axis_without_clock_does_not_fix_rotation():
    with pytest.raises(ValueError, match=r"frames\.base\.pad\.clock"):
        solve_frames({"base": {"pad": {"origin": (0, 0, 0), "axis": (0, 0, 1)}}}, {}, anchor="base")


@pytest.mark.parametrize("change", [
    {"base": "a"}, {"base": "wrong.seat"}, {"moving": "b.missing"}, {"moving": "a.other"},
    {"offset_mm": True}, {"roll_deg": math.inf}, {"offset_mm": math.nan}, {"offset_mm": 100001},
    {"roll_deg": "15"}, {"angle": 45},
])
def test_reject_bad_mates(change):
    frames = {"a": {"seat": ORIGIN, "other": ORIGIN}, "b": {"foot": ORIGIN}}
    mate = {"base": "a.seat", "moving": "b.foot", **change}
    with pytest.raises(ValueError, match="mount"):
        solve_frames(frames, {"mount": mate}, anchor="a")


def test_limit_parts_frames_and_mates_before_solving():
    with pytest.raises(ValueError, match="64"):
        solve_frames({f"p{i}": {"pad": ORIGIN} for i in range(65)}, {}, anchor="p0")
    with pytest.raises(ValueError, match="64"):
        solve_frames({"base": {f"pad{i}": ORIGIN for i in range(65)}}, {}, anchor="base")
    frames = {"base": {"pad": ORIGIN}, "cap": {"foot": ORIGIN}}
    mates = {f"mate{i}": {"base": "base.pad", "moving": "cap.foot"} for i in range(129)}
    with pytest.raises(ValueError, match="128"):
        solve_frames(frames, mates, anchor="base")
