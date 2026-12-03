"""Region test pieces (`TEST_PIECES`, hotend_engine.region_pieces): the declaration is read
strictly before the script runs; at build each region is cut from the part, checked (one
solid, stands flat, the opening whole with its margin) and written as test_pieces.brep and
test_pieces.json, and a piece that is not offered is a note that never holds the model back.

Synthetic shapes and the invented sample_phone only."""

from __future__ import annotations

import json
import shutil

import pytest
from conftest import (
    MODELS,
    X2D_CONTEXT,
    build_request,
    prepare_job,
    run_all,
    run_worker,
)

from hotend_engine.errors import ModelError
from hotend_engine.model import (
    check_declared_parts,
    load_model,
)

CASE = (MODELS / "region_case.py").read_text(encoding="utf-8")


def case_with(declaration: str) -> str:
    return CASE.replace("# TEST_PIECES", declaration)


def box(center, size, **more) -> dict:
    return {"part": "case", "box": {"center": center, "size": size}, "tests": ["cam_w"], **more}


# Around the floor's opening with 7 mm round it; through its middle; across two walls; a
# 1 mm sliver of a wall; a strip of a wall too narrow to stand as drawn.
PIECES_A = {
    "opening": box([0, 0, 1], [74, 34, 4], label="Camera opening"),
    "half": box([30, 0, 1], [40, 34, 4]),
    "ribs": box([0, 0, 6], [120, 30, 4]),
    "sliver": box([49, 0, 6], [1, 4, 4]),
}
PIECES_B = {"side": box([49, 0, 6.5], [6, 8, 7])}
# Around the plateau the build used; a feature it did not use; one the phone does not have; a
# device it did not use.
UNUSED = {
    "camera": {"part": "back", "around": "sample_phone.camera_plateau"},
    "flash": {"part": "back", "around": "sample_phone.flash"},
    "nothing": {"part": "back", "around": "sample_phone.no_such_feature"},
    "other": {"part": "back", "around": "other_phone.camera"},
}


@pytest.fixture(scope="module")
def pieces(tmp_path_factory):
    root = tmp_path_factory.mktemp("region_pieces")
    specs = {}
    for name, source in (
        ("case_a", case_with(f"TEST_PIECES = {json.dumps(PIECES_A)}")),
        ("case_b", case_with(f"TEST_PIECES = {json.dumps(PIECES_B)}")),
        ("case_none", CASE),
    ):
        job = prepare_job(root / name, build_request())
        (job / "model.py").write_text(source, encoding="utf-8")
        specs[name] = (job, False)
    for name, shift in (("phone", 0.0), ("phone_moved", 5.0)):
        job = prepare_job(root / name, build_request(params={"shift": shift}), "region_phone.py")
        specs[name] = (job, False)
    # Regions around what the build did not use: never a model error, a note each.
    job = prepare_job(root / "phone_unused", build_request(), "region_phone.py")
    phone = (job / "model.py").read_text(encoding="utf-8")
    start = phone.index("TEST_PIECES = ")
    end = phone.index("\n\n", start)
    (job / "model.py").write_text(
        phone[:start] + f"TEST_PIECES = {json.dumps(UNUSED)}" + phone[end:], encoding="utf-8")
    specs["phone_unused"] = (job, False)
    return run_all(specs)


def by_name(job) -> dict:
    return {piece["name"]: piece for piece in job.result["test_pieces"]}


def test_a_region_round_the_opening_is_one_flat_piece_offered_as_the_part_prints(pieces):
    job = pieces["case_a"]
    assert job.result["status"] == "ok", job.result.get("error")
    piece = by_name(job)["opening"]
    assert piece["ok"] and piece["reason"] == ""
    assert piece["piece"] == "case_opening" and piece["label"] == "Camera opening"
    assert piece["tests"] == ["cam_w"]
    # The floor 74 x 34 x 2 less the opening 60 x 20; it lies as the case does.
    assert piece["volume"] == pytest.approx((74 * 34 - 60 * 20) * 2, rel=1e-6)
    assert piece["contact_mm2"] == pytest.approx(74 * 34 - 60 * 20, rel=1e-6)
    assert piece["same_orientation"] is True and piece["up"] == [0.0, 0.0, 1.0]
    assert job.result["artifacts"]["test_pieces"] == "test_pieces.brep"
    assert job.result["artifacts"]["test_pieces_index"] == "test_pieces.json"
    index = json.loads((job.dir / "test_pieces.json").read_text(encoding="utf-8"))
    # Only the piece that is offered, in the form of model.parts.json.
    assert [entry["name"] for entry in index["parts"]] == ["case_opening"]
    assert index["print"]["orientations"] == {"case_opening": [0.0, 0.0, 1.0]}


