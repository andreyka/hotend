"""cavity_min: a placement of the cuboid that touches nothing proves the fit; the erosion of the
free space decides otherwise. A placement that hits the part is pushed out of the way along
one axis to propose the next one, but only an empty intersection counts. The two never
disagree, and the answer is the same as when only the erosion decided."""

from __future__ import annotations

import importlib
from pathlib import Path

import manifold3d
import numpy as np
import pytest
from build123d import Align, Axis, Box, Cylinder, Pos, Rot, fillet

from hotend_engine.checks import CheckEnv
from hotend_engine.context import BuildContext
from hotend_engine.model import StdoutCapture, load_model, merge_params, run_build
from hotend_engine.parts import NamedPart, parts_from_build
from hotend_engine.request import CheckOptions
from hotend_engine.tessellate import tessellate
from hotend_fit.contract import parse_contract

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)
# The module, not the `contract` check function the package exports under the same name.
contract_check = importlib.import_module("hotend_engine.checks.contract")
MODELS = Path(__file__).resolve().parents[1] / "models"
TOLERANCE = contract_check.CAVITY_TOLERANCE_MM
WITNESS_TOLERANCE = contract_check.WITNESS_TOLERANCE_MM


def env_of(parts: list[NamedPart], contract) -> CheckEnv:
    return CheckEnv(parts, BuildContext(None, None, None),
                    CheckOptions(contract=True, only=("contract",)), tessellate(parts), None,
                    contract=contract, param_specs={})


def cavities(shape, sizes) -> tuple[CheckEnv, list]:
    parts = [NamedPart("cup", shape, "#4c78a8")]
    contract = parse_contract({"protocol": 0, "name": "Test", "parts": ["cup"], "requirements": [
        {"id": f"holds_{index}", "kind": "cavity_min", "part": "cup", "size": size,
         "provenance": "measured"} for index, size in enumerate(sizes)]})
    return env_of(parts, contract), list(contract.requirements)


def synthetic(shape, size) -> tuple[CheckEnv, object]:
    env, requirements = cavities(shape, [size])
    return env, requirements[0]


def sample(name: str) -> list[tuple[CheckEnv, object]]:
    """The cavity_min requirements of a sample model, built in this process."""
    from hotend_engine.request import Context
    from hotend_fit import fit

    raw = {"printer": {"id": "bambu-x2d", "nozzles": [
        {"id": 1, "role": "main", "diameter": 0.4,
         "reach": {"x": [0, 256], "y": [0, 256], "z": [0, 260]}}]},
        "material": {"id": "pla-basic", "family": "PLA"}}
    parsed = Context.model_validate(raw)
    model = load_model(MODELS / name)
    ctx = BuildContext(parsed.printer, parsed.material, fit.resolver_for(raw))
    returned = run_build(model, merge_params(model.param_specs, {}), ctx, StdoutCapture())
    env = env_of(parts_from_build(model, returned), model.contract)
    return [(env, requirement) for requirement in model.contract.requirements
            if requirement.kind == "cavity_min"]


def geometry(env: CheckEnv, requirement):
    part = contract_check._part(env, requirement.part)
    solid, _ = env.mesh(part).manifold()
    low = np.array(solid.bounding_box()[:3])
    high = np.array(solid.bounding_box()[3:])
    return solid, low, high, np.array(requirement.size, dtype=float)


def witness_found(env, requirement) -> bool:
    solid, low, high, size = geometry(env, requirement)
    return contract_check._fits_at_a_witness(solid, low, high, size - WITNESS_TOLERANCE)


def eroded_is_empty(env, requirement) -> bool:
    solid, low, high, size = geometry(env, requirement)
    free = manifold3d.Manifold.cube(tuple(high - low)).translate(tuple(low)) - solid
    probe = manifold3d.Manifold.cube(tuple(size - TOLERANCE), True)
    return free.minkowski_difference(probe).is_empty()


def erosion_only(env, requirement, monkeypatch):
    """The answer as it was before witness placements: the erosion alone decides."""
    with monkeypatch.context() as patch:
        patch.setattr(contract_check, "_fits_at_a_witness", lambda *args: False)
        return contract_check._cavity_min(env, requirement)


