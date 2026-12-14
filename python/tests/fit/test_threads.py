"""Independent geometry and screw motion checks for custom threaded parts."""

from dataclasses import replace

import pytest
from build123d import Pos, Rot, Solid, export_step, import_step
from fit_helpers import quantity, resolver, table, write_table

from hotend_fit.threads import ThreadSpec, check_pair, threaded_pair, threaded_rod

SPEC = ThreadSpec(18.7, 3.25, 8.5, 1.0, 0.65, angle=55, starts=2, hand="left")


def test_nonstandard_left_hand_pair_round_trip_and_motion(tmp_path):
    fit = resolver().clearance("slide", SPEC.major)
    pair = threaded_pair(SPEC, fit, wall=2.4)
    solids = {}
    for name, part in pair.items():
        path = tmp_path / f"{name}.step"
        export_step(part, path)
        solids[name] = import_step(path)
    report = check_pair(solids, SPEC, fit, wall=2.4)
    assert report["samples"] == 12
    assert report["max_profile_error"] < 0.01
    assert report["min_radial_gap"] == pytest.approx(fit.gap, abs=0.01)
    assert report["max_radial_gap"] == pytest.approx(fit.gap, abs=0.01)
    assert report["min_radial_engagement"] == pytest.approx(SPEC.depth - fit.gap, abs=0.01)
    assert 0 < report["separation"] < fit.gap
    assert SPEC.lead == 6.5 and SPEC.travel(90) == -1.625
    turned = Rot(0, 0, 90) * solids["rod"]
    # Turning a quarter-revolution alone is half a pitch out of phase.
    assert turned.distance_to(solids["sleeve"]) < 1e-6
    moved = Pos(0, 0, -1.625) * turned
    assert moved.distance_to(solids["sleeve"]) > 0.01


def test_uncompensated_right_hand_rod_keeps_custom_dimensions():
    spec = ThreadSpec(13.2, 2.6, 5.2, 0.85, 0.47)
    assert spec.minor == pytest.approx(11.5)
    assert spec.travel(180) == 1.3
    rod = threaded_rod(spec)
    assert rod.bounding_box().size.X == pytest.approx(13.2, abs=0.01)
    assert rod.bounding_box().size.Z == pytest.approx(5.2, abs=0.01)


@pytest.mark.parametrize("changes", [
    {"angle": 0}, {"angle": 180}, {"depth": -1}, {"depth": 2.8}, {"crest": 3},
    {"major": 2}, {"pitch": float("nan")}, {"length": float("inf")}, {"length": 3},
    {"length": 100}, {"hand": "down"}, {"starts": 0}, {"starts": True},
    {"starts": 9}, {"starts": 1.5},
])
def test_impossible_or_unsupported_specs_fail_early(changes):
    with pytest.raises(ValueError):
        replace(SPEC, **changes)


def test_reject_unmatched_fit_and_insufficient_engagement():
    r = resolver()
    fit = r.clearance("loose", SPEC.major)
    for other in (r.clearance("loose", 10), r.clearance("loose", SPEC.major, axis="z"),
                  r.clearance("slide", SPEC.major, printed_peg=False),
                  r.clearance("snug", SPEC.major)):
        with pytest.raises(ValueError, match="printed parts"):
            threaded_pair(SPEC, other)
    with pytest.raises(ValueError, match="depth"):
        threaded_pair(replace(SPEC, depth=fit.gap), fit)
    with pytest.raises(ValueError, match="wall"):
        threaded_pair(SPEC, fit, wall=0)


def test_independent_checks_reject_wrong_geometry():
    fit = resolver().clearance("loose", SPEC.major)
    pair = threaded_pair(SPEC, fit)
    for changed in ({"hand": "right"}, {"pitch": 3.1}, {"starts": 1},
                    {"angle": 60}, {"crest": 0.75}, {"depth": 0.9}, {"length": 9}):
        with pytest.raises(ValueError):
            check_pair(pair, replace(SPEC, **changed), fit)
    for bad_rod in (Solid.make_cylinder(SPEC.major / 2, SPEC.length),
                    Rot(0, 0, 90) * pair["rod"], Pos(0, 0, 0.2) * pair["rod"]):
        with pytest.raises(ValueError):
            check_pair({**pair, "rod": bad_rod}, SPEC, fit)
    with pytest.raises(ValueError):
        check_pair(pair, SPEC, resolver().clearance("slide", SPEC.major))


def test_negative_offsets_can_hide_missing_printed_engagement(tmp_path):
    calibration = write_table(tmp_path, table(hole_offset=quantity(-0.1, 0.01),
                                              peg_offset=quantity(-0.1, 0.01)))
    printer = resolver(calibration_path=str(calibration))
    spec = ThreadSpec(14, 4, 8, 0.2, 0.9, angle=100)
    fit = printer.clearance("loose", spec.major)
    assert 0 < fit.gap < spec.depth < printer.printed_gap(fit, "nominal")
    with pytest.raises(ValueError, match="Printed clearance target"):
        threaded_pair(spec, fit)


def test_profile_tolerance_cannot_mask_a_rod_that_slides_through():
    fit = resolver().clearance("loose", 14)
    spec = ThreadSpec(14, 4, 8, fit.gap + 0.002, 0.9, angle=100)
    pair = threaded_pair(spec, fit)
    # Only 0.005 mm radial error, but the nominal radial engagement is 0.002 mm.
    pair["rod"] = threaded_rod(replace(spec, major=spec.major - 2 * fit.peg_delta - 0.01))
    with pytest.raises(ValueError, match="radial engagement"):
        check_pair(pair, spec, fit)


@pytest.mark.parametrize("angle", [True, float("nan"), float("inf"), "90"])
def test_travel_rejects_bad_rotation(angle):
    with pytest.raises(ValueError, match="finite"):
        SPEC.travel(angle)
