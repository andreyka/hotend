"""Bought devices as components: the data validates, every number has provenance,
tolerance and a source, the body and the features build, and unverified numbers become
questions. Also the material facts the reference fits depend on."""

from __future__ import annotations

import copy
import json
import re
from pathlib import Path

import numpy as np
import pytest
from fit_helpers import MODELS, context

from hotend_fit import fit
from hotend_fit.components import (
    CONFIDENCES,
    DATA_DIR,
    PROVENANCES,
    SHIPPED,
    Component,
    ComponentError,
    catalogue_entry,
    list_components,
    load_component,
    use_component,
)
from hotend_fit.materials import (
    FLEXIBLE_FAMILIES,
    is_flexible,
    list_materials,
    material_facts,
)

TPU = {"id": "tpu-95a", "family": "TPU"}
QUESTION_KEYS = {"requirement", "text", "guessed_params"}
REQUIREMENT = re.compile(r"[a-z][a-z0-9_]{0,31}\Z")


def raw_phone() -> dict:
    return json.loads((DATA_DIR / "sample_phone.json").read_text(encoding="utf-8"))


def test_what_ships_is_listed_and_a_local_file_beside_it_is_marked():
    """A person may put a component file of their own into the folder: it is listed, loads
    and is called local. Only the invented sample ships."""
    assert SHIPPED == ("sample_phone",)
    assert set(SHIPPED) <= set(list_components())
    assert catalogue_entry(load_component("sample_phone"))["origin"] == "shipped"


def test_a_local_component_file_is_listed_loaded_and_called_local(tmp_path, monkeypatch):
    from hotend_fit import components
    from hotend_fit.components import catalogue

    raw = raw_phone()
    (tmp_path / "sample_phone.json").write_text(json.dumps(raw), encoding="utf-8")
    raw["id"], raw["name"] = "my_phone", "My phone"
    # The sample's own kinds of source are valid in shipped files only.
    raw["sources"]["sample"]["kind"] = "maker_stated"
    raw["sources"]["sample_estimate"]["kind"] = "maker_drawing_scaled"
    (tmp_path / "my_phone.json").write_text(json.dumps(raw), encoding="utf-8")
    monkeypatch.setattr(components, "DATA_DIR", tmp_path)
    assert list_components() == ["my_phone", "sample_phone"]
    ctx = fit.resolver_for(context(material=TPU))
    assert use_component(ctx, "my_phone").reference.size == pytest.approx((80.0, 130.0, 10.0))
    entry = catalogue_entry(load_component("my_phone"))
    assert entry["origin"] == "checkout"
    assert "- my_phone: My phone, phone (a file of this installation, not shipped" in (
        catalogue._describe("my_phone"))
    assert "not shipped" not in catalogue._describe("sample_phone")
    assert "my_phone, sample_phone (2)" in catalogue._intro()


@pytest.mark.parametrize("component_id", list_components())
def test_every_component_validates_and_every_number_is_sourced(component_id):
    component = load_component(component_id)
    assert component.id == component_id
    numbers = component.numbers()
    assert len(numbers) > 20
    for datum in numbers:
        assert datum.url.startswith("https://"), datum.path
        assert datum.tolerance >= 0, datum.path
        assert datum.provenance in PROVENANCES and datum.confidence in CONFIDENCES, datum.path
        # A number read off an estimate is never passed off as the maker's.
        if component.sources[datum.source]["kind"] == "estimate":
            assert datum.provenance == "guessed" and not datum.proven, datum.path
    for feature in component.features.values():
        if not feature.proven:
            assert feature.question.strip(), feature.id
    assert all(re.fullmatch(r"\d{4}-\d{2}-\d{2}", s["retrieved"]) for s in component.sources.values())


