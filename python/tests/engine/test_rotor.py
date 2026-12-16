"""Worker rotor measurements on physical solids with independently known geometry."""

import math

import numpy as np
import pytest
from build123d import (
    Axis,
    Box,
    Compound,
    Cylinder,
    Pos,
    Vector,
    export_brep,
    import_brep,
)

from hotend_engine.checks.rotor import inertia_about, sample_rotor
from hotend_fit.recipes.spur_train import train

Z = (0, 0, 1)
O = (0, 0, 0)


@pytest.mark.parametrize("sign", [1, -1])
def test_reloaded_rotor_preserves_phase_and_inertia_about_an_eccentric_axis(tmp_path, sign):
    # The section is deliberately not concentric. Missing the seam offset
    # or repeating one sector would invalidate the world-space distances.
    point = Vector(17, 23, -45)
    eccentricity = Vector(2, -1, 0).rotate(Axis.Y, 37)
    direction = Vector(Z).rotate(Axis.Y, 37) * sign
    center = point + eccentricity
    body = Cylinder(8, 5).rotate(Axis.Y, 37).translate(center)
    brep = tmp_path / "rotor.brep"
    export_brep(body, brep)
    body = import_brep(brep)
    rotor = sample_rotor(body, point, direction * 3, 15, 1)
    assert rotor.radii.shape == (15 * 64,) and rotor.radii.dtype == np.float64
    np.testing.assert_allclose(np.cross(rotor.u, rotor.v), tuple(direction), atol=1e-12)
    angles = np.arange(rotor.radii.size) * (math.tau / rotor.radii.size)
    vectors = np.outer(np.cos(angles), rotor.u) + np.outer(np.sin(angles), rotor.v)
    radii = np.linalg.norm(vectors * rotor.radii[:, None] - tuple(eccentricity), axis=1)
    np.testing.assert_allclose(radii, 8, rtol=0, atol=1e-7)
    mass = math.pi * 8**2 * 5
    assert rotor.inertia == pytest.approx(mass * (8**2 / 2 + 5), rel=1e-9)
    # Moving the origin anywhere along the shaft must preserve that moment.
    assert inertia_about(body, point + 9 * direction, direction) == pytest.approx(rotor.inertia)


def test_moment_excludes_the_bore_and_includes_a_hub_outside_the_working_plane():
    disk = Cylinder(9, 4) + Pos(0, 0, 3) * Cylinder(4, 2)
    annulus = disk - Cylinder(2, 12)
    rotor = sample_rotor(annulus, O, Z, 16, 1)
    expected = math.pi * (4 * (9**4 - 2**4) + 2 * (4**4 - 2**4)) / 2
    assert rotor.inertia == pytest.approx(expected, rel=1e-9)
    np.testing.assert_allclose(rotor.radii, 9, atol=1e-7)


def test_actual_flanks_and_gaps_are_measured_over_a_full_turn():
    parts = train([(0, 0), (27, 0)], [14, 22], 6, 6, 0.1, 0.2, 2)
    rotor = sample_rotor(parts["driver"], (0, 0, 3), Z, 14, 1.5)
    above_pitch = rotor.radii > 10.5
    assert np.count_nonzero(above_pitch & ~np.roll(above_pitch, 1)) == 14
    assert rotor.radii.min() == pytest.approx(10.5 - 1.25 * 1.5)
    assert rotor.radii.max() == pytest.approx(12)


@pytest.mark.parametrize("origin", [(0, 0, 1), (0, 0, 3), (9, 0, 0)])
def test_missing_or_boundary_sections_are_inconclusive(origin):
    with pytest.raises(ValueError, match="section"):
        sample_rotor(Cylinder(8, 2), origin, Z, 16, 1)


@pytest.mark.parametrize(("center", "axis", "teeth", "module"), [
    (O, Z, 161, 1), (O, Z, 0, 1), (O, Z, 16, math.nan), (O, Z, 16, math.inf),
    (O, Z, 16, -1), (O, O, 16, 1), (O, (math.inf, 0, 0), 16, 1),
    ((0, 0, math.nan), Z, 16, 1), (O, (0, 1), 16, 1), (None, Z, 16, 1),
])
def test_bad_frames_and_extreme_counts_are_rejected_before_contact(center, axis, teeth, module):
    with pytest.raises(ValueError):
        sample_rotor(Cylinder(8, 2), center, axis, teeth, module)


def test_inertia_is_per_solid_and_accepts_non_gears():
    box = Box(4, 6, 8)
    assert inertia_about(box, O, (1, 0, 0)) == pytest.approx(4 * 6 * 8 * (6**2 + 8**2) / 12)
    group = Compound([box, Pos(10, 0, 0) * box])
    with pytest.raises(ValueError, match="one bounded solid"):
        inertia_about(group, O, Z)
    with pytest.raises(ValueError, match="one bounded solid"):
        sample_rotor(group, O, Z, 16, 1)