@pytest.mark.parametrize(("name", "reason"), [
    ("half", "the region cuts through an opening of 'case' or leaves less than 5 mm round it"),
    ("ribs", "the region cuts 'case' into 2 pieces; move or grow it"),
    ("sliver", "the piece of 'case' has no flat face that it stands on steadily"),
])
def test_a_region_that_fails_a_check_is_a_note_and_holds_nothing_back(pieces, name, reason):
    job = pieces["case_a"]
    piece = by_name(job)[name]
    assert not piece["ok"] and reason in piece["reason"]
    rows = [row for row in job.result["checks"]
            if row["id"] == "test_piece" and row["data"]["piece"] == name]
    assert len(rows) == 1
    row = rows[0]
    assert row["status"] == "warn" and row["severity"] == "warning" and row["part"] == "case"
    assert row["message"].startswith(f"The test piece '{name}' of 'case' is not offered: ")
    assert reason in row["message"]
    # The model itself is as good as before.
    assert job.result["status"] == "ok"


def test_a_piece_that_cannot_stand_as_the_part_prints_is_turned_and_says_so(pieces):
    piece = by_name(pieces["case_b"])["side"]
    # 2 x 8 mm as drawn is under 20 mm2; on its side 8 x 7 mm lies flat.
    assert piece["ok"] and piece["same_orientation"] is False
    assert piece["contact_mm2"] == pytest.approx(56.0, rel=1e-6)
    assert abs(piece["up"][0]) == pytest.approx(1.0)


def test_a_model_without_test_pieces_answers_as_before(pieces):
    result = pieces["case_none"].result
    assert "test_pieces" not in result
    assert "test_pieces" not in result["artifacts"]
    assert not [row for row in result["checks"] if row["id"] == "test_piece"]
    assert not (pieces["case_none"].dir / "test_pieces.brep").exists()


def test_print_preparation_lays_a_piece_out_unchanged(pieces, tmp_path):
    """The engine's prepare op takes test_pieces.brep and .json as a model's files."""
    built = pieces["case_a"].dir
    job = prepare_job(tmp_path / "prepare", {
        "protocol": 0, "op": "prepare", "context": X2D_CONTEXT, "views": [], "threemf": False})
    shutil.copy(built / "test_pieces.brep", job / "model.brep")
    shutil.copy(built / "test_pieces.json", job / "model.parts.json")
    result = run_worker(job).result
    assert result["status"] == "ok", result.get("error")
    [orientation] = result["orientations"]
    assert orientation["part"] == "case_opening" and orientation["up"] == [0.0, 0.0, 1.0]
    assert [item["part"] for item in result["plates"][0]["items"]] == ["case_opening"]


def test_a_piece_around_the_camera_plateau_holds_its_clear_zone_with_the_margin(pieces):
    from build123d import import_brep

    job = pieces["phone"]
    piece = by_name(job)["camera"]
    assert piece["ok"], piece["reason"]
    # `tests` left out: the plateau's own question.
    assert piece["tests"] == ["sample_phone_camera_plateau"]
    assert piece["label"] == "Camera opening" and piece["same_orientation"]
    [solid] = list(import_brep(job.dir / "test_pieces.brep"))
    outer = solid.bounding_box()
    [face] = [f for f in solid.faces() if f.inner_wires() and abs(f.normal_at().Z) > 0.99][:1]
    hole = face.inner_wires()[0].bounding_box()
    plate_top = 70.0  # the plate is 140 long, centred on the phone
    # The opening (outline and clear zone, with the clearance) with 5 mm round it, as far
    # as the plate reaches.
    assert outer.min.X == pytest.approx(hole.min.X - 5, abs=1e-3)
    assert outer.max.X == pytest.approx(hole.max.X + 5, abs=1e-3)
    assert outer.min.Y == pytest.approx(hole.min.Y - 5, abs=1e-3)
    assert outer.max.Y == pytest.approx(min(hole.max.Y + 5, plate_top), abs=1e-3)


def test_a_piece_around_a_feature_follows_where_the_device_is_placed(pieces):
    from build123d import import_brep

    boxes = []
    for name in ("phone", "phone_moved"):
        [solid] = list(import_brep(pieces[name].dir / "test_pieces.brep"))
        boxes.append(solid.bounding_box())
    assert boxes[1].min.Y - boxes[0].min.Y == pytest.approx(5.0, abs=1e-3)
    assert boxes[1].min.X == pytest.approx(boxes[0].min.X, abs=1e-3)


# --- the declaration ----------------------------------------------------------------------

SCRIPT = '''
PARAMS = {"cam_w": {"default": 60.0, "min": 40.0, "max": 80.0, "provenance": "guessed"}}
CONTRACT = {"protocol": 0, "name": "Case", "parts": ["case"], "requirements": [
    {"id": "camera_fit", "kind": "dimension", "part": "case", "name": "camera opening",
     "value": 60.0, "provenance": "guessed", "params": ["cam_w"]}]}
%s
def build(p, ctx):
    return None
'''
BOX = {"center": [0, 0, 1], "size": [74, 34, 4]}
AROUND = "sample_phone.camera_plateau"


def declared(pieces) -> str:
    """A TEST_PIECES line with `pieces` written as a literal."""
    return "TEST_PIECES = " + json.dumps(pieces)


def one(**more) -> dict:
    return {"part": "case", "box": BOX, "tests": ["cam_w"], **more}