def test_the_sample_phone_is_shipped_and_says_that_it_is_invented():
    assert "sample_phone" in list_components()
    phone = load_component("sample_phone")
    assert "invented" in phone.name and "not a real product" in phone.frame
    assert all("nvented" in source["title"] for source in phone.sources.values())
    # Nobody measured it: nothing claims to be a measurement.
    assert {datum.provenance for datum in phone.numbers()} == {"standard", "guessed"}
    assert phone.size == (80.0, 130.0, 10.0)
    assert [phone.envelope[n].tolerance for n in ("width", "height", "depth")] == [0.25, 0.40, 0.10]
    assert all(phone.envelope[n].proven for n in ("width", "height", "depth", "corner_profile"))
    assert phone.envelope["width"].url == "https://example.com/hotend/sample-phone"
    assert phone.provenance == "standard"
    assert phone.rule("max_back_thickness") == 2.4
    assert phone.rule("min_glass_standoff") == 0.7
    kinds = {feature.kind for feature in phone.features.values()}
    assert {"button", "port", "camera", "magnet"} <= kinds
    side = phone.features["side_button"]
    assert side.face == "+x" and side.center == (40.0, 10.0, 5.0) and side.size == (0.6, 14.0, 3.0)
    assert phone.features["usb_c"].face == "-y"
    assert phone.features["magnet_ring"].value("ring_outer_diameter") == 52.0
    # The lead-in that plays a size scaled off a drawing is tagged as a guess and unused.
    assert phone.envelope["corner_lead_in"].provenance == "guessed"
    with pytest.raises(ComponentError, match="has no feature"):
        phone.feature("headphone_jack")
    with pytest.raises(ComponentError, match="no component"):
        load_component("phone_unknown")
    with pytest.raises(ComponentError, match="not a component id"):
        load_component("../sample_phone")


def test_the_body_outline_passes_through_the_stated_corner_points():
    phone = load_component("sample_phone")
    outline = np.array(phone.outline())
    width, height, _ = phone.size
    assert outline.min(axis=0) == pytest.approx((-width / 2, -height / 2))
    assert outline.max(axis=0) == pytest.approx((width / 2, height / 2))
    start, end = outline, np.roll(outline, -1, axis=0)
    edge = end - start
    for u, v in phone.envelope["corner_profile"].value:
        for sx, sy in ((1, 1), (-1, 1), (1, -1), (-1, -1)):
            point = np.array([sx * (width / 2 - u), sy * (height / 2 - v)])
            along = np.clip(((point - start) * edge).sum(axis=1) / (edge * edge).sum(axis=1), 0, 1)
            distance = np.linalg.norm(point - (start + along[:, None] * edge), axis=1).min()
            assert distance <= 0.05, (u, v, distance)
    # Not a rectangle and not a circular arc of the corner's extent: the area lies between.
    area = 0.5 * abs(float(np.dot(outline[:, 0], end[:, 1]) - np.dot(end[:, 0], outline[:, 1])))
    assert width * height - 4 * (1 - np.pi / 4) * 12.0 ** 2 < area < width * height


def test_the_body_is_a_reference_and_every_feature_builds():
    ctx = fit.resolver_for(context(material=TPU))
    phone = use_component(ctx, "sample_phone")
    assert use_component(ctx, "sample_phone") is phone
    body = phone.reference
    assert body.size == pytest.approx(phone.size) and body.closed
    assert body.provenance == "standard" and body.kind == "rigid"
    assert ctx.references["sample_phone"] is body
    pocket = body.pocket("stretch", ctx=ctx)
    assert pocket.envelope.is_valid
    assert pocket.envelope_tolerance == pytest.approx(0.05)
    for feature in phone.features.values():
        room = feature.keep_out(reach=6.0)
        assert room.is_valid and room.volume > 0, feature.id
        opening = feature.opening(ctx, "loose", reach=4.0)
        assert opening.is_valid and opening.volume > 0, feature.id
    # Proud features have a solid of their own; patches on the surface have none.
    assert phone.features["side_button"].solid.volume == pytest.approx(0.6 * 14.0 * 3.0, rel=1e-6)
    assert phone.features["camera_plateau"].solid.bounding_box().min.Z == pytest.approx(-2.5)
    assert phone.features["usb_c"].solid is None
    usb = phone.features["usb_c"].keep_out(reach=20.0, inward=0.0).bounding_box()
    assert (usb.size.X, usb.size.Z) == pytest.approx((13.0, 10.6), abs=0.02)
    assert (usb.min.Y, usb.max.Y) == pytest.approx((-65.0 - 16.0, -65.0))
    # An opening is the feature's outline plus the resolver's clearance, on every side.
    gap = fit.resolver_for(context(material=TPU)).clearance("loose", 14.0, printed_peg=False).gap
    box = phone.features["side_button"].opening(ctx, "loose", reach=3.0, inward=0.0).bounding_box()
    assert box.size.Y == pytest.approx(14.0 + 2 * gap, abs=0.01)
    assert box.size.Z == pytest.approx(3.0 + 2 * gap, abs=0.01)
    assert (box.min.X, box.max.X) == pytest.approx((40.0, 40.0 + 0.6 + 3.0))
    # Those clearances are accounted for: nothing is "taken without a card".
    assert ctx.declarations()["loose"] == []
    with pytest.raises(ComponentError, match="fit must be one of"):
        phone.features["usb_c"].opening(ctx, "stretch")


