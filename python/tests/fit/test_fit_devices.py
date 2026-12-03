"""The device folder as the engine sees it: the core's checked copy in the job
(`devices.json`), loaded beside the shipped components with shipped ids winning, its words
quoted wherever a result writes them, the kinds of source and what each may back, the checks
both sides make (the shared bad files), and the areas no edge of an opening may cross
(`no_edge`, checked by `reference_fit`). Synthetic devices only, made here in a temporary
folder, plus the shipped sample phone."""

from __future__ import annotations

import copy
import json
from pathlib import Path
from types import SimpleNamespace

import pytest
from fit_helpers import MODELS, context

from hotend_fit import components, fit
from hotend_fit.components import (
    NO_EDGE_COVERED,
    NO_EDGE_OPEN,
    PERSON_TOLERANCE_MM,
    Component,
    ComponentError,
    catalogue_entry,
    check_device_file,
    device_ids,
    list_components,
    load_component,
    parse_device_file,
    set_device_file,
    use_component,
)

FIXTURES = Path(__file__).resolve().parents[3] / "crates" / "hotend-core" / "tests" / "fixtures"
TPU = {"id": "tpu-95a", "family": "TPU"}


def box_device(device_id: str = "my_box", *, guessed: bool = False) -> dict:
    """An 80 x 130 x 10 box with a 20 x 20 area of even thickness at the centre of its
    back; the area's numbers are a scaled guess when `guessed`."""
    area = {"shape": "box", "center": [0.0, 0.0, 0.0], "size": [20.0, 20.0, 0.0]}
    feature = {"id": "flat", "kind": "area", "label": 'Flat "back" area', "face": "-z",
               "body": copy.deepcopy(area), "no_edge": copy.deepcopy(area)}
    if guessed:
        feature["defaults"] = {"source": "drawing", "provenance": "guessed",
                               "confidence": "likely"}
        feature["question"] = "Is the flat area 20 mm square? Measure it."
    return {
        "schema": 1, "id": device_id, "name": 'My "box"', "kind": "box", "units": "mm",
        "frame": "Origin at the centre of the back, +z to the front.",
        "sources": {
            "maker": {"title": "Maker page", "url": "https://example.com/box",
                      "kind": "maker_stated", "retrieved": "2026-01-01", "note": ""},
            "drawing": {"title": "Maker drawing", "url": "https://example.com/box.pdf",
                        "kind": "maker_drawing_scaled", "retrieved": "2026-01-01", "note": ""},
            "mine": {"title": "My reading", "kind": "person_measured",
                     "retrieved": "2026-01-02", "instrument": "Caliper", "note": ""},
        },
        "defaults": {"source": "maker", "provenance": "standard", "confidence": "verified",
                     "tolerance": 0.1},
        "envelope": {"width": 80.0, "height": 130.0, "depth": 10.0},
        "features": [feature],
        "rules": {"max_back": {"value": 2.0, "source": "mine"}},
    }


@pytest.fixture
def devices(tmp_path, monkeypatch):
    """Writes `{id: data}` as the job's devices.json and reads it, as a fresh process does
    at its start; this test process's own state is put back afterwards."""
    monkeypatch.setattr(components, "_DEVICES", {})
    monkeypatch.setattr(components, "_DEVICES_FROM", components._UNREAD)

    def use(files: dict) -> Path:
        path = tmp_path / "devices.json"
        path.write_text(json.dumps(files), encoding="utf-8")
        set_device_file(path)
        return path

    return use


def test_a_device_file_is_listed_and_loaded_and_a_shipped_id_wins(devices):
    evil = box_device("sample_phone")
    devices({"my_box": box_device(), "sample_phone": evil})
    assert device_ids() == ["my_box"]
    assert "my_box" in list_components() and "sample_phone" in list_components()
    assert load_component("sample_phone").origin == "shipped"
    assert load_component("sample_phone").size == (80.0, 130.0, 10.0)
    assert "invented" in load_component("sample_phone").name
    # Through a build's resolver, as the worker and the model's process get it.
    box = use_component(fit.resolver_for(context(material=TPU)), "my_box")
    assert box.origin == "device_folder"
    assert box.reference.size == pytest.approx((80.0, 130.0, 10.0))


