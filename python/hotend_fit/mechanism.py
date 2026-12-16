"""Resolve a bounded, directed set of joints into synchronous rigid moves.

Only numerical constraints belong here. Material, profile, engagement and
clearance checks run separately, on the worker's own copy of the solids.
"""

from __future__ import annotations

import math
from typing import Annotated, Literal

from pydantic import Field, StrictFloat, model_validator

from ._schema import Coordinate, Name, Vector, _Strict


class Joint(_Strict):
    kind: Literal["prismatic", "revolute"]
    axis: Vector
    origin: Vector | None = None
    travel: Coordinate | None = None
    limits: tuple[Coordinate, Coordinate] | None = None

    @model_validator(mode="after")
    def _frame(self) -> Joint:
        if math.hypot(*self.axis) < 1e-6:
            raise ValueError("a joint needs a nonzero axis")
        if (self.kind == "revolute") != (self.origin is not None):
            raise ValueError("supply an origin for a revolute joint only")
        return self

    @property
    def direction(self):
        length = math.hypot(*self.axis)
        return tuple(v / length for v in self.axis)


class Shaft(_Strict):
    kind: Literal["shaft"]
    driver: Name
    follower: Name


Teeth = Annotated[int, Field(strict=True, ge=4, le=160)]


class _GearPair(_Strict):
    driver: Name
    follower: Name
    teeth: tuple[Teeth, Teeth]
    module_mm: StrictFloat = Field(gt=0, le=1000)


class Spur(_GearPair):
    kind: Literal["spur"]
    offset_mm: StrictFloat = Field(default=0, ge=0, le=1000)


class Bevel(_GearPair):
    """External right-angle pair. Origins are the centres of matched pitch sections."""

    kind: Literal["bevel"]


Link = Annotated[Shaft | Spur | Bevel, Field(discriminator="kind")]


class Interface(_Strict):
    parts: tuple[Name, Name]
    min_mm: StrictFloat = Field(default=0, ge=0, le=100_000)
    max_mm: StrictFloat | None = Field(default=None, ge=0, le=100_000)

    @model_validator(mode="after")
    def _bound(self) -> Interface:
        if self.max_mm is None and self.min_mm == 0:
            raise ValueError("specify a positive minimum or a maximum gap")
        if self.max_mm is not None and self.max_mm < self.min_mm:
            raise ValueError("maximum gap is below the minimum")
        return self


def joint_gain(link: Link, a: Joint, b: Joint) -> float:
    """Follower travel divided by driver travel in the two declared axis frames."""
    pair = f"{link.driver} and {link.follower}"
    if a.origin is None or b.origin is None:
        raise ValueError(f"{pair} need revolute joints")
    dot = math.sumprod(a.direction, b.direction)
    delta = [y - x for x, y in zip(a.origin, b.origin, strict=True)]
    axial = math.sumprod(delta, a.direction)
    if isinstance(link, Bevel):
        if abs(dot) > 1e-8:
            raise ValueError(f"{pair} need perpendicular axes for right-angle bevel gears")
        # Each pitch centre's distance from the apex is the other gear's
        # pitch radius. A residual normal to both axes means they are skew.
        da, db = -axial, math.sumprod(delta, b.direction)
        projected = [db * y - da * x for x, y in zip(a.direction, b.direction, strict=True)]
        if math.dist(delta, projected) > 1e-5:
            raise ValueError(f"{pair} need intersecting shafts with one pitch apex")
        ra, rb = (n * link.module_mm / 2 for n in link.teeth)
        if da == 0 or db == 0 or abs(abs(da) - rb) > 1e-5 or abs(abs(db) - ra) > 1e-5:
            raise ValueError(f"Place the pitch section centres of {pair} at {rb:g} and {ra:g} mm "
                             "from their apex. Use the module at that section")
        # External gears turn oppositely about axes pointing out from the apex.
        return -math.copysign(ra / rb, da * db)
    sign = 1 if dot >= 0 else -1
    if math.dist(a.direction, [sign * x for x in b.direction]) > 1e-8:
        raise ValueError(f"{pair} need parallel axes")
    radial = math.dist(delta, [axial * x for x in a.direction])
    if isinstance(link, Shaft):
        if radial > 1e-5:
            raise ValueError(f"{pair} must share a shaft axis (offset {radial:g} mm)")
        return sign
    if abs(axial) > 1e-5:
        raise ValueError(f"place the origins of {pair} in one working plane across both gears")
    expected = sum(link.teeth) * link.module_mm / 2 + link.offset_mm
    if abs(radial - expected) > 1e-5:
        raise ValueError(f"{pair} have {radial:g} mm between axes, expected {expected:g} mm "
                         "from tooth counts, module and offset_mm")
    return -sign * link.teeth[0] / link.teeth[1]