def test_unverified_numbers_become_questions_only_for_what_the_model_relies_on():
    ctx = fit.resolver_for(context(material=TPU))
    phone = use_component(ctx, "sample_phone")
    # The body alone is stated, not estimated: nothing to ask.
    assert phone.questions() == [] and phone.report()["proven"] is True
    phone.feature("side_button")
    assert phone.questions() == [] and phone.unverified() == []
    phone.feature("camera_plateau")
    phone.feature("volume_up")
    phone.feature("volume_down")
    asked = phone.questions()
    # The two volume buttons share one question.
    assert [q["requirement"] for q in asked] == ["sample_phone_volume_up", "sample_phone_camera_plateau"]
    for question in asked:
        assert set(question) == QUESTION_KEYS and REQUIREMENT.match(question["requirement"])
        assert question["text"].startswith("Sample phone (invented): ")
    report = phone.report()
    assert report["proven"] is False
    paths = {entry["path"] for entry in report["unverified"]}
    assert "features.camera_plateau.body.size.x" in paths
    assert all(entry["source"].startswith("https://") for entry in report["unverified"])
    assert ctx.declarations()["components"] == [
        {"id": "sample_phone", "features": ["camera_plateau", "side_button", "volume_down", "volume_up"]}]


def test_rear_camera_clearance_does_not_establish_lens_protection():
    phone = use_component(fit.resolver_for(context(material=TPU)), "sample_phone")
    assert phone.questions() == []
    phone.feature("rear_camera")
    guards = [q for q in phone.questions() if q["requirement"] == "sample_phone_lens_guard"]
    assert len(guards) == 1 and "protect" in guards[0]["text"]
    assert "glass" in guards[0]["text"] and "table" in guards[0]["text"]


BEFORE_ZONES = json.loads(
    (Path(__file__).parent / "openings_before_clear_zone.json").read_text(encoding="utf-8"))["openings"]


def _opened(feature, ctx, key: str, **options) -> list:
    fit_class, reach, inward = {"loose": ("loose", 4.0, 1.0), "snug": ("snug", 2.5, 0.0)}[key]
    solid = feature.opening(ctx, fit_class, reach=reach, inward=inward, **options)
    box = solid.bounding_box()
    return [round(solid.volume, 6), [round(v, 6) for v in (box.min.X, box.min.Y, box.min.Z,
                                                          box.max.X, box.max.Y, box.max.Z)]]


def test_a_feature_without_a_clear_zone_opens_exactly_as_before():
    """Clear zones changed nothing for a feature without one: every such opening of the
    sample phone has the volume and the bounds it had before (recorded at 761dd3e), and the
    camera plateau with `clear_zone=False` is its old opening too."""
    ctx = fit.resolver_for(context(material=TPU))
    phone = use_component(ctx, "sample_phone")
    zoned = [f.id for f in phone.features.values() if f.clear_zone is not None]
    assert zoned == ["camera_plateau"]
    assert len(BEFORE_ZONES) == 2 * len(phone.features)
    for key, before in BEFORE_ZONES.items():
        feature_id, fit_class = key.split(":")
        feature = phone.features[feature_id]
        if feature.clear_zone is None:
            assert _opened(feature, ctx, fit_class) == before, key
            # The switch is a no-op without a zone.
            assert _opened(feature, ctx, fit_class, clear_zone=False) == before, key
        else:
            assert _opened(feature, ctx, fit_class, clear_zone=False) == before, key


