"""CONTRACT, ASSEMBLY and PRINT: validated strictly before the script runs, and the
contract's requirements measured on the solids when the request asks (`checks.contract`)."""

from __future__ import annotations

import pytest
from build123d import Align, Box, Pos

from hotend_engine.checks import CHECK_IDS, OPTIONAL_CHECK_IDS, CheckEnv, run_checks
from hotend_engine.checks.contract import contract_questions
from hotend_engine.context import BuildContext
from hotend_engine.errors import ModelError
from hotend_engine.model import check_declared_parts, load_model
from hotend_engine.parts import NamedPart
from hotend_engine.request import CheckOptions
from hotend_engine.tessellate import tessellate
from hotend_fit.contract import parse_contract

BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)

SCRIPT = '''
PARAMS = {"size": {"default": 30.0, "min": 20.0, "max": 60.0, "provenance": "guessed"}}
%s
def build(p, ctx):
    return None
'''
GOOD_CONTRACT = ('CONTRACT = {"protocol": 0, "name": "Box", "parts": ["box"], '
                 '"requirements": [%s]}')
CAVITY = ('{"id": "holds", "kind": "cavity_min", "part": "box", "size": [20.0, 20.0, 5.0], '
          '"provenance": "measured"}')


def load(tmp_path, declarations: str):
    path = tmp_path / "model.py"
    path.write_text(SCRIPT % declarations, encoding="utf-8")
    return load_model(path)


# --- validation --------------------------------------------------------------------------------


def test_valid_declarations_are_read_from_the_source_without_running_it(tmp_path):
    model = load(tmp_path, "\n".join([
        GOOD_CONTRACT % CAVITY, "",
        'ASSEMBLY = {"lid": {"mate": "box.rim", "note": "snaps on"}}',
        'PRINT = {"lid": {"up": "-z"}, "box": {"up": [0, 1, 0]}}',
    ]))
    assert model.contract.name == "Box" and model.contract.requirements[0].id == "holds"
    assert model.assembly.mates["lid"].part == "box"
    assert model.print_hints.parts["lid"].vector == (0.0, 0.0, -1.0)
    assert model.print_hints.parts["box"].vector == (0.0, 1.0, 0.0)
    assert model.declaration_lines == {"CONTRACT": 3, "ASSEMBLY": 5, "PRINT": 6}
    # A model that declares nothing is as before.
    plain = load(tmp_path, "")
    assert plain.contract is None and plain.assembly is None and plain.print_hints is None


@pytest.mark.parametrize(("declaration", "error_type", "fragment"), [
    (GOOD_CONTRACT % CAVITY.replace("20.0, 20.0, 5.0", '20.0, "wide", 5.0'),
     "ContractError", "requirements.0.cavity_min.size.1: Input should be a valid number"),
    (GOOD_CONTRACT % CAVITY.replace("cavity_min", "cavity"),
     "ContractError", "requirements.0: Input tag 'cavity' found using 'kind'"),
    (GOOD_CONTRACT % CAVITY.replace('"measured"', '"sure", "colour": "red"'),
     "ContractError", "requirements.0.cavity_min.colour: Extra inputs are not permitted"),
    (GOOD_CONTRACT % CAVITY.replace('"part": "box"', '"part": "lid"'),
     "ContractError", "requirement 'holds' names part 'lid', which is not in parts (box)"),
    ('CONTRACT = {"protocol": 0, "name": "Box", "parts": ["box", 7], "requirements": []}',
     "ContractError", "parts.1: Input should be a valid string"),
    ('CONTRACT = {"name": "Box"}', "ContractError", "parts: Field required"),
    ('CONTRACT = "it holds a power strip"', "ContractError", "CONTRACT is not valid: value:"),
    ("CONTRACT = dict(name='Box')", "ContractError", "CONTRACT must be a literal dict"),
    (GOOD_CONTRACT % "" + "\nCONTRACT = {}", "ContractError", "assigned more than once"),
    ('ASSEMBLY = {"lid": {"mate": 5}}', "AssemblyError", "lid.mate: Input should be a valid"),
    ('ASSEMBLY = {"lid": {"mate": "box.rim", "glue": True}}',
     "AssemblyError", "lid.glue: Extra inputs are not permitted"),
    ('ASSEMBLY = {"lid": {"mate": "lid.rim"}}', "AssemblyError", "cannot mate with itself"),
    ('PRINT = {"box": {"up": "sideways"}}', "PrintError", "box.up: Input should be '+x'"),
    ('PRINT = {"box": {"up": [0, 0, 0]}}', "PrintError", "up must not be the zero vector"),
    ('PRINT = {"box": "flat"}', "PrintError", "box: Input should be a valid dictionary"),
    ('PRINT = {"box": {"up": "+z"}, "Lid!": {"up": "+z"}}', "PrintError", "Lid!"),
])
def test_junk_declarations_fail_the_build_and_name_the_field(tmp_path, declaration,
                                                              error_type, fragment):
    with pytest.raises(ModelError) as caught:
        load(tmp_path, declaration)
    assert caught.value.type == error_type
    assert fragment in caught.value.message, caught.value.message
    assert caught.value.line is not None and caught.value.line >= 3