def counting(monkeypatch, name: str) -> list:
    """Counts the calls of a manifold3d.Manifold method from here on."""
    calls = []
    original = getattr(manifold3d.Manifold, name)

    def counted(self, *args):
        calls.append(1)
        return original(self, *args)

    monkeypatch.setattr(manifold3d.Manifold, name, counted)
    return calls


def phone_tray():
    """A generic phone-like tray from round numbers, not any real device: 76 x 152 x 9
    outside with rounded corners and a rounded bottom edge, 1.6 mm walls and a 1.2 mm floor,
    so the pocket is 72.8 x 148.8 x 7.8; small lips 0.8 mm thick reach 1 mm over the pocket
    near its four corners, so 7.0 mm of height is free under them; a camera opening, a row of
    holes in the floor and two button slots in one side."""
    outside, wall, floor, height, lip = (76.0, 152.0), 1.6, 1.2, 9.0, 1.0
    inside = (outside[0] - 2 * wall, outside[1] - 2 * wall)
    shell = fillet(Box(*outside, height, align=BOTTOM).edges().filter_by(Axis.Z), 2.5)
    shell = fillet(shell.edges().group_by(Axis.Z)[0], 1.0)
    pocket = fillet(Box(*inside, height, align=BOTTOM).edges().filter_by(Axis.Z), 2.5 - wall)
    tray = shell - Pos(0, 0, floor) * pocket
    rim = Pos(0, 0, height - 0.8) * (
        Box(*inside, 0.8, align=BOTTOM)
        - fillet(Box(inside[0] - 2 * lip, inside[1] - 2 * lip, 0.8, align=BOTTOM)
                 .edges().filter_by(Axis.Z), 0.4))
    corners = [Pos(sx * (inside[0] / 2 - 5), sy * (inside[1] / 2 - 5), height - 0.8)
               * Box(10, 10, 0.8, align=BOTTOM) for sx in (-1, 1) for sy in (-1, 1)]
    tray += rim & (corners[0] + corners[1] + corners[2] + corners[3])
    tray -= Pos(-22, 56, 0) * fillet(Box(24, 24, 4, align=BOTTOM).edges().filter_by(Axis.Z), 6)
    for index in range(12):
        tray -= Pos(-22 + 4 * index, -70, 0) * Cylinder(1.0, 4, align=BOTTOM)
    for y, length in ((40, 20), (12, 10)):
        tray -= Pos(38, y, 4.5) * Rot(0, 90, 0) * fillet(
            Box(3, length, 6).edges().filter_by(Axis.Z), 1.4)
    return tray


# The whole block with 0.4 mm free per side and 0.2 mm under the lips, and two thinner ones.
PHONE_BLOCKS = [[72.0, 148.0, 6.8], [72.0, 148.0, 4.0], [72.0, 148.0, 2.0]]


@pytest.fixture(scope="module")
def phone():
    return cavities(phone_tray(), PHONE_BLOCKS)