def test_the_camera_plateau_opening_clears_its_surround_down_to_the_flat_back():
    """The plateau's clear zone, built from its blend numbers, makes its opening reach where
    the back is flat again: 17 below its centre across the middle (y 28), 12 below at the
    lines 3 in from each side (x 37), each grown by the same clearance as the plateau's own
    outline. Its numbers stay guessed, and so the plateau still needs its question."""
    ctx = fit.resolver_for(context(material=TPU))
    phone = use_component(ctx, "sample_phone")
    plateau = phone.feature("camera_plateau")
    zone = plateau.clear_zone
    assert zone is not None and zone.kind == "polygon"
    assert zone.points.provenance == zone.center[1].provenance == "guessed"
    unverified = {d.path for d in plateau.unverified()}
    assert {"features.camera_plateau.clear_zone.points",
            "features.camera_plateau.clear_zone.center.y"} <= unverified
    # The blend numbers the zone is built from are still there, guessed.
    for name in ("blend_limit_y", "blend_side_y", "blend_straight_x"):
        assert plateau.data[name].provenance == "guessed"
    points = zone.points.value
    centre_y = zone.center[1].value
    straight = plateau.value("blend_straight_x")
    assert centre_y + min(y for x, y in points if abs(x) <= straight) == plateau.value("blend_limit_y")
    assert {centre_y + y for x, y in points if abs(x) == 37.0 and y < 0} == {plateau.value("blend_side_y")}
    gap = fit.resolver_for(context(material=TPU)).clearance("loose", 60.0, printed_peg=False).gap
    volume, (x0, y0, z0, x1, y1, z1) = _opened(plateau, ctx, "loose")
    old_volume, (ox0, oy0, oz0, ox1, oy1, oz1) = BEFORE_ZONES["camera_plateau:loose"]
    assert (x0, x1) == pytest.approx((-37.0 - gap, 37.0 + gap), abs=0.01)
    assert (y0, y1) == pytest.approx((28.0 - gap, 62.0 + gap), abs=0.01)
    # As deep as before, and never smaller than the plateau's own opening.
    assert (z0, z1) == (oz0, oz1)
    assert volume > old_volume and x0 < ox0 and y0 < oy0 and x1 > ox1 and y1 > oy1
    # The loader still asks: without its question the plateau's data is refused.
    raw = _broken(lambda r: _feature(r, "camera_plateau").pop("question"))
    with pytest.raises(ComponentError, match="needs a question"):
        Component(raw, "sample_phone")


def _no_opening_edge(phone) -> list:
    """The areas the data marks as places no edge of an opening may cross (`no_edge`)."""
    return [feature for feature in phone.features.values() if feature.no_edge is not None]


def test_the_plateau_opening_with_its_zone_stays_clear_of_every_area_no_opening_may_cross():
    """Computed from the shapes: the plateau's opening, zone included, with the loose
    clearance, neither touches nor crosses the footprint of any area the data marks as one no
    edge of an opening may cross. The area below the camera lies 2 below where the blend
    ends at the sides, and the zone still covers the whole blend."""
    ctx = fit.resolver_for(context(material=TPU))
    phone = use_component(ctx, "sample_phone")
    plateau = phone.feature("camera_plateau")
    areas = _no_opening_edge(phone)
    assert [area.id for area in areas] == ["back_area_corner"]
    corner = phone.features["back_area_corner"]
    assert corner.center[1] + corner.size[1] / 2 == plateau.value("blend_side_y") - 2.0
    opening = plateau.opening(ctx, "loose", reach=4.0)
    for area in areas:
        # The area's outline through the whole depth the opening has.
        footprint = area.keep_out(reach=10.0, inward=2.0)
        common = opening & footprint  # None: nothing in common
        assert common is None or common.volume == pytest.approx(0.0, abs=1e-9), area.id
        assert opening.distance_to(footprint) > 1.0, area.id


def test_the_plain_phone_case_keeps_the_back_whole_over_every_area_no_opening_may_cross():
    """The plain case (tests/models/phone_case.py, built here with the engine's own code)
    cuts the plateau with its clear zone; over each area no opening edge may cross, and 0.1
    around it, its back is whole material through its full thickness."""
    from build123d import Align, Box, Pos

    from hotend_engine.context import BuildContext
    from hotend_engine.model import StdoutCapture, load_model, merge_params, run_build
    from hotend_engine.parts import parts_from_build
    from hotend_engine.request import Context

    raw = context(material=TPU)
    request = Context.model_validate(raw)
    resolver = fit.resolver_for(raw)
    model = load_model(MODELS / "phone_case.py")
    params = merge_params(model.param_specs, {})
    built = parts_from_build(model, run_build(
        model, params, BuildContext(request.printer, request.material, resolver, {}),
        StdoutCapture()))
    (case,) = [part.shape for part in built if part.name == "case"]
    phone = resolver.components["sample_phone"]
    back = min(params["back"], phone.rule("max_back_thickness"))
    areas = _no_opening_edge(phone)
    assert areas
    for area in areas:
        (x, y, _), (dx, dy, _) = area.center, area.size
        around = Pos(x, y, 0.0) * Box(dx + 0.2, dy + 0.2, back,
                                      align=(Align.CENTER, Align.CENTER, Align.MAX))
        assert (case & around).volume == pytest.approx(around.volume, rel=1e-6), area.id