def test_the_device_files_are_read_once_per_process_and_never_again(devices, tmp_path):
    """Read at the process's start, never again: what a script leaves in devices.json later
    changes nothing, a resolver made later (the range sampler makes one per setting) reads
    nothing, and a call with the same path opens no file."""
    path = devices({"my_box": box_device(guessed=True)})
    # A script rewrites the file: the question gone, every number verified.
    rewritten = box_device()
    path.write_text(json.dumps({"my_box": rewritten, "other": box_device("other")}),
                    encoding="utf-8")
    fit.resolver_for(context(material=TPU, devices_path=str(path)))
    set_device_file(path)
    path.unlink()
    set_device_file(str(path))  # the same path: nothing is opened, so nothing is missed
    assert device_ids() == ["my_box"]
    box = load_component("my_box")
    assert not box.features["flat"].proven
    assert box.features["flat"].question == "Is the flat area 20 mm square? Measure it."
    # Another path, or none, after the first read is refused: a job's process reads once.
    other = tmp_path / "other.json"
    other.write_text("{}", encoding="utf-8")
    for later in (other, None):
        with pytest.raises(ComponentError, match="read already, from another path"):
            set_device_file(later)
    assert device_ids() == ["my_box"]


def test_a_process_without_device_files_has_none_and_reads_none_later(monkeypatch, tmp_path):
    monkeypatch.setattr(components, "_DEVICES", {})
    monkeypatch.setattr(components, "_DEVICES_FROM", components._UNREAD)
    set_device_file(None)
    set_device_file(None)
    path = tmp_path / "devices.json"
    path.write_text(json.dumps({"my_box": box_device()}), encoding="utf-8")
    with pytest.raises(ComponentError, match="read already, from another path"):
        set_device_file(path)
    assert device_ids() == []
    with pytest.raises(ComponentError, match="no component 'my_box'"):
        load_component("my_box")


def test_the_words_of_a_device_file_are_quoted_where_they_are_written(devices):
    from hotend_fit.components import catalogue

    devices({"my_box": box_device(guessed=True)})
    line = catalogue._describe("my_box")
    assert line.startswith('- my_box: "My \\"box\\"", "box" (a device file of this computer, '
                           "not shipped with Hotend), 80 x 130 x 10 mm"), line
    assert 'maker (maker_stated) "https://example.com/box"' in line
    assert 'mine (person_measured) measured by you on 2026-01-02 with "Caliper"' in line
    assert "With an area of even thickness that the edge of an opening may not cross " \
           "(reference_fit checks): flat." in line
    box = load_component("my_box")
    box.feature("flat")
    (question,) = box.questions()
    assert question == {
        "requirement": "my_box_flat", "guessed_params": [], "quoted": True,
        "text": 'Device file "My \\"box\\"" asks: "Is the flat area 20 mm square? Measure it."'}
    report = box.report()
    assert report["name"] == '"My \\"box\\""'
    assert report["features"][0]["label"] == '"Flat \\"back\\" area"'
    assert report["features"][0]["question"].startswith('"Is the flat')
    assert box.features["flat"].said_label == '"Flat \\"back\\" area"'
    assert box.reference.label == '"My \\"box\\""'
    # The shipped sample says its words as they are, without the flag.
    phone = load_component("sample_phone")
    phone.feature("camera_plateau")
    assert all("quoted" not in asked for asked in phone.questions())
    assert catalogue_entry(phone)["origin"] == "shipped"


def test_a_number_the_person_measured_is_measured_with_its_own_tolerance(devices):
    raw = box_device()
    raw["envelope"]["width"] = {"value": 80.0, "source": "mine"}
    raw["envelope"]["height"] = {"value": 130.0, "source": "mine", "tolerance": 0.3}
    # Each number carries its own tolerance, zero or more: no smallest one is imposed.
    raw["rules"]["max_back"] = {"value": 2.0, "source": "mine", "tolerance": 0.0}
    devices({"my_box": raw})
    box = load_component("my_box")
    width, height = box.envelope["width"], box.envelope["height"]
    # The default tolerance is a design choice: what a caliper reading is good for.
    assert PERSON_TOLERANCE_MM == 0.1
    assert (width.tolerance, width.provenance, width.confidence) == (0.1, "measured", "verified")
    assert width.proven and width.url is None and width.to_json()["source"] is None
    assert height.tolerance == 0.3
    assert box.rules["max_back"].tolerance == 0.0 and box.rules["max_back"].proven
    # Proven, so nothing about it is asked.
    assert box.questions() == []
    assert box.reference.source["urls"] == ["https://example.com/box"]


