"""Run the operation returned by read_docs, including its displayed imports."""

import ast
import math
from pathlib import Path
from textwrap import dedent

import pytest
from build123d import Pos

from hotend_engine import docs
from hotend_engine.context import BuildContext
from hotend_engine.docs_portable import GUIDES
from hotend_engine.model import Params, StdoutCapture, parse_model, run_build
from hotend_engine.readback import holes


@pytest.fixture(scope="module")
def index():
    return docs.build_index()[0]


def test_one_portable_lookup_lists_the_set_and_preserves_api_search(index):
    hits = docs.search(index, "portable", len(GUIDES))
    assert {hit["name"] for hit in hits} == {f"portable.{key}" for key in GUIDES}
    assert docs.search(index, "loft", 1)[0]["name"] == "build123d.loft"
    assert docs.search(index, "threaded pair", 1)[0]["name"] == "hotend_fit.recipes.threaded_pair"


def test_portable_guides_are_available_with_build123d_alone(monkeypatch):
    monkeypatch.setattr(docs, "PACKAGES", ("build123d",))
    entries, _ = docs.build_index()
    assert docs.search(entries, "standalone", 1)[0]["name"] == "portable.assembly"
    assert {h["name"] for h in docs.search(entries, "portable", len(GUIDES))} == {
        f"portable.{key}" for key in GUIDES
    }


def build_example(index, key, call):
    hit, = docs.search(index, f"portable {key}", 1)
    assert hit["kind"] == "guide" and hit["name"] == f"portable.{key}"
    assert hit["doc"] == GUIDES[key] and len(hit["doc"].encode()) < 1500
    snippet = "\n".join(line for line in hit["doc"].splitlines() if line.startswith("    "))
    source = dedent(snippet) + "\nPARAMS = {}\ndef build(p, ctx):\n    return " + call
    model, tree = parse_model(Path(f"{key}.py"), source.encode())
    for node in ast.walk(tree):
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            assert isinstance(node, ast.ImportFrom) and node.module == "build123d"
    return run_build(model, Params(), BuildContext(None, None, None), StdoutCapture())


def test_assembly_in_a_transverse_frame_keeps_running_space(index):
    parts = build_example(index, "assembly",
                          "journal((2, 5, 7), (1, 0, 0), (0, 1, 0), 8, 12, 3, 0.2, 2)")
    shaft, bush = parts["shaft"], parts["bush"]
    for part in (shaft, bush):
        assert part.is_valid and len(part.solids()) == 1
        assert tuple(part.bounding_box().center()) == pytest.approx((2, 5, 7))
    assert tuple(shaft.bounding_box().size) == pytest.approx((18, 8, 8))
    assert tuple(bush.bounding_box().size) == pytest.approx((12, 12.4, 12.4))
    assert shaft.distance_to(bush) == pytest.approx(0.2)
    assert (Pos(0, 0.05, 0) * shaft).distance_to(bush) == pytest.approx(0.15)


def test_revolved_crown_matches_the_circle_between_stations(index):
    ring = build_example(index, "profile", "crowned_ring(40, 30, 12, 3)")
    assert ring.is_valid and len(ring.solids()) == 1
    assert tuple(ring.bounding_box().size) == pytest.approx((40, 40, 30))
    radius = 30**2 / (8 * 3) + 3 / 2
    for z in (0.1, 7.5, 15, 25):
        outer = 20 - radius + math.sqrt(radius**2 - (z - 15)**2)
        assert ring.is_inside((outer - 0.01, 0, z))
        assert not ring.is_inside((outer + 0.01, 0, z))
        assert not ring.is_inside((5.99, 0, z)) and ring.is_inside((6.01, 0, z))


def test_loft_keeps_normal_thickness_on_flats_and_corners(index):
    shell = build_example(index, "loft", "tapered_shell(60, 44, 11, 24, 4, 2.5, 3)")
    assert shell.is_valid and len(shell.solids()) == 1
    assert shell.is_inside((0, 0, 2.99)) and not shell.is_inside((0, 0, 3.01))
    for z in (5, 12, 23):
        outer = 11 - z / 6
        inner = outer - 2.5 * math.hypot(24, 4) / 24
        for x, y, angle in ((19, 0, 0), (19, 11, math.pi / 4), (0, 11, math.pi / 2)):
            for distance, inside in ((inner - 0.01, False), (inner + 0.01, True),
                                     (outer - 0.01, True), (outer + 0.01, False)):
                point = (x + distance * math.cos(angle), y + distance * math.sin(angle), z)
                assert shell.is_inside(point) == inside