def _zone(raw: dict) -> dict:
    return _feature(raw, "camera_plateau")["clear_zone"]


def _broken(change) -> dict:
    raw = copy.deepcopy(raw_phone())
    change(raw)
    return raw


def _feature(raw: dict, feature_id: str) -> dict:
    return next(f for f in raw["features"] if f["id"] == feature_id)


@pytest.mark.parametrize(("change", "message"), [
    (lambda r: r["defaults"].pop("source"), "no source is given"),
    (lambda r: r["envelope"]["width"].pop("tolerance"), "no tolerance is given"),
    (lambda r: r["envelope"]["corner_lead_in"].update(provenance="standard"),
     "an estimate cannot back a standard number"),
    (lambda r: r["envelope"]["width"].update(source="a_forum_post"), "is not listed in sources"),
    (lambda r: _feature(r, "usb_c").pop("question"), "needs a question"),
    (lambda r: _feature(r, "touch_strip")["keep_out"][0]["size"].__setitem__(1, None),
     "only the size along the face's normal may be null"),
    (lambda r: r["sources"]["sample"].update(url="http://example.com"), "an https url"),
    (lambda r: r.update(id="phone_other"), "must be the file's name"),
    (lambda r: r["features"].append(copy.deepcopy(r["features"][0])), "used twice"),
    (lambda r: _feature(r, "side_button")["body"].update(shape="blob"), "shape must be one of"),
    (lambda r: r["envelope"]["depth"].update(value="10.0"), "not a number"),
    (lambda r: r.update(extra=1), "exactly the keys"),
    # A clear zone is an area on the face, with points that make an outline; a polygon is
    # a clear zone's shape only.
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [1.0, 1.0]]), "at least 3 points"),
    # An outline from a file is refused before it is drawn, each fault in its own words.
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [float("nan"), 5.0], [5.0, 0.0]]),
     "a point of the outline is not a finite number"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [float("inf"), 5.0], [5.0, 0.0]]),
     "a point of the outline is not a finite number"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [10.0, 0.0], [10.0, 0.0], [0.0, 10.0]]),
     "two points in a row of the outline are the same"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [0.0, 0.0]]),
     "two points in a row of the outline are the same"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]]),
     "the outline crosses itself"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [131.0, 0.0], [0.0, 10.0]]),
     r"farther from the centre than the component's largest size \(130 mm\)"),
    (lambda r: _zone(r)["points"].update(value=[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]),
     "with an area"),
    (lambda r: _feature(r, "camera_plateau").update(
        clear_zone={"shape": "box", "center": [0.0, 45.0, 0.0], "size": [70.0, 30.0, 1.0]}),
     "a clear zone is an area on the face"),
    (lambda r: _feature(r, "camera_plateau").update(
        clear_zone={"shape": "cone", "center": [0.0, 45.0, 0.0],
                    "angle": {"value": 80.0, "unit": "deg"}, "length": 0.0}),
     "shape must be one of box, bar, cylinder, polygon"),
    (lambda r: _feature(r, "side_button")["body"].update(shape="polygon"), "shape must be one of"),
])
def test_component_data_that_breaks_the_schema_is_refused(change, message):
    with pytest.raises(ComponentError, match=message):
        Component(_broken(change), "sample_phone")


def test_flexible_materials_are_known_and_everything_about_them_is_a_guess():
    tpu = material_facts(TPU)
    assert tpu.flexible and tpu.shore == "95A" and tpu.nozzle == "direct_drive"
    assert tpu.wall_mm == (1.2, 2.5) and tpu.max_overhang_deg == 45.0
    assert tpu.stretch_strain == pytest.approx(0.08) and tpu.provenance == "guessed"
    assert all(url.startswith("https://") for url in tpu.sources)
    assert material_facts({"id": "tpu-85a"}).flexible  # recognised by its id alone
    assert FLEXIBLE_FAMILIES == ("TPU",)
    for rigid in ({"id": "pla-basic", "family": "PLA"}, {"id": "petg-hf", "family": "PETG"},
                  {"id": "mystery", "family": "PA-CF"}):
        facts = material_facts(rigid)
        assert not facts.flexible and facts.stretch_strain is None and facts.nozzle == "any"
        assert not is_flexible(rigid)
    assert {entry["family"] for entry in list_materials()} >= {"PLA", "PETG", "TPU"}
    assert fit.resolver_for(context(material=TPU)).material.flexible
