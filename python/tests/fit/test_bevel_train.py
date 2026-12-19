"""Use a single motion declaration for the CAD, then inspect the saved solids."""

from copy import deepcopy
from textwrap import dedent
from types import SimpleNamespace

import pytest
from build123d import Vector

from hotend_engine import docs
from hotend_engine.checks.motion import check_motion
from hotend_engine.context import BuildContext
from hotend_engine.model import Params, StdoutCapture, parse_model, run_build
from hotend_engine.parts import load_parts, parts_from_build, save_parts
from hotend_fit.gearing import bevel_train
from hotend_fit.recipes.bevel_pair import MOTION, PARAMS


def test_bevel_train_uses_tilted_axes_and_separate_bores(tmp_path):
    # Both stages turn one pitch. The middle shaft follows a 3:4 diagonal.
    # Its two joints point in opposite directions, and the input points inward.
    path = {"id": "turn", "steps": 4, "mechanism": {
        "joints": {
            "motor": {"kind": "revolute", "axis": [0, 0, -2], "origin": [3, -7, 24], "travel": 30},
            "large": {"kind": "revolute", "axis": [3, 4, 0], "origin": [9.3, 1.4, 10]},
            "small": {"kind": "revolute", "axis": [-3, -4, 0], "origin": [24.6, 21.8, 10]},
            "drum": {"kind": "revolute", "axis": [4, -3, 0], "origin": [41.96, 26.28, 10], "travel": 18},
        },
        "links": [
            {"kind": "bevel", "driver": "small", "follower": "drum", "teeth": [16, 20], "module_mm": 1.4},
            {"kind": "shaft", "driver": "large", "follower": "small"},
            {"kind": "bevel", "driver": "motor", "follower": "large", "teeth": [12, 16], "module_mm": 1.75},
        ],
    }}
    bores = {"motor": 4, "large": 5, "small": 5, "drum": 6}
    source = f"""from hotend_fit.gearing import bevel_train
PARAMS = {{}}
MOTION = {{"paths": [{path!r}]}}
def build(p, ctx):
    return bevel_train(MOTION["paths"][0], bore={bores!r}, face_fraction=0.25, backlash=0.24)
"""
    model, _ = parse_model(tmp_path / "model.py", source.encode())
    result = run_build(model, Params(), BuildContext(None, None, None), StdoutCapture())
    save_parts(parts_from_build(model, result), tmp_path)
    parts = load_parts(tmp_path)
    assert {part.name for part in parts} == set(bores)
    for part in parts:
        radius = bores[part.name] / 2
        centre = Vector(*path["mechanism"]["joints"][part.name]["origin"])
        ray = Vector(1, 0, 0) if part.name == "motor" else Vector(0, 0, 1)
        for sign in (-1, 1):
            assert not part.shape.is_inside(centre + ray * (sign * (radius - 0.05)))
            assert part.shape.is_inside(centre + ray * (sign * (radius + 0.05)))

    row, = check_motion(SimpleNamespace(parts=parts, motion=model.motion))
    assert row.status == "pass", row.message
    assert row.data["links"][0]["apex_mm"] == pytest.approx([33, 33, 10])
    assert row.data["links"][2]["apex_mm"] == pytest.approx([3, -7, 10])
    assert row.data["transmissions"][0]["ratio"] == pytest.approx(0.6)
    physics = row.data["physics"]
    assert physics["status"] == "consistent" and all(physics["contact_impulses"])
    assert physics["outputs"][0]["simulated_rpm"] == pytest.approx(36, rel=0.01)


def test_read_docs_example_builds_the_recipe_with_a_common_bore(tmp_path):
    entry, = docs.search(docs.build_index()[0], "bevel train", 1)
    assert entry["name"] == "hotend_fit.gearing.bevel_train"
    assert len(entry["doc"].encode()) < 1500 and entry["doc"].endswith("prototype.")
    snippet = dedent("\n".join(s for s in entry["doc"].splitlines() if s.startswith("    ")))
    source = f"PARAMS = {PARAMS!r}\nMOTION = {MOTION!r}\n{snippet}"
    model, _ = parse_model(tmp_path / "model.py", source.encode())
    params = Params({key: info["default"] for key, info in PARAMS.items()})
    parts = run_build(model, params, BuildContext(None, None, None), StdoutCapture())
    assert parts["pinion"].bounding_box().max.Z == pytest.approx(16)
    assert parts["wheel"].bounding_box().max.X == pytest.approx(12)
    for name, point in (("pinion", (0, 0, 13.76)), ("wheel", (10.32, 0, 0))):
        assert not parts[name].is_inside(Vector(*point) + Vector(0, 2.99, 0))
        assert parts[name].is_inside(Vector(*point) + Vector(0, 3.01, 0))


@pytest.mark.parametrize(("options", "reason"), [
    ({"bore": {"pinion": 4}}, "every gear"),
    ({"bore": {"pinion": 4, "wheel": 5, "unused": 1}}, "every gear"),
    ({"bore": {"pinion": 4, "wheel": 25}}, "root"),
    ({"bore": True}, "positive finite"),
    ({"backlash": float("inf")}, "positive finite"),
    ({"face_fraction": 0.5}, "Face fraction"),
])
def test_bad_dimensions(options, reason):
    with pytest.raises(ValueError, match=reason):
        bevel_train(MOTION["paths"][0], **({"bore": 4} | options))


def test_do_not_build_a_different_mechanism_to_resolve_invalid_input():
    path = deepcopy(MOTION["paths"][0])
    path["steps"] = 2
    with pytest.raises(ValueError, match="four intervals"):
        bevel_train(path, 4)
    path["steps"] = 4
    joints = path["mechanism"]["joints"]
    joints["pinion"]["origin"][1] = 1
    with pytest.raises(ValueError, match="intersecting shafts"):
        bevel_train(path, 4)
    joints["pinion"]["origin"][1] = 0
    joints["extra"] = {"kind": "revolute", "axis": [1, 0, 0], "origin": [50, 0, 0]}
    path["mechanism"]["links"].append({"kind": "shaft", "driver": "wheel", "follower": "extra"})
    with pytest.raises(ValueError, match="exactly one bevel pair"):
        bevel_train(path, 4)


def test_reject_ambiguous_tooth_clocking_instead_of_overwriting_a_gear():
    path = deepcopy(MOTION["paths"][0])
    mechanism = path["mechanism"]
    mechanism["joints"]["other"] = {
        "kind": "revolute", "axis": [0, 1, 0], "origin": [0, 10.32, 0],
    }
    mechanism["links"].append({**mechanism["links"][0], "follower": "other"})
    with pytest.raises(ValueError, match="exactly one bevel pair"):
        bevel_train(path, 4)


def test_explicit_moves_cannot_specify_a_bevel_mesh():
    path = {"id": "lift", "moves": [{"part": "wheel", "translate": [0, 0, 1]}]}
    with pytest.raises(ValueError, match="mechanism"):
        bevel_train(path, 4)