@pytest.mark.parametrize(("change", "message"), [
    # A number you measured is a measurement.
    (lambda r: r["rules"].update(max_back={"value": 2.0, "source": "mine",
                                           "provenance": "standard"}),
     "a number you measured is measured, not standard"),
    # Scaled off a drawing: a guess, never more than likely.
    (lambda r: r["rules"].update(max_back={"value": 2.0, "source": "drawing",
                                           "provenance": "standard"}),
     "a size scaled off a maker's drawing cannot back a standard number"),
    (lambda r: r["rules"].update(max_back={"value": 2.0, "source": "drawing",
                                           "provenance": "guessed"}),
     "a size scaled off a maker's drawing cannot back a verified number"),
    # The URL rule is for the maker kinds only.
    (lambda r: r["sources"]["maker"].update(url="http://example.com/box"),
     "sources.maker.url: must start with https://"),
    (lambda r: r["sources"]["mine"].update(url="https://example.com"),
     "a number you measured has exactly the keys"),
    (lambda r: r["sources"]["mine"].pop("instrument"),
     "a number you measured has exactly the keys"),
    (lambda r: r["sources"]["mine"].update(retrieved="yesterday"),
     "sources.mine.retrieved: must be a date written YYYY-MM-DD"),
    # The sample's own kinds are valid in shipped files only.
    (lambda r: r["sources"]["maker"].update(kind="invented_sample"),
     "sources.maker.kind: must be one of maker_stated, maker_drawing_scaled, person_measured"),
])
def test_what_each_kind_of_source_may_back(change, message):
    raw = box_device()
    change(raw)
    with pytest.raises(ComponentError, match=message.replace("(", r"\(")):
        Component(raw, "my_box", origin="device_folder")


def test_a_maker_stated_number_may_be_standard_and_verified_and_a_scaled_one_a_likely_guess():
    raw = box_device(guessed=True)
    box = Component(raw, "my_box", origin="device_folder")
    assert box.envelope["width"].proven
    assert not box.features["flat"].proven and box.features["flat"].no_edge is not None


def test_the_sample_kinds_are_for_shipped_files_only():
    raw = json.loads((Path(__file__).resolve().parents[2] / "hotend_fit" / "components"
                      / "sample_phone.json").read_text(encoding="utf-8"))
    assert Component(copy.deepcopy(raw), "sample_phone").origin == "shipped"
    raw["id"] = "my_phone"
    with pytest.raises(ComponentError, match="sources.sample: the kind must be one of "
                                             "maker_stated, maker_drawing_scaled, "
                                             "person_measured"):
        Component(raw, "my_phone")


def test_every_shared_bad_file_is_refused_with_the_cores_words():
    """The same files and the same words as crates/hotend-core/src/devices.rs, so the two
    checks cannot drift apart. A good synthetic file passes both checks."""
    expected = json.loads((FIXTURES / "device_refusals.json").read_text(encoding="utf-8"))
    refusals = expected["refusals"]
    files = sorted(path.name for path in (FIXTURES / "devices").iterdir())
    assert files == sorted(refusals)
    for name in files:
        data = (FIXTURES / "devices" / name).read_bytes()
        with pytest.raises(ComponentError) as caught:
            raw = parse_device_file(data)
            check_device_file(raw, name.removesuffix(".json"))
        assert str(caught.value) == refusals[name], name
        # Nothing the file says is repeated in the refusal.
        assert "Synthetic" not in str(caught.value)
    good = box_device()
    check_device_file(parse_device_file(json.dumps(good).encode()), "my_box")


