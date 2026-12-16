"""Actual flank geometry, handedness and travel of custom asymmetric screws."""

from dataclasses import replace

import pytest
from build123d import Axis, Pos, Rot, export_step, import_step
from fit_helpers import resolver

from hotend_fit.threads import ThreadSpec, check_pair, threaded_pair

SPEC = ThreadSpec(16, 3, 9, 1.1, 0.6, starts=2, flank_runs=(1.2, 0.35))


@pytest.mark.parametrize("runs", [
    (), (0.1,), (1, 2, 3), [0.2, 0.2], (True, 0.1), (0.2, 0),
    (-0.2, 0.3), (float("nan"), 0.5), (0.3, float("inf")), (1.2, 1.2), (0.8, 1.7),
])
def test_flank_runs_need_two_positive_axial_lengths_and_a_root_land(runs):
    with pytest.raises(ValueError):
        replace(SPEC, flank_runs=runs)


def test_cannot_mix_custom_angle_and_axial_runs():
    with pytest.raises(ValueError, match="angle"):
        replace(SPEC, angle=85)


@pytest.mark.parametrize(("hand", "sign"), [("left", -1), ("right", 1)])
def test_unequal_flanks_survive_export_and_keep_their_orientation(tmp_path, hand, sign):
    spec = replace(SPEC, hand=hand)
    fit = resolver().clearance("loose", spec.major)
    assert spec.root_width == pytest.approx(2.15)
    assert spec.travel(90) == sign * 1.5
    parts = threaded_pair(spec, fit)
    reloaded = {}
    for name, shape in parts.items():
        path = tmp_path / f"{name}.step"
        export_step(shape, path)
        reloaded[name] = import_step(path)
    rod, sleeve = reloaded["rod"], reloaded["sleeve"]
    report = check_pair(reloaded, spec, fit)
    assert report["samples"] == 12
    assert report["min_radial_gap"] == pytest.approx(fit.gap, abs=0.01)
    # Probe vertically at the radial midpoint. The two flank crossings
    # about +X at z=3 must occur 0.9 mm before and 0.475 mm after the crest.
    for part, delta in ((rod, -fit.peg_delta), (sleeve, fit.hole_delta)):
        axis = Axis((8 - 0.55 + delta, 0, 0), (0, 0, 1))
        zs = sorted(point.Z for point, _ in part.find_intersection_points(axis)
                    if 1 < point.Z < 7)
        assert zs == pytest.approx([2.1, 3.475, 5.1, 6.475], abs=0.005)
    turned = Rot(0, 0, 90) * rod
    assert turned.distance_to(sleeve) < 1e-6
    assert (Pos(0, 0, sign * 1.5) * turned).distance_to(sleeve) > 0.01
    with pytest.raises(ValueError, match="profile"):
        check_pair(reloaded, replace(spec, flank_runs=(0.35, 1.2)), fit)


@pytest.mark.parametrize("amount", [True, -0.1, float("nan"), float("inf"), 0.425, 0.5])
def test_invalid_relief_refused_before_build(amount):
    fit = resolver().clearance("slide", SPEC.major)
    with pytest.raises(ValueError, match="relief"):
        threaded_pair(SPEC, fit, flank_relief=amount)


def test_axial_relief_opens_the_flanks_without_losing_radial_engagement():
    fit = resolver().clearance("slide", SPEC.major)
    plain = threaded_pair(SPEC, fit)
    original = check_pair(plain, SPEC, fit)
    relieved = threaded_pair(SPEC, fit, flank_relief=0.1)
    report = check_pair(relieved, SPEC, fit, flank_relief=0.1)
    assert report["samples"] == 20
    assert report["min_radial_gap"] == pytest.approx(fit.gap, abs=0.01)
    assert report["min_radial_engagement"] == pytest.approx(SPEC.depth - fit.gap, abs=0.01)
    assert report["separation"] > original["separation"] + 0.05
    with pytest.raises(ValueError, match="profile"):
        check_pair(relieved, SPEC, fit)
    with pytest.raises(ValueError, match="profile"):
        check_pair(plain, SPEC, fit, flank_relief=0.1)