TRAY = Box(44, 34, 20, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
CLOSED = Box(44, 34, 24, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
# A pocket off the centre along X only: the centred placement hits the block, and pushing it
# out of the way along X finds the pocket.
OFF_CENTRE = Box(100, 100, 20, align=BOTTOM) - Pos(25, 0, 2) * Box(20, 20, 20, align=BOTTOM)
# A pocket off the centre along X and Y: only a diagonal move reaches it, which a push along
# one axis never makes, so it passes through the erosion.
DIAGONAL = Box(100, 100, 20, align=BOTTOM) - Pos(-25, -25, 2) * Box(20, 20, 20, align=BOTTOM)

CASES = {
    "open tray": (TRAY, [40.0, 30.0, 18.0], True, True),
    "closed box with an inner void": (CLOSED, [40.0, 30.0, 18.0], True, True),
    "off-centre pocket, found by push-out": (OFF_CENTRE, [19.0, 19.0, 10.0], True, True),
    "pocket reached only diagonally": (DIAGONAL, [19.0, 19.0, 10.0], False, True),
    "pocket too small by 0.2 mm": (TRAY, [40.2, 30.0, 18.0], False, False),
    # The cavity is exactly the size the erosion tries: the witness, a quarter of the
    # tolerance larger each way, does not go in, and the erosion keeps its old answer.
    "cavity exactly the eroded size": (TRAY, [40.01, 30.01, 18.01], False, False),
}


@pytest.mark.parametrize("name", list(CASES))
def test_a_witness_and_the_erosion_agree_and_the_answer_is_unchanged(name, monkeypatch):
    shape, size, witness, fits = CASES[name]
    env, requirement = synthetic(shape, size)
    calls = counting(monkeypatch, "__xor__")
    found = witness_found(env, requirement)
    assert found is witness
    assert len(calls) <= contract_check.WITNESS_INTERSECTIONS
    # A witness found implies a non-empty erosion; the answer is the erosion's either way.
    assert eroded_is_empty(env, requirement) is (not fits)
    if found:
        assert fits
    now = contract_check._cavity_min(env, requirement)
    assert now[0] is fits
    # Message and data byte for byte as when the erosion alone decided.
    assert repr(now) == repr(erosion_only(env, requirement, monkeypatch))


def test_the_phone_like_tray_holds_its_blocks_by_witness(phone, monkeypatch):
    env, requirements = phone
    assert geometry(env, requirements[0])[0].num_tri() > 5000
    eroded = counting(monkeypatch, "minkowski_difference")
    for requirement in requirements:
        met, message, _ = contract_check._cavity_min(env, requirement)
        assert met is True, requirement.size
        assert message.startswith("a 72 x 148 x ")
    assert eroded == []


def test_the_phone_like_tray_gets_the_same_answers_as_the_erosion(phone, monkeypatch):
    env, requirements = phone
    for requirement in requirements:
        # The erosion alone also finds room for each block.
        alone = erosion_only(env, requirement, monkeypatch)
        assert alone[0] is True, requirement.size
        assert repr(contract_check._cavity_min(env, requirement)) == repr(alone)


def test_the_too_small_pocket_is_refused_with_the_same_hints(monkeypatch):
    env, requirement = synthetic(TRAY, [40.2, 30.0, 18.0])
    calls = counting(monkeypatch, "__xor__")
    met, message, data = contract_check._cavity_min(env, requirement)
    assert met is False
    # The search gave up within its cap before the erosion decided.
    assert 0 < len(calls) <= contract_check.WITNESS_INTERSECTIONS
    # Along X, 40 mm goes in; with X kept at 40.2 mm nothing goes in along Y or Z.
    assert data["fits_at_most"]["x"] == pytest.approx(40.0, abs=0.02)
    assert data["fits_at_most"]["y"] == 0.0 and data["fits_at_most"]["z"] == 0.0
    assert "something stands in the free space" in message
    assert "at most about 40.0 mm along X fits" in message


def test_a_search_that_finds_nothing_stops_at_the_cap(monkeypatch):
    assert contract_check.WITNESS_INTERSECTIONS == 16
    assert contract_check.WITNESS_STEPS == 8
    env, requirement = synthetic(DIAGONAL, [19.0, 19.0, 10.0])
    calls = counting(monkeypatch, "__xor__")
    assert witness_found(env, requirement) is False
    assert len(calls) == contract_check.WITNESS_INTERSECTIONS


@pytest.mark.parametrize("side", [WITNESS_TOLERANCE, WITNESS_TOLERANCE / 2])
def test_a_degenerate_witness_is_no_witness_and_the_erosion_decides(side, monkeypatch):
    # A side at or below the witness tolerance leaves the witness cuboid no thickness, which
    # touches nothing wherever it is put; it is never tried and the erosion decides.
    env, requirement = synthetic(TRAY, [40.0, 30.0, side])
    calls = counting(monkeypatch, "__xor__")
    assert witness_found(env, requirement) is False
    assert calls == []
    now = contract_check._cavity_min(env, requirement)
    assert repr(now) == repr(erosion_only(env, requirement, monkeypatch))


@pytest.mark.parametrize("side", [0.008, TOLERANCE])
def test_a_side_the_erosion_cannot_measure_gets_no_witness(side, monkeypatch):
    # The witness cuboid would still have thickness, but the erosion's would not: no
    # placement is tried and the erosion's answer stands alone.
    env, requirement = synthetic(TRAY, [40.0, 30.0, side])
    calls = counting(monkeypatch, "__xor__")
    now = contract_check._cavity_min(env, requirement)
    assert calls == []
    assert repr(now) == repr(erosion_only(env, requirement, monkeypatch))


def test_an_intersection_that_failed_is_no_witness_and_ends_the_search(monkeypatch):
    # manifold3d returns an empty manifold when an operation fails, too: an empty
    # intersection with an error status proves nothing, the search stops and the erosion
    # decides. A failed intersection is stood in for by an invalid construction, which
    # manifold3d builds empty with an error status.
    failed = manifold3d.Manifold.cube((-1.0, 1.0, 1.0))
    assert failed.is_empty() and failed.status() != manifold3d.Error.NoError
    env, requirement = synthetic(TRAY, [40.0, 30.0, 18.0])
    calls = []

    def failing(self, other):
        calls.append(1)
        return failed

    monkeypatch.setattr(manifold3d.Manifold, "__xor__", failing)
    assert witness_found(env, requirement) is False
    assert len(calls) == 1
    eroded = counting(monkeypatch, "minkowski_difference")
    now = contract_check._cavity_min(env, requirement)
    assert eroded
    assert now[0] is True
    assert repr(now) == repr(erosion_only(env, requirement, monkeypatch))


def test_passing_cavities_are_answered_without_eroding(monkeypatch):
    eroded = counting(monkeypatch, "minkowski_difference")
    for shape, size in ((TRAY, [40.0, 30.0, 18.0]), (OFF_CENTRE, [19.0, 19.0, 10.0])):
        env, requirement = synthetic(shape, size)
        assert contract_check._cavity_min(env, requirement)[0] is True
    assert eroded == []
    # The diagonal pocket still passes, through the erosion.
    env, requirement = synthetic(DIAGONAL, [19.0, 19.0, 10.0])
    assert contract_check._cavity_min(env, requirement)[0] is True
    assert eroded


def test_the_cable_box_holds_its_power_strip_by_witness(monkeypatch):
    [(env, requirement)] = sample("cable_box.py")
    eroded = counting(monkeypatch, "minkowski_difference")
    met, message, _ = contract_check._cavity_min(env, requirement)
    assert met is True and message == "a 120 x 60 x 36 mm cuboid fits inside 'box'"
    assert eroded == []


def test_a_push_clears_what_was_hit_by_the_shortest_move_inside_the_box():
    low, high = np.array([0.0, 0.0, 0.0]), np.array([100.0, 50.0, 20.0])
    probe = np.array([10.0, 10.0, 10.0])
    corner = np.array([40.0, 20.0, 5.0])
    # Hit near the probe's high X face: back off along -X by 3.
    moved = contract_check._push_out(corner, probe, np.array([47.0, 20.0, 5.0]),
                                     np.array([50.0, 30.0, 15.0]), low, high)
    assert moved.tolist() == [37.0, 20.0, 5.0]
    # Hit through the whole probe except along Z, where both moves would leave the box: the
    # shortest move left is along X or Y by the full 10, X first.
    moved = contract_check._push_out(corner, probe, np.array([40.0, 20.0, 5.0]),
                                     np.array([50.0, 30.0, 15.0]), low, high)
    assert moved.tolist() == [50.0, 20.0, 5.0]
    # Flush in a box no larger than the probe: nowhere to go.
    assert contract_check._push_out(np.zeros(3), probe, np.zeros(3), probe, np.zeros(3),
                                    probe) is None


def test_the_witness_starts_are_27_centred_first_inside_the_box():
    low, high = np.array([0.0, 0.0, 0.0]), np.array([10.0, 20.0, 30.0])
    placements = contract_check._witness_placements(low, high, np.array([4.0, 4.0, 4.0]))
    assert len(placements) == 27
    assert placements[0].tolist() == [3.0, 8.0, 13.0]
    assert all(np.all(p >= low) and np.all(p + 4.0 <= high) for p in placements)
    # The six that differ from the centred one along one axis come next.
    assert all(np.count_nonzero(p != placements[0]) == 1 for p in placements[1:7])
    assert contract_check._witness_placements(low, high, np.array([11.0, 4.0, 4.0])) == []


@pytest.mark.parametrize("model", ["cable_box.py", "print_hint.py"])
def test_every_sample_cavity_gets_the_same_answer(model, monkeypatch):
    requirements = sample(model)
    assert requirements
    for env, requirement in requirements:
        if witness_found(env, requirement):
            assert not eroded_is_empty(env, requirement), requirement.id
        now = contract_check._cavity_min(env, requirement)
        assert repr(now) == repr(erosion_only(env, requirement, monkeypatch)), requirement.id