@pytest.mark.parametrize("points", [
    [[0.0, 0.0], [10.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
    [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]],
    [[0.0, 0.0], [131.0, 0.0], [0.0, 10.0]],
])
def test_the_outline_checks_hold_for_a_no_edge_area_too(points):
    raw = box_device()
    raw["features"][0]["no_edge"] = {"shape": "polygon", "center": [0.0, 0.0, 0.0],
                                     "points": points}
    for origin in ("checkout", "device_folder"):
        with pytest.raises(ComponentError, match="no_edge.points"):
            Component(copy.deepcopy(raw), "my_box", origin=origin)


# ---- the areas no edge of an opening may cross ------------------------------------------


def _back_plate(hole: tuple | None = None):
    """A 2 mm plate under the box's back (z from -2.5 to -0.5), with an optional
    rectangular hole (x0, x1, y0, y1)."""
    from build123d import Box, Pos

    plate = Pos(0, 0, -1.5) * Box(100, 150, 2)
    if hole is not None:
        x0, x1, y0, y1 = hole
        plate = plate - Pos((x0 + x1) / 2, (y0 + y1) / 2, -1.5) * Box(x1 - x0, y1 - y0, 4)
    return plate


def _pocket(component):
    from build123d import Location

    return SimpleNamespace(at=Location(), name="pocket", reference=component.reference)


def _no_edge_rows(component, plate) -> list:
    from hotend_engine.checks.reference_fit import _no_edge_results

    rows, guessed = _no_edge_results(component, _pocket(component), [("case", plate)], 50.0)
    assert guessed == []
    return rows


@pytest.mark.parametrize(("hole", "covered"), [
    ((-15.0, 15.0, -15.0, 15.0), 0.0),     # open whole, with room around it
    (None, 1.0),                           # covered whole
    ((-30.0, -10.0, -15.0, 15.0), 1.0),    # an opening beside it, its edge on the area's
    ((-20.0, 0.0, -15.0, 15.0), 0.5),      # an edge across the middle
])
def test_an_area_covered_whole_or_left_whole_passes_and_one_cut_across_fails(hole, covered):
    box = Component(box_device(), "my_box", origin="device_folder")
    flat = box.features["flat"]
    plate = _back_plate(hole)
    from build123d import Location

    assert flat.no_edge_cover(Location(), plate, 50.0) == pytest.approx(covered, abs=0.002)
    rows = _no_edge_rows(box, plate)
    if covered <= NO_EDGE_OPEN or covered >= NO_EDGE_COVERED:
        assert rows == []
    else:
        (row,) = rows
        assert row.status == "fail"
        assert row.data == {"kind": "no_edge", "component": "my_box", "feature": "flat",
                            "pocket": "pocket", "part": "case", "covered": 0.5,
                            "proven": True}
        assert row.message == (
            'The edge of an opening crosses the "Flat \\"back\\" area", an area of even '
            'thickness of the device "My \\"box\\"": \'case\' covers 50 % of it. Open it '
            "whole or cover it whole.")


def test_a_guessed_area_cut_across_is_a_question_not_a_failure():
    """The model never asked for the area, its numbers are a guess and an opening's edge
    crosses it: no failure, but the feature's question joins the provenance warning, which
    the window shows as a line to measure and the worker adds to the result's questions."""
    from hotend_engine.checks.reference_fit import _component_results, _no_edge_results

    box = Component(box_device(guessed=True), "my_box", origin="device_folder")
    plate = _back_plate((-20.0, 0.0, -15.0, 15.0))
    rows, guessed = _no_edge_results(box, _pocket(box), [("case", plate)], 50.0)
    assert rows == []
    assert guessed == [{"feature": "flat", "pocket": "pocket", "part": "case",
                        "covered": 0.5}]
    results = _component_results(box, [_pocket(box)], [("case", plate)], 50.0)
    assert [row.status for row in results] == ["pass", "warn"]
    asked = results[-1]
    assert asked.data["kind"] == "provenance" and asked.data["used_features"] == []
    assert asked.data["no_edge"] == guessed
    assert asked.data["questions"] == [{
        "requirement": "my_box_flat", "guessed_params": [], "quoted": True,
        "text": 'Device file "My \\"box\\"" asks: "Is the flat area 20 mm square? Measure it."'}]
    assert asked.message.endswith(
        'The edge of an opening crosses the "Flat \\"back\\" area", an area of even thickness '
        'of the device "My \\"box\\"": \'case\' covers 50 % of it. Its place is a guess, so '
        "this is a question, not a failure.")
    for word in ("will fit", "fine", " ok", "safe"):
        assert word not in asked.message.lower()
    # Left whole, the same area asks nothing: the model never relied on it.
    results = _component_results(box, [_pocket(box)], [("case", _back_plate())], 50.0)
    assert [row.status for row in results] == ["pass", "pass"]


def test_the_sample_phone_marks_the_area_below_the_camera_and_the_plain_case_keeps_it():
    """The sample's area below the camera is a no_edge area (it was a note's words before):
    the plain case (tests/models/phone_case.py) leaves it whole, so reference_fit has no
    row for it, and a back cut across it fails, its numbers being the sample's standard."""
    from hotend_engine.checks.reference_fit import _no_edge_results
    from hotend_engine.context import BuildContext
    from hotend_engine.model import StdoutCapture, load_model, merge_params, run_build
    from hotend_engine.parts import parts_from_build
    from hotend_engine.request import Context

    phone = load_component("sample_phone")
    assert [f.id for f in phone.features.values() if f.no_edge is not None] == [
        "back_area_corner"]
    corner = phone.features["back_area_corner"]
    assert all(datum.proven for datum in corner.no_edge.numbers())

    raw = context(material=TPU)
    request = Context.model_validate(raw)
    resolver = fit.resolver_for(raw)
    model = load_model(MODELS / "phone_case.py")
    params = merge_params(model.param_specs, {})
    built = parts_from_build(model, run_build(
        model, params, BuildContext(request.printer, request.material, resolver, {}),
        StdoutCapture()))
    parts = [(part.name, part.shape) for part in built]
    component = resolver.components["sample_phone"]
    (pocket,) = [p for p in resolver.pockets if p.reference is component.reference]
    assert _no_edge_results(component, pocket, parts, 400.0) == ([], [])

    from build123d import Box, Pos

    (case,) = [shape for name, shape in parts if name == "case"]
    x, y, _ = corner.center
    # A slot whose edge runs down the middle of the area, through the case's back.
    slot = pocket.at * Pos(x - 3.0, y, -2.0) * Box(6.0, 30.0, 10.0)
    (row,), guessed = _no_edge_results(component, pocket, [("case", case - slot)], 400.0)
    assert guessed == []
    assert row.status == "fail"
    assert row.message.startswith(
        "The edge of an opening crosses the Area of uniform case thickness below the camera, "
        "an area of even thickness of the Sample phone (invented): 'case' covers ")
