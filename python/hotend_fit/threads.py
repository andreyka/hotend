"""Printable custom screw profiles on the Z axis. All lengths are in millimetres.

The axial trapezoid may have unequal flanks. Its radius is linear in
axial phase on either flank. The same law in polar coordinates, twisted through
one revolution per lead, builds a continuous helical boundary without joining
separate turns. A loose or sliding fit supplies separate hole and peg offsets.
These are test pieces. No feature card proves thread strength or printed fit.
"""

from __future__ import annotations

import math
from dataclasses import dataclass, replace
from typing import TYPE_CHECKING, Literal

if TYPE_CHECKING:
    from build123d import Solid

    from .fit import Clearance


def _positive(name: str, value: float) -> None:
    if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
        raise ValueError(f"{name} must be a positive finite number")


@dataclass(frozen=True)
class ThreadSpec:
    """Custom helical thread. The crest is centred on +X at z = 0.

    major is the outside diameter, depth is radial and crest is an axial
    width. angle is the included flank angle in degrees. pitch is the
    spacing between adjacent crests. A turn advances starts * pitch.

    For a buttress profile omit angle and supply flank_runs=(rise, fall).
    Both are axial lengths in mm, walking along +Z from root to crest and
    from crest to root. Changing hand preserves which flank is steeper.
    Example: ThreadSpec(16, 3, 9, 1.1, 0.6, starts=2, flank_runs=(1.2, 0.35)).
    With explicit runs the default angle is unused.
    """

    major: float
    pitch: float
    length: float
    depth: float
    crest: float
    angle: float = 60.0
    starts: int = 1
    hand: Literal["right", "left"] = "right"
    flank_runs: tuple[float, float] | None = None

    def __post_init__(self) -> None:
        for key in ("major", "pitch", "length", "depth", "crest", "angle"):
            _positive(key, getattr(self, key))
        if type(self.starts) is not int or not 1 <= self.starts <= 8:
            raise ValueError("Use 1 to 8 whole starts")
        if self.hand not in ("right", "left"):
            raise ValueError("Choose right or left hand")
        if not math.isfinite(self.lead):
            raise ValueError("Thread lead must be finite")
        if self.flank_runs is not None:
            if self.angle != 60.0:
                raise ValueError("Specify flank_runs or a custom angle, never both")
            if not isinstance(self.flank_runs, tuple) or len(self.flank_runs) != 2:
                raise ValueError("flank_runs requires two axial lengths (rise, fall)")
            for run in self.flank_runs:
                _positive("Flank run", run)
        if self.angle >= 180 or self.root_width >= self.pitch:
            raise ValueError("Flanks overlap. Reduce crest width, flank runs or included angle")
        if self.minor <= 0:
            raise ValueError("Thread depth leaves no core")
        if self.length < self.pitch or self.length > 12 * self.lead:
            raise ValueError("Use at least one pitch and at most 12 revolutions")

    @property
    def minor(self) -> float:
        """Root diameter."""
        return self.major - 2 * self.depth

    @property
    def axial_runs(self) -> tuple[float, float]:
        """Axial distances from root to crest and crest to root, along +Z."""
        if self.flank_runs is not None:
            return self.flank_runs
        run = self.depth * math.tan(math.radians(self.angle / 2))
        return run, run

    @property
    def root_width(self) -> float:
        """Axial tooth width where the flanks meet the root."""
        return self.crest + sum(self.axial_runs)

    @property
    def lead(self) -> float:
        """Unsigned axial advance per revolution."""
        return self.pitch * self.starts

    def travel(self, degrees: float) -> float:
        """Signed Z translation for rotation about +Z, relative to the sleeve."""
        if type(degrees) not in (int, float) or not math.isfinite(degrees):
            raise ValueError("Rotation must be a finite number of degrees")
        distance = (degrees / 360) * self.lead
        if not math.isfinite(distance):
            raise ValueError("Thread travel must be finite")
        return distance if self.hand == "right" else -distance