def test_a_declaration_that_names_a_part_build_did_not_return_fails(tmp_path):
    model = load(tmp_path, GOOD_CONTRACT % CAVITY)
    check_declared_parts(model, ["box", "lid"])
    with pytest.raises(ModelError) as caught:
        check_declared_parts(model, ["case"])
    assert caught.value.type == "ContractError" and caught.value.line == 3
    assert caught.value.message == "CONTRACT names part(s) 'box', but build returned 'case'"
    for text, error_type in (('ASSEMBLY = {"lid": {"mate": "box"}}', "AssemblyError"),
                             ('PRINT = {"lid": {"up": "-z"}}', "PrintError")):
        with pytest.raises(ModelError) as caught:
            check_declared_parts(load(tmp_path, text), ["box"])
        assert caught.value.type == error_type and "'lid'" in caught.value.message


def test_a_junk_contract_is_a_model_error_of_the_build(builds):
    job = builds["broken_contract"]
    assert job.returncode == 0, job.stderr
    result = job.result
    assert result["status"] == "model_error" and result["parts"] == []
    error = result["error"]
    assert error["type"] == "ContractError" and error["line"] == 9
    assert error["message"] == (
        "CONTRACT is not valid: requirements.0.cavity_min.size.1: Input should be a valid "
        "number, unable to parse string as a number")
    # Nothing was built: the script did not run.
    assert job.files() == {"model.py", "request.json", "result.json"}


# --- the requirements measured on the solids -------------------------------------------------


def rows(result: dict) -> dict[str, dict]:
    found = [c for c in result["checks"] if c["id"] == "contract"]
    assert all(c["data"]["kind"] == "requirement" for c in found)
    return {c["data"]["requirement"]: c for c in found}