class Mechanism(_Strict):
    joints: dict[Name, Joint] = Field(min_length=1, max_length=8)
    links: tuple[Link, ...] = Field(default=(), max_length=7)
    interfaces: tuple[Interface, ...] = Field(default=(), max_length=8)
    rpm: StrictFloat | None = Field(default=None, ge=1, le=10000)
    removal: int | None = Field(default=None, strict=True, ge=1, le=4)

    @model_validator(mode="after")
    def _connections(self) -> Mechanism:
        if self.rpm is not None and not any(isinstance(link, _GearPair) for link in self.links):
            raise ValueError("rpm is the input speed magnitude of a geared transmission")
        if self.removal and (len(self.joints) != 1 or self.interfaces or self.links
                             or next(iter(self.joints.values())).kind != "prismatic"):
            raise ValueError("each removal needs a single sliding part without links or gap limits")
        seen = set()
        for gap in self.interfaces:
            pair = frozenset(gap.parts)
            if len(pair) != 2 or pair in seen or pair.isdisjoint(self.joints):
                raise ValueError("use each gap pair once with two different parts, one moving")
            seen.add(pair)
        followers = set()
        profiles = {}
        for link in self.links:
            if link.driver not in self.joints or link.follower not in self.joints:
                raise ValueError("each link must name two declared joints")
            if link.follower in followers:
                raise ValueError(f"only one driver can turn {link.follower}")
            followers.add(link.follower)
            if isinstance(link, _GearPair):
                for name, teeth in zip((link.driver, link.follower), link.teeth, strict=True):
                    spec = link.kind, teeth, link.module_mm
                    if profiles.setdefault(name, spec) != spec:
                        raise ValueError(f"conflicting tooth counts or modules for {name}, or different gear types")
        return self

    def resolve(self, steps: int) -> list[dict]:
        incoming = {link.follower: link for link in self.links}
        travels = {}

        def solve(name: str, trail: tuple[str, ...]) -> float:
            if name in travels:
                return travels[name]
            if name in trail:
                raise ValueError(f"cyclic transmission at {name}, use one driving joint")
            joint = self.joints[name]
            travel = joint.travel
            if link := incoming.get(name):
                driver = solve(link.driver, (*trail, name))
                derived = driver * joint_gain(link, self.joints[link.driver], joint)
                if travel is not None and not math.isclose(derived, travel, abs_tol=1e-6):
                    raise ValueError(f"{name} must turn {derived:g} degrees, requested {travel:g}. "
                                     "Check the ratio, axis direction and tooth counts")
                travel = derived
                if isinstance(link, _GearPair):
                    pitches = abs(driver) * link.teeth[0] / 360
                    if 4 * pitches > steps + 1e-8:
                        raise ValueError(f"use at least four intervals per tooth pitch for "
                                         f"{link.driver} ({pitches:g} pitches), or shorten travel")
            if travel is None:
                raise ValueError(f"give driving joint {name} a signed travel in degrees or mm")
            if joint.limits is not None:
                low, high = joint.limits
                if low > min(0, travel) + 1e-9 or high < max(0, travel) - 1e-9:
                    raise ValueError(f"{name} travel from 0 to {travel:g} exceeds its limits")
            travels[name] = travel
            return travel

        moves = []
        for name, joint in self.joints.items():
            travel = solve(name, ())
            if joint.kind == "prismatic":
                moves.append({"part": name, "translate": [v * travel for v in joint.direction]})
            else:
                moves.append({"part": name, "rotate": {
                    "axis": joint.axis, "origin": joint.origin, "degrees": travel}})
        return moves
