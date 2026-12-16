"""Rigid rotor properties measured on the worker's reloaded solid, in mm."""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

from .gear_profile import _TOL, _bounded_solid, _radial_section

_SAMPLES_PER_TOOTH = 64


@dataclass(frozen=True, slots=True)
class Rotor:
    """Radius i lies at 2πi/N in the right-handed (u, v) section frame."""

    radii: np.ndarray
    u: np.ndarray
    v: np.ndarray
    inertia: float


def _frame(origin, axis):
    try:
        origin, axis = tuple(origin), tuple(axis)
        if len(origin) == len(axis) == 3 and all(math.isfinite(x) for x in origin):
            norm = math.hypot(*axis)
            if 0 < norm < math.inf:
                return origin, tuple(x / norm for x in axis)
    except (TypeError, OverflowError):
        pass
    raise ValueError("Supply a finite shaft centre and nonzero axis")


def _moment(solid, origin, axis):
    from OCP.BRepGProp import BRepGProp
    from OCP.gp import gp_Ax1, gp_Dir, gp_Pnt
    from OCP.GProp import GProp_GProps

    # Keep the integration reference near the shaft for translated designs.
    # The requested axis may be eccentric relative to the centre of mass.
    centre = gp_Pnt(*origin)
    props = GProp_GProps(centre)
    BRepGProp.VolumeProperties_s(solid, props, True, False, False)
    inertia = props.MomentOfInertia(gp_Ax1(centre, gp_Dir(*axis)))
    if not (0 < props.Mass() < math.inf and 0 < inertia < math.inf):
        raise ValueError("The shaft needs one closed solid with positive volume and inertia")
    return inertia


def inertia_about(shape, origin, axis) -> float:
    """Volume moment about the declared shaft line (mm⁵ for unit density)."""
    origin, axis = _frame(origin, axis)
    try:
        return _moment(_bounded_solid(shape), origin, axis)
    except ValueError:
        raise
    except Exception as exc:
        raise ValueError("Could not measure shaft inertia") from exc


def sample_rotor(shape, origin, axis, teeth, module_mm) -> Rotor:
    """Measure the full angular profile at the working section and the whole rotor's inertia.

    The tooth count sets the resolution. Samples retain the actual phase and
    any tooth-to-tooth variation. The independent gear check verifies pitch.
    """
    if (type(teeth) is not int or not 4 <= teeth <= 160
            or type(module_mm) not in (float, int) or not 100 * _TOL < module_mm <= 1000):
        raise ValueError("Check the tooth count and working module before sampling the rotor")
    origin, axis = _frame(origin, axis)
    try:
        n = teeth * _SAMPLES_PER_TOOTH
        radii, enclosed, hits, u, v = _radial_section(shape, origin, axis, teeth * module_mm / 2, n)
        if hits < n // 2 or min(radii) <= _TOL or enclosed:
            raise ValueError("Incomplete rotor section. Check the tooth face, shaft centre and rim")
        inertia = _moment(shape.wrapped, origin, axis)
        return Rotor(np.asarray(radii), np.asarray(u), np.asarray(v), inertia)
    except ValueError:
        raise
    except Exception as exc:
        raise ValueError("Could not resolve the working rotor section") from exc