def test_every_requirement_is_a_check_with_its_provenance(builds):
    job = builds["print_hint"]
    assert job.returncode == 0, job.stderr
    result = job.result
    found = rows(result)
    assert list(found) == ["card_fits", "brick_fits", "fits_the_shelf", "fits_the_slot",
                           "tray_walls", "post_reaches", "dome_clicks_on"]
    assert {name: row["status"] for name, row in found.items()} == {
        "card_fits": "pass", "brick_fits": "fail", "fits_the_shelf": "pass",
        "fits_the_slot": "fail", "tray_walls": "warn", "post_reaches": "skipped",
        "dome_clicks_on": "fail",
    }
    assert all(row["severity"] == "error" for row in found.values())
    # An unmet requirement that is not a guess stops the build like any failed check.
    assert result["status"] == "check_error"

    fits = found["card_fits"]
    assert fits["part"] == "tray" and fits["data"]["provenance"] == "measured"
    assert fits["data"]["requirement_kind"] == "cavity_min" and fits["data"]["met"] is True
    assert fits["data"]["params"] == ["inside"] and fits["data"]["question"] is None
    assert fits["message"] == ("Requirement 'card_fits' (measured) is met: a 40 x 40 x 8 mm "
                               "cuboid fits inside 'tray'.")

    brick = found["brick_fits"]
    assert brick["data"]["met"] is False and brick["data"]["fits_at_most"]["x"] == 40.0
    assert brick["message"] == (
        "Requirement 'brick_fits' (measured) is not met: no 45 x 40 x 8 mm cuboid fits "
        "inside 'tray' (something stands in the free space); with the other two sizes "
        "kept, at most about 40.0 mm along X fits.")

    assert found["fits_the_shelf"]["data"]["actual"] == [44.0, 44.0, 10.0]
    slot = found["fits_the_slot"]
    assert slot["part"] == "post" and slot["data"]["provenance"] == "standard"
    assert "20.00 mm too large along Z" in slot["message"]

    walls = found["tray_walls"]
    assert walls["data"]["met"] is True and walls["data"]["thinnest"] == pytest.approx(2.0)
    assert "(style) is met: thinnest wall found is 2.00 mm; the minimum is 1.20 mm" in (
        walls["message"])

    # Not checkable: said with its reason, never passed and never left out.
    reach = found["post_reaches"]
    assert reach["status"] == "skipped" and reach["data"]["met"] is None
    assert reach["message"].startswith("Not checkable: requirement 'post_reaches'")
    assert reach["data"]["not_checkable"] is True
    assert "has no place on the solid" in reach["data"]["reason"]
    assert reach["data"]["reason"] in reach["message"]

    snap = found["dome_clicks_on"]
    assert snap["part"] is None and snap["data"]["parts"] == ["post", "dome"]
    assert snap["message"] == (
        "Requirement 'dome_clicks_on' (standard) is not met: the model has no snap lid card "
        "with a snap fit between 'post' and 'dome'.")


def test_a_requirement_that_rests_on_a_guess_is_a_question_for_the_user(builds):
    result = builds["print_hint"].result
    walls = rows(result)["tray_walls"]
    question = {
        "requirement": "tray_walls", "guessed_params": ["wall"],
        "text": "The wall of 'tray' of at least 1.2 mm depends on a value that was guessed "
                "(wall). You can use this estimate or refine it.",
    }
    # Met, and still only a warning: a guess that holds proves nothing.
    assert walls["status"] == "warn" and walls["data"]["question"] == question
    assert walls["message"].endswith("It rests on a guess: " + question["text"])
    assert result["questions"] == [question]


def test_the_cable_box_contract_is_measured_and_its_guesses_are_asked(builds):
    job = builds["cable_box_asked"]
    assert job.returncode == 0, job.stderr
    result = job.result
    assert result["status"] == "ok"
    found = rows(result)
    assert {name: (row["status"], row["data"]["met"]) for name, row in found.items()} == {
        "holds_power_strip": ("warn", True), "cables_pass": ("warn", None),
        "lid_snaps": ("warn", True), "lid_screwed": ("pass", True),
        "walls_print": ("pass", True),
    }
    # The bundled example meets its own inside size: the screw boss stands in a post
    # outside the inside, so the 120 x 60 x 36 mm the contract asks for goes in (it is
    # still a warning only because the size is a guess).
    strip = found["holds_power_strip"]
    assert "is met: a 120 x 60 x 36 mm cuboid fits inside 'box'" in strip["message"]
    assert "fits_at_most" not in strip["data"]
    assert "It rests on a guess: " in strip["message"]
    assert found["cables_pass"]["data"]["not_checkable"] is True

    snaps = found["lid_snaps"]
    assert "is met: the snap lid card with a snap fit between 'box' and 'lid' is built by" in (
        snaps["message"])
    (card,) = snaps["data"]["cards"]
    assert card["joint_ok"] and card["pairs_failed"] == 0 and card["pairs"] > 0
    assert found["lid_screwed"]["data"]["provenance"] == "standard"

    assert [q["requirement"] for q in result["questions"]] == [
        "holds_power_strip", "cables_pass", "lid_snaps"]
    assert all(q["text"] for q in result["questions"])