def test_socket_shoulder_limits_rotation_in_both_directions(index):
    tool = build_example(index, "shaft", "d_tool(8, 3.2, 0.15, 6, 30)")
    assert tool.is_valid and len(tool.solids()) == 1
    shoulder = math.acos(3.2 / 4)
    play = shoulder - math.acos(3.35 / 4)
    for sign in (-1, 1):
        for turn, fits in ((play - 0.001, True), (play + 0.001, False)):
            angle = math.radians(30) + sign * (shoulder - turn)
            assert tool.is_inside((4 * math.cos(angle), 4 * math.sin(angle), 0)) == fits


@pytest.mark.parametrize("left", [False, True])
def test_helical_crest_follows_signed_lead_and_asymmetric_section(index, left):
    solid = build_example(index, "thread", f"ridge(6, 1.5, 4, 2, 12, 1.6, 0.8, 0.4, {left})")
    assert solid.is_valid and len(solid.solids()) == 1
    assert solid.bounding_box().size.Z == pytest.approx(14.8, abs=0.001)
    for advance in (1, 3, 6, 9):
        angle = (-1 if left else 1) * math.tau * advance / 8
        for offset, inside in ((1, False), (1.7, True), (2.3, True), (2.6, False)):
            point = (7.4 * math.cos(angle), 7.4 * math.sin(angle), advance + offset)
            assert solid.is_inside(point) == inside


def test_assembly_registers_an_offset_component_and_preserves_clocking(index):
    result = build_example(
        index, "assembly",
        '{"pin": seat(Pos(3, 2, 1) * Box(6, 4, 2), '
        'Plane(origin=(3, 2, 0), x_dir=(0, 1, 0), z_dir=(0, 0, 1)), '
        'Plane(origin=(-2, 4, 8), x_dir=(0, 0, 1), z_dir=(1, 0, 0)))}')
    box = result["pin"].bounding_box()
    assert tuple(box.center()) == pytest.approx((-1, 4, 8))
    assert tuple(box.size) == pytest.approx((2, 6, 4))


@pytest.mark.parametrize(("normal", "mark", "axes", "phase", "count"), [
    ((0, 0, 1), (1, 0, 0), (0, 1, 2), -17, 5),
    ((1, 0, 0), (0, 0, 1), (2, 1, 0), 32, 7),
])
def test_pattern_keeps_the_requested_datum_phase_and_pitch(index, normal, mark, axes, phase, count):
    # Offset the pattern from both the world origin and the plate centre.
    slot = normal.index(1)
    origin = (8, -3, 11)
    center = tuple(x if d == slot else x + 2 for d, x in enumerate(origin))
    plate = build_example(
        index, "pattern",
        f"bolt_circle(Plane(origin={center}, z_dir={normal}, x_dir={mark}).location * "
        f"Cylinder(32, 6), {origin}, {normal}, {mark}, 40, {count}, {phase}, 4.5, 6)")
    assert plate.is_valid and len(plate.solids()) == 1
    actual = holes(plate)
    assert len(actual) == count
    u, v, w = axes
    points = []
    for hole in actual:
        assert hole["through"] and hole["diameter"] == 4.5 and hole["length"] == 6
        assert tuple(hole["axis"]) == normal
        delta = [a - b for a, b in zip(hole["center"], origin, strict=True)]
        assert delta[w] == 0
        # In the transverse frame +X cross +Z points towards world -Y.
        x, y = delta[u], delta[v] if w == 2 else -delta[v]
        assert math.hypot(x, y) == pytest.approx(20, abs=0.001)
        points.append((x, y))
    first = (20 * math.cos(math.radians(phase)), 20 * math.sin(math.radians(phase)))
    assert min(math.dist(p, first) for p in points) < 0.001
    angles = sorted(math.degrees(math.atan2(y, x)) % 360 for x, y in points)
    assert min(abs(math.remainder(a - phase, 360)) for a in angles) < 0.003
    for a, b in zip(angles, angles[1:] + [angles[0] + 360], strict=True):
        assert b - a == pytest.approx(360 / count, abs=0.005)