def load(tmp_path, declaration: str):
    path = tmp_path / "model.py"
    path.write_text(SCRIPT.replace("%s", declaration), encoding="utf-8")
    return load_model(path)


def test_a_declaration_is_read_as_a_literal_without_running_the_script(tmp_path):
    model = load(tmp_path, declared({
        "camera": one(tests=["cam_w", "camera_fit"], label="Camera"),
        "plateau": {"part": "case", "around": AROUND}}))
    camera, plateau = model.test_pieces.pieces["camera"], model.test_pieces.pieces["plateau"]
    assert camera.tests == ("cam_w", "camera_fit") and camera.margin == 5.0
    assert plateau.tests is None and plateau.around == AROUND
    assert model.declaration_lines["TEST_PIECES"] == 6
    # A test named by the plateau's own question id is known too.
    load(tmp_path, declared({"p": {"part": "case", "around": AROUND,
                                   "tests": ["sample_phone_camera_plateau"]}}))


@pytest.mark.parametrize(("declaration", "fragment"), [
    ("TEST_PIECES = dict(camera=1)", "TEST_PIECES must be a literal dict"),
    (declared({name: one() for name in "abcde"}), "Dictionary should have at most 4 items"),
    (declared({"camera": one(around=AROUND)}), "give exactly one of around or box"),
    (declared({"camera": {"part": "case"}}), "give exactly one of around or box"),
    (declared({"camera": {"part": "case", "box": BOX}}), "a box needs tests"),
    (declared({"camera": one(margin=1)}),
     "camera.margin: Input should be greater than or equal to 2"),
    (declared({"camera": one(box={"center": [0, 0, 1], "size": [74, 34, 0.5]})}),
     "camera.box.size.2"),
    (declared({"camera": one(tests=[])}), "camera.tests: Tuple should have at least 1 item"),
    (declared({"camera": one(tests=["cam_h"])}),
     "TEST_PIECES 'camera' tests 'cam_h', which is neither a size in PARAMS nor a requirement"),
    (declared({"camera": {"part": "case", "around": "sample_phone"}}),
     "camera.around: String should match pattern"),
    (declared({"camera": one(label="Camera\nPrint now")}), "label must be plain text on one line"),
    (declared({"camera": one(label="Camera \u202e")}), "label must be plain text on one line"),
    (declared({"camera": one(label="x" * 61)}),
     "camera.label: String should have at most 60 characters"),
    (declared({"a_region_name_that_is_long": one(part="case_part_named_at_length")}),
     "longer than 32 characters"),
    (declared({"camera": one(colour="red")}), "camera.colour: Extra inputs are not permitted"),
])
def test_a_junk_declaration_fails_the_build_and_names_the_field(tmp_path, declaration, fragment):
    with pytest.raises(ModelError) as caught:
        load(tmp_path, declaration)
    assert caught.value.type == "TestPiecesError"
    assert fragment in caught.value.message, caught.value.message
    assert caught.value.line == 6


def test_a_piece_of_a_part_build_did_not_return_fails(tmp_path):
    model = load(tmp_path, declared({"camera": one(part="lid")}))
    with pytest.raises(ModelError) as caught:
        check_declared_parts(model, ["case"])
    assert caught.value.type == "TestPiecesError"
    assert caught.value.message == "TEST_PIECES names part(s) 'lid', but build returned 'case'"


@pytest.mark.parametrize(("name", "reason"), [
    ("flash", ("the build did not use the feature 'flash' of 'sample_phone'; take it with "
               "ctx.component('sample_phone').feature('flash') and cut its opening")),
    ("nothing", "the device 'sample_phone' has no feature 'no_such_feature'"),
    ("other", "the build did not use the device 'other_phone'"),
])
def test_a_piece_around_what_the_build_did_not_use_is_a_note_never_a_model_error(
        pieces, name, reason):
    job = pieces["phone_unused"]
    assert job.result["status"] == "ok", job.result.get("error")
    piece = by_name(job)[name]
    assert not piece["ok"] and piece["reason"] == reason
    assert "could not cut it" not in piece["reason"]
    [row] = [row for row in job.result["checks"]
             if row["id"] == "test_piece" and row["data"]["piece"] == name]
    assert row["message"] == f"The test piece '{name}' of 'back' is not offered: {reason}."
    # The piece round what the build used is offered beside them.
    assert by_name(job)["camera"]["ok"]
    index = json.loads((job.dir / "test_pieces.json").read_text(encoding="utf-8"))
    assert [entry["name"] for entry in index["parts"]] == ["back_camera"]


def test_a_test_naming_neither_a_size_nor_a_requirement_stays_a_declaration_error(tmp_path):
    # Around a feature, its question is a known name; anything else is not.
    with pytest.raises(ModelError) as caught:
        load(tmp_path, declared({"camera": {"part": "case", "around": AROUND,
                                            "tests": ["sample_phone_flash"]}}))
    assert caught.value.type == "TestPiecesError" and caught.value.line == 6
    assert "neither a size in PARAMS nor a requirement" in caught.value.message