def test_nothing_changes_for_a_request_that_does_not_ask(builds):
    plain = builds["lidded_box"].result
    assert "questions" not in plain
    assert "contract" not in {c["id"] for c in plain["checks"]}
    assert "contract" not in CHECK_IDS and OPTIONAL_CHECK_IDS == ("contract",)
    # Asked of a model that declares no contract: said, not passed over.
    asked = builds["lidded_box_asked"].result
    (row,) = [c for c in asked["checks"] if c["id"] == "contract"]
    assert row["status"] == "skipped" and row["message"] == (
        "Skipped: the model declares no CONTRACT.")
    # Its guessed sizes are still guesses: each is asked about by its own name.
    guessed = [name for name, spec in asked["param_specs"].items()
               if spec["provenance"] == "guessed"]
    assert guessed and [q["requirement"] for q in asked["questions"]] == [
        f"param_{name}" for name in guessed]
    assert all(q["text"].endswith("is Hotend's guess. Use this estimate or adjust it in Sizes.") for q in asked["questions"])


def env_for(shapes: dict, requirements: list[dict], specs: dict | None = None, **options):
    parts = [NamedPart(name, shape, "#4c78a8") for name, shape in shapes.items()]
    parsed = parse_contract({"protocol": 0, "name": "Test", "parts": list(shapes),
                             "requirements": requirements})
    return CheckEnv(parts, BuildContext(None, None, None), CheckOptions(**options),
                    tessellate(parts), None, contract=parsed, param_specs=specs or {})


@pytest.mark.parametrize(("axis", "bound", "value"), [
    ("x", "min", -10), ("x", "max", -4), ("y", "min", 0),
    ("y", "max", 8), ("z", "min", -1), ("z", "max", 3),
])
def test_position_measures_the_signed_world_bound_of_the_named_part(axis, bound, value):
    target = {"id": "datum", "kind": "position", "part": "p", "provenance": "measured",
              "axis": axis, "bound": bound, "value": value}
    parts = {"p": Pos(-7, 4, 1) * Box(6, 8, 4), "other": Box(40, 40, 40)}
    (row,) = run_checks(env_for(parts, [target], only=("contract",)))
    assert row.status == "pass" and row.data["met"] is True
    assert row.data["requirement_kind"] == "position"
    assert (row.data["axis"], row.data["bound"]) == (axis, bound)
    assert row.data["actual"] == value and row.data["error_mm"] == 0
    assert row.data["tolerance"] == 0.1
    side = "minimum" if bound == "min" else "maximum"
    assert f"{side} {axis.upper()} coordinate" in row.message


def test_position_proof_respects_estimated_inputs():
    from hotend_engine.use_contract import characteristic_state
    from hotend_fit.contract import UseCharacteristic

    proof = UseCharacteristic(id="place", part="p", feature="base", what="Locate the base",
                              proof={"requirement": "datum"})
    target = {"id": "datum", "kind": "position", "part": "p", "axis": "z", "bound": "min",
              "value": 0, "provenance": "measured", "params": ["height"]}
    for source, expected in (("measured", "checked"), ("guessed", "on_guess")):
        specs = {"height": {"default": 4, "provenance": source}}
        env = env_for({"p": Box(6, 8, 4, align=BOTTOM)}, [target], specs, only=("contract",))
        (row,) = run_checks(env)
        assert row.status == ("pass" if source == "measured" else "warn")
        requirements = {"datum": env.contract.requirements[0]}
        state, by, _ = characteristic_state(proof, requirements, [row.to_json()], specs, None)
        assert (state, by) == (expected, "contract:datum")