def threaded_rod(spec: ThreadSpec) -> Solid:
    """One solid at the specified diameters. Starts at z = 0 with planar ends."""
    from build123d import Edge, Rot, Solid, Wire

    radius = spec.major / 2
    span = 360 / spec.starts
    top = 360 * spec.crest / spec.lead
    # For a right-hand helix, increasing the polar angle traverses the
    # axial section backwards. Swap flank spans when reversing the twist.
    rise, fall = spec.axial_runs
    if spec.hand == "left":
        rise, fall = fall, rise
    down, up = 360 * rise / spec.lead, 360 * fall / spec.lead

    def ramp(start: float, r: float, rise: float, flank: float) -> Edge:
        # Interpolate the Archimedean flank in the XY plane. Even a long
        # flank has at least one interpolation point per 5 degrees.
        steps = max(12, math.ceil(flank / 5))
        points = []
        for i in range(steps + 1):
            theta = math.radians(start + flank * i / steps)
            distance = r + rise * i / steps
            points.append((distance * math.cos(theta), distance * math.sin(theta), 0))
        return Edge.make_spline(points)

    edges = []
    for i in range(spec.starts):
        a, b = i * span, (i + 1) * span
        edges.extend([
            Edge.make_circle(radius, start_angle=a, end_angle=a + top),
            ramp(a + top, radius, -spec.depth, down),
            Edge.make_circle(spec.minor / 2, start_angle=a + top + down, end_angle=b - up),
            ramp(b - up, spec.minor / 2, spec.depth, up),
        ])
    section = Rot(0, 0, -top / 2) * Wire(edges)
    twist = 360 * spec.length / spec.travel(360)
    solid = Solid.extrude_linear_with_rotation(section, (0, 0, 0), (0, 0, spec.length), twist)
    if not solid.is_valid or len(solid.solids()) != 1 or solid.volume <= 0:
        raise ValueError("Thread sweep did not form one valid solid")
    return solid


def _dimensions(spec: ThreadSpec, fit: Clearance, wall: float) -> tuple[float, float, float]:
    _positive("wall", wall)
    if (fit.fit_class not in ("loose", "slide") or fit.axis != "xy"
            or not fit.printed_hole or not fit.printed_peg or fit.nominal != spec.major):
        raise ValueError("Resolve loose or slide for both printed parts at the major diameter in XY")
    male = spec.major / 2 - fit.peg_delta
    bore = spec.major / 2 + fit.hole_delta
    if not math.isclose(bore - male, fit.gap) or not 0 < fit.gap < spec.depth:
        raise ValueError("Need positive radial clearance smaller than the thread depth")
    # Calibration corrections may be negative. A positive engagement in CAD
    # can then disappear completely at the resolver's intended printed gap.
    if not 0 < fit.target < spec.depth:
        raise ValueError("Printed clearance target must be positive and below the thread depth")
    if not male > spec.depth:
        raise ValueError("Printer correction leaves no core")
    return male, bore, bore + wall


def _relief(spec: ThreadSpec, flank_relief: float) -> None:
    if (type(flank_relief) not in (int, float) or not math.isfinite(flank_relief)
            or flank_relief < 0 or spec.root_width + 2 * flank_relief >= spec.pitch):
        raise ValueError("Use nonnegative axial flank relief leaving a positive female crest width")


def threaded_pair(spec: ThreadSpec, fit: Clearance, *, wall: float = 3.0,
                  flank_relief: float = 0.0) -> dict[str, Solid]:
    """Build a male rod and matching internally threaded sleeve in their engaged pose.

    Supply ctx.fit.clearance("loose", spec.major) or a slide fit. The minimum
    wall outside the female root is wall. Keep both print axes vertical.
    Optional flank_relief (mm per side) widens the internal groove axially
    while preserving pitch and radial engagement. It adds axial play. Use
    the same value with check_pair. Compare separation before printing.
    For the complete starter model, ask read_docs for "threaded pair".

    from hotend_fit.threads import ThreadSpec, threaded_pair, check_pair
    spec = ThreadSpec(major=14, pitch=4, length=8, depth=0.9, crest=0.9, angle=100)
    fit = ctx.fit.clearance("loose", spec.major)
    parts = threaded_pair(spec, fit)
    report = check_pair(parts, spec, fit)
    """
    from build123d import Solid

    male, bore, outside = _dimensions(spec, fit, wall)
    _relief(spec, flank_relief)
    rod = threaded_rod(replace(spec, major=2 * male))
    tool = threaded_rod(replace(spec, major=2 * bore, crest=spec.crest + 2 * flank_relief))
    sleeve = Solid.make_cylinder(outside, spec.length).cut(tool)
    if sleeve is None or not sleeve.is_valid or len(sleeve.solids()) != 1 or sleeve.volume <= 0:
        raise ValueError("Thread relief did not leave a single valid sleeve")
    return {"rod": rod, "sleeve": sleeve.solids()[0]}


def check_pair(parts: dict[str, Solid], spec: ThreadSpec, fit: Clearance,
               *, wall: float = 3.0, flank_relief: float = 0.0) -> dict[str, float]:
    """Measure a bare rod and sleeve in the engaged pose against the intended spec.

    Probe the actual B-reps at roots, crests and both flanks of every start.
    The radial clearance and the closest 3D surface separation are different
    quantities. Raise ValueError on a mismatch. This is a sampled CAD check.
    """
    from build123d import Axis

    male, bore, outside = _dimensions(spec, fit, wall)
    _relief(spec, flank_relief)
    tol = 0.01  # mm, for kernel approximation and STEP round trips
    for name in ("rod", "sleeve"):
        part = parts.get(name)
        if part is None or not part.is_valid or len(part.solids()) != 1 or part.volume <= 0:
            raise ValueError(f"Expected one valid solid for {name}")
        bounds = part.bounding_box()
        if abs(bounds.min.Z) > tol or abs(bounds.max.Z - spec.length) > tol:
            raise ValueError(f"Wrong {name} length or axial position")

    def hits(shape: Solid, axis: Axis) -> list[float]:
        radii = [(point - axis.position).dot(axis.direction)
                 for point, _ in shape.find_intersection_points(axis)]
        return sorted(r for r in radii if r > 0)

    # Choose axial positions first. At each height the centre of crest k
    # turns by one revolution per lead. The root land is centred between
    # the current falling flank and the next rising one, possibly off p/2.
    p = spec.pitch
    rise, fall = spec.axial_runs
    # Each row gives phase, male depth and female depth. With relief,
    # probe both sets of flanks even if their slopes no longer overlap.
    probes = [(0.0, 0.0, 0.0), ((p + fall - rise) / 2, spec.depth, spec.depth)]
    for sign, run in ((-1, rise), (1, fall)):
        for fraction in (0.25, 0.75):
            offset = fraction * run
            phase = spec.crest / 2 + offset
            depth = fraction * spec.depth
            inner = max(0, (offset - flank_relief) / run) * spec.depth
            probes.append((sign * phase, depth, inner))
            if flank_relief:
                outer = min(1, (offset + flank_relief) / run) * spec.depth
                probes.append((sign * (phase + flank_relief), outer, depth))
    gaps, errors = [], []
    rod_crests, sleeve_crests = [], []
    rod, sleeve = parts["rod"], parts["sleeve"]
    direction = 1 if spec.hand == "right" else -1
    for k in range(spec.starts):
        for i, (phase, depth, female_depth) in enumerate(probes):
            z = spec.length * (i + 0.37) / len(probes)
            theta = math.tau * (k + direction * (z - phase) / p) / spec.starts
            axis = Axis((0, 0, z), (math.cos(theta), math.sin(theta), 0))
            a, b = hits(rod, axis), hits(sleeve, axis)
            if len(a) != 1 or len(b) != 2:
                raise ValueError(f"Unexpected radial crossings at z={z:g}")
            gap = b[0] - a[0]
            target = fit.gap + depth - female_depth
            error = max(abs(a[0] - (male - depth)), abs(b[0] - (bore - female_depth)),
                        abs(b[1] - outside))
            if not (0 < gap and abs(gap - target) <= tol and error <= tol):
                raise ValueError(f"Thread profile or clearance mismatch at z={z:g} on start {k + 1}")
            if depth == 0:
                rod_crests.append(a[0])
            elif female_depth == spec.depth:
                sleeve_crests.append(b[0])
            gaps.append(gap)
            errors.append(error)

    # A small profile error within tolerance must not turn an engaged
    # screw into a free sliding pin. Check both the actual CAD radii and
    # the same offsets after the fit resolver's nominal compensation.
    engagement = min(rod_crests) - max(sleeve_crests)
    correction = fit.target - fit.gap
    if min(engagement, engagement - correction) <= 1e-6:
        raise ValueError("Measured thread crests lack radial engagement")
    if min(gaps) + correction <= 1e-6:
        raise ValueError("Measured gap leaves no nominal printed clearance")
    separation = rod.distance_to(sleeve)
    if not math.isfinite(separation) or separation <= 1e-6:
        raise ValueError("Rod and sleeve touch or intersect")
    return {"samples": len(gaps), "max_profile_error": max(errors),
            "min_radial_gap": min(gaps), "max_radial_gap": max(gaps),
            "min_radial_engagement": engagement, "separation": separation}