def test_position_detects_translation_independently_of_extent_and_target_hash():
    position = {"id": "datum", "kind": "position", "part": "p", "provenance": "measured",
                "axis": "x", "bound": "min", "value": -3, "tolerance": 0.125}
    width = {"id": "span", "kind": "dimension", "part": "p", "name": "width",
             "value": 6, "axis": "x", "provenance": "measured"}

    def check(dx, **change):
        parts = {"p": Pos(dx, 0, 0) * Box(6, 8, 4)}
        return run_checks(env_for(parts, [{**position, **change}, width], only=("contract",)))

    edge, span = check(0.125)
    moved, same_span = check(0.1250001)
    assert edge.status == span.status == same_span.status == "pass"
    assert moved.status == "fail" and moved.data["met"] is False
    assert float(moved.data["actual_decimal"]) > -2.875
    assert edge.data["target_sha256"] == moved.data["target_sha256"]
    for change in ({"axis": "y"}, {"bound": "max"}):
        wrong, _ = check(0, **change)
        assert wrong.status == "fail"
        assert wrong.data["target_sha256"] != edge.data["target_sha256"]

    # Legacy extent and name-only targets keep their original identity across upgrades.
    assert span.data["target_sha256"] == (
        "ee2625924fc9d2b606c111729f2aab5f30b527277746168f5d0b5e04bf34179d")
    del width["axis"]
    _, unlocated = check(0)
    assert unlocated.status == "skipped" and unlocated.data["met"] is None
    assert unlocated.data["target_sha256"] == (
        "2e20abd52024f297eefbc26f612fdf49460fe6f509e4c0c3c6ba2fb124738234")


@pytest.mark.parametrize("change", [
    {"axis": "w"}, {"bound": "center"}, {"value": True}, {"value": float("inf")},
    {"tolerance": 0}, {"tolerance": -1}, {"part": "missing"}, {"axis": None},
    {"bound": None}, {"kind": "dimension", "name": "width"},
])
def test_invalid_position_and_bound_on_dimension_are_rejected(change):
    target = {"id": "datum", "kind": "position", "part": "p", "provenance": "measured",
              "axis": "x", "bound": "max", "value": 8, **change}
    with pytest.raises(ValueError):
        parse_contract({"name": "Test", "parts": ["p"], "requirements": [target]})


def test_the_cavity_is_the_free_space_a_cuboid_goes_into():
    cup = Box(44, 34, 20, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
    post = Pos(15, 10, 2) * Box(6, 6, 18, align=BOTTOM)  # a boss in one corner

    def requirement(size):
        return {"id": "holds", "kind": "cavity_min", "part": "cup", "size": size,
                "provenance": "measured"}

    def met(shape, size):
        env = env_for({"cup": shape}, [requirement(size)], contract=True, only=("contract",))
        (result,) = run_checks(env)
        return result

    # Drawn exactly to size it holds the cuboid; a tenth more does not go in.
    original = met(cup, [40.0, 30.0, 18.0])
    changed = met(cup, [40.1, 30.0, 18.0])
    assert original.status == "pass" and changed.status == "fail"
    assert original.data["target_sha256"] != changed.data["target_sha256"]
    assert met(cup, [40.0, 30.0, 18.1]).status == "fail"
    # The boss takes the corner: the full size no longer fits, a narrower one does.
    blocked = met(cup + post, [40.0, 30.0, 18.0])
    assert blocked.status == "fail"
    assert original.data["target_sha256"] == blocked.data["target_sha256"]
    assert blocked.data["fits_at_most"] == {"x": 32.0, "y": 22.0, "z": 0.0}
    assert "at most about 32.0 mm along X, 22.0 mm along Y fits" in blocked.message
    assert met(cup + post, [32.0, 30.0, 18.0]).status == "pass"
    assert met(cup + post, [40.0, 22.0, 18.0]).status == "pass"
    # A solid block has no free space at all.
    solid = met(Box(44, 34, 20, align=BOTTOM), [1.0, 1.0, 1.0])
    assert solid.status == "fail" and "there is no free space inside it" in solid.message


def test_a_guessed_requirement_is_never_more_than_a_warning():
    cup = Box(44, 34, 20, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
    specs = {"width": {"default": 40.0, "provenance": "guessed"},
             "depth": {"default": 30.0, "provenance": "measured"}}
    requirements = [
        {"id": "own_tag", "kind": "cavity_min", "part": "cup", "size": [60.0, 30.0, 18.0],
         "provenance": "guessed"},
        {"id": "by_param", "kind": "outer_max", "part": "cup", "size": [50.0, 40.0, 25.0],
         "provenance": "measured", "params": ["width"]},
        {"id": "measured", "kind": "outer_max", "part": "cup", "size": [50.0, 40.0, 25.0],
         "provenance": "measured", "params": ["depth"]},
    ]
    env = env_for({"cup": cup}, requirements, specs, contract=True, only=("contract",))
    own, by_param, measured = run_checks(env)
    assert own.status == "warn" and "is NOT met" in own.message and own.data["met"] is False
    assert by_param.status == "warn" and "is met" in by_param.message
    assert by_param.data["question"]["guessed_params"] == ["width"]
    assert measured.status == "pass" and measured.data["question"] is None
    assert [q["requirement"] for q in contract_questions(env)] == ["own_tag", "by_param"]

    # Not asked for: no result at all. Named in `only`: it runs.
    silent = env_for({"cup": cup}, requirements, specs)
    assert "contract" not in {result.id for result in run_checks(silent)}
    named = env_for({"cup": cup}, requirements, specs, only=("contract",))
    assert [result.id for result in run_checks(named)] == ["contract"] * 3


CAM_W = {"default": 60.0, "min": 40.0, "max": 80.0, "unit": "mm", "label": "Camera width",
         "provenance": "guessed"}
SLAB = Box(100, 60, 10, align=BOTTOM) - Pos(0, 10, 0) * Box(60, 20, 10, align=BOTTOM)


def test_a_guessed_size_no_requirement_lists_is_asked_by_its_own_name():
    """A guess the part rests on is asked about even when no requirement names it."""
    specs = {"cam_w": CAM_W, "wall": {"default": 2.0, "unit": "mm", "label": "Wall",
                                      "provenance": "style"}}
    env = env_for({"case": SLAB}, [], specs, contract=True, only=("contract",))
    env.params = {"cam_w": 60.0, "wall": 2.0}
    assert contract_questions(env) == [{
        "requirement": "param_cam_w", "guessed_params": ["cam_w"],
        "text": "Camera width 60 mm is Hotend's guess. Use this estimate or adjust it in Sizes."}]
    # The value is the one the version was built with, not the default.
    env.params = {"cam_w": 67.5, "wall": 2.0}
    (question,) = contract_questions(env)
    assert question["text"].startswith("Camera width 67.5 mm is Hotend's guess.")
    # Without a contract the guess is still asked about.
    env.contract = None
    assert [q["requirement"] for q in contract_questions(env)] == ["param_cam_w"]


def test_a_guessed_dimension_says_what_to_measure_before_it_says_not_checkable():
    specs = {"cam_w": CAM_W,
             "cam_h": {**CAM_W, "default": 20.0, "label": "Camera height"}}
    requirements = [{"id": "camera_opening", "kind": "dimension", "part": "case",
                     "name": "camera opening width", "value": 60.0, "provenance": "guessed",
                     "params": ["cam_w"], "note": "width of the bump"}]
    env = env_for({"case": SLAB}, requirements, specs, contract=True, only=("contract",))
    env.params = {"cam_w": 60.0, "cam_h": 20.0}
    (row,) = run_checks(env)
    question = row.data["question"]
    # The note is the assistant's own words, after Hotend's sentence: never "To measure:".
    assert question["text"].endswith(". You can use this estimate or refine it. Note: width of the bump")
    assert "To measure" not in question["text"]
    assert question["guessed_params"] == ["cam_w"]
    assert row.status == "warn" and row.data["not_checkable"] is True
    assert row.data["note"] == "width of the bump"
    assert row.data["met"] is None
    assert row.data["value"] == 60.0 and row.data["tolerance"] == 0.1
    # The message leads with the question; "not checkable" and the reason come after.
    assert row.message.startswith(question["text"] + " Not checkable: ")
    assert row.data["reason"] in row.message
    # The guess a requirement rests on comes first, then the one no requirement lists.
    assert [(q["requirement"], q["guessed_params"]) for q in contract_questions(env)] == [
        ("camera_opening", ["cam_w"]), ("param_cam_h", ["cam_h"])]


def test_a_requirement_whose_measurement_crashes_holds_the_version_back(monkeypatch):
    """A measurement that raises must not leave a measured requirement `skipped`."""
    import importlib

    contract_check = importlib.import_module("hotend_engine.checks.contract")
    from hotend_engine.checks import has_blocking_failure

    def broken(env, requirement):
        raise ZeroDivisionError("boom")

    monkeypatch.setitem(contract_check._MEASURES, "cavity_min", broken)
    cup = Box(44, 34, 20, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
    env = env_for({"cup": cup}, [{"id": "holds", "kind": "cavity_min", "part": "cup",
                                  "size": [40.0, 30.0, 18.0], "provenance": "measured"}],
                  contract=True, only=("contract",))
    (result,) = run_checks(env)
    assert result.status == "fail" and result.severity == "error"
    assert has_blocking_failure([result])
    assert result.data["could_not_run"] is True
    assert result.data["exception"] == "ZeroDivisionError: boom"
    assert "not proven" in result.message and "boom" not in result.message


def test_a_requirement_that_cannot_be_checked_is_reported_with_its_reason(monkeypatch):
    """`opening` and `lid_seat`, two dimensions named in words, were once reported only as
    skipped. Every requirement the check cannot
    evaluate is a result marked not checkable, with the reason, and never a pass."""
    import importlib

    contract_check = importlib.import_module("hotend_engine.checks.contract")
    from hotend_engine.checks import has_blocking_failure

    cup = Box(44, 34, 20, align=BOTTOM) - Pos(0, 0, 2) * Box(40, 30, 20, align=BOTTOM)
    specs = {"inner": {"default": 40.0, "provenance": "guessed"}}
    requirements = [
        {"id": "opening", "kind": "dimension", "part": "cup", "name": "inside diameter",
         "value": 40.0, "provenance": "measured"},
        {"id": "lid_seat", "kind": "dimension", "part": "cup", "name": "plug ring",
         "value": 40.0, "provenance": "calibrated", "params": ["inner"]},
        {"id": "holds", "kind": "cavity_min", "part": "cup", "size": [40.0, 30.0, 18.0],
         "provenance": "measured"},
    ]
    # A kind this check has no measurement for (a future one): not checkable, not a crash.
    monkeypatch.delitem(contract_check._MEASURES, "cavity_min")
    env = env_for({"cup": cup}, requirements, specs, contract=True, only=("contract",))
    opening, seat, holds = run_checks(env)
    assert [r.data["requirement"] for r in (opening, seat, holds)] == [
        "opening", "lid_seat", "holds"]
    for result in (opening, seat, holds):
        assert result.data["not_checkable"] is True and result.data["met"] is None
        assert result.data["reason"] and result.data["reason"] in result.message
        assert "Not checkable: " in result.message
        assert result.status != "pass"
    assert opening.message.startswith("Not checkable: ")
    assert holds.message.startswith("Not checkable: ")
    # Resting on a guess, what to measure comes first.
    assert seat.message.startswith(seat.data["question"]["text"] + " Not checkable: ")
    assert opening.status == "skipped"
    assert "('inside diameter') has no place on the solid" in opening.data["reason"]
    # Resting on a guess it is a warning with the question, and still not checkable.
    assert seat.status == "warn" and "is not checkable" in seat.message
    assert seat.data["question"]["guessed_params"] == ["inner"]
    assert holds.status == "skipped"
    assert holds.data["reason"] == "Hotend has no measurement for a requirement of kind " \
        "`cavity_min`"
    assert not has_blocking_failure([opening, seat, holds])


def test_high_end_witness_requires_a_single_straight_slope_and_retains_the_base():
    from build123d import Plane, Polygon, extrude

    def profile(points):
        return Pos(3, -5, 7) * extrude(Plane.YZ * Polygon(*points, align=None), amount=13)

    def witness(shape):
        target = {"id": "span", "kind": "dimension", "part": "shim", "name": "stock",
                  "value": 9, "axis": "z", "provenance": "measured"}
        row, = run_checks(env_for({"shim": shape}, [target], only=("contract",)))
        assert row.status == "pass"
        return row.data.get("sloped_top")

    for low in (0, 2.25):
        points = [(-20, 0), (20, 0)] + ([(20, low)] if low else []) + [(-20, 9)]
        assert witness(profile(points)) == {
            "axis": "y", "high": "min", "base": 7, "low": 7 + low,
            "x": [3, 16], "y": [-25, 15],
        }
    for points in [
        [(-20, 0), (20, 0), (20, 9), (-20, 9)],  # flat
        [(-20, 0), (20, 0), (20, 3), (0, 3), (0, 9), (-20, 9)],  # step
        [(-20, 0), (20, 0), (20, 3), (-17, 9)],  # inclined side
        [(-20, 0), (20, 0), (20, 3), (4, 6), (-20, 9)],  # kinked
        [(-20, 0), (20, 0), (10, 9), (-15, 9)],  # tapered sides
    ]:
        assert witness(profile(points)) is None


def test_offset_is_a_signed_relative_axis_measurement_even_when_both_extents_match():
    target = {"kind": "offset", "id": "pitch", "between": ["rear", "front"],
              "axis": "y", "bounds": ["max", "min"], "value": -16, "tolerance": 0.125,
              "provenance": "measured"}

    def check(shift=0.0, gap=0.0, **changes):
        shapes = {"rear": Pos(0, 7 + shift, 0) * Box(10, 4, 2),
                  "front": Pos(0, -4 + shift + gap, 0) * Box(10, 6, 2)}
        env = env_for(shapes, [{**target, **changes}], only=("contract",))
        return run_checks(env)[0]

    correct = check()
    assert correct.status == check(shift=-50).status == check(gap=0.125).status == "pass"
    assert correct.part is None and correct.data["parts"] == ["rear", "front"]
    assert (correct.data["start"], correct.data["end"], correct.data["actual"]) == (9, -7, -16)
    wrong = check(gap=0.1250001)
    assert wrong.status == "fail" and wrong.data["met"] is False
    assert float(wrong.data["actual_decimal"]) > -15.875
    assert wrong.data["target_sha256"] == correct.data["target_sha256"]
    assert "front.min - rear.max" in wrong.message
    for change in ({"bounds": ["min", "max"]}, {"between": ["front", "rear"]}, {"axis": "x"}):
        other = check(**change)
        assert other.status == "fail" and other.data["target_sha256"] != correct.data["target_sha256"]
    guessed = check(bounds=["center", "center"], value=-11, provenance="guessed")
    assert guessed.status == "warn" and guessed.data["met"] is True and guessed.data["question"]


@pytest.mark.parametrize("change", [
    {"between": ["a", "a"]}, {"between": ["a", "c"]}, {"bounds": ["max"]},
    {"bounds": ["origin", "min"]}, {"value": True}, {"axis": "w"}, {"tolerance": 0},
])
def test_strict_offset_declaration(change):
    target = {"kind": "offset", "id": "pitch", "between": ["a", "b"], "value": 0,
              "axis": "x", "bounds": ["min", "max"], "provenance": "measured"}
    with pytest.raises(ValueError):
        parse_contract({"name": "Frame", "parts": ["a", "b"], "requirements": [{**target, **change}]})
