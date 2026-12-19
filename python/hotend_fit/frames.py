"""Rigid placement from local feature frames. Independent checks run on the built parts."""

from __future__ import annotations

import math
from collections import deque
from typing import TYPE_CHECKING, Annotated

from pydantic import Field, field_validator, model_validator

from ._schema import Coordinate, Name, Vector, _Strict

if TYPE_CHECKING:
    from build123d import Location


class _Frame(_Strict):
    origin: Vector
    axis: Vector
    clock: Vector

    @field_validator("origin", "axis", "clock", mode="before")
    @classmethod
    def _ordered(cls, value):
        if not isinstance(value, (list, tuple)) or len(value) != 3:
            raise ValueError("give an ordered XYZ list or tuple")
        return value

    @model_validator(mode="after")
    def _directions(self) -> _Frame:
        z, x = math.hypot(*self.axis), math.hypot(*self.clock)
        if min(z, x) < 1e-6:
            raise ValueError("axis and clock must be nonzero directions")
        if abs(math.sumprod(self.axis, self.clock)) > 1e-8 * z * x:
            raise ValueError("clock must be perpendicular to axis")
        return self

    def location(self) -> Location:
        from build123d import Plane

        return Plane(origin=self.origin, x_dir=self.clock, z_dir=self.axis).location


_Reference = Annotated[str, Field(pattern=r"^[a-z][a-z0-9_]{0,31}\.[a-z][a-z0-9_]{0,31}$")]


class _Mate(_Strict):
    base: _Reference
    moving: _Reference
    offset_mm: Coordinate = 0
    roll_deg: Coordinate = 0


_Features = Annotated[dict[Name, _Frame], Field(min_length=1, max_length=64)]


class _Layout(_Strict):
    anchor: Name
    frames: dict[Name, _Features] = Field(min_length=1, max_length=64)
    mates: dict[Name, _Mate] = Field(max_length=128)


def solve_frames(frames: dict, mates: dict, *, anchor: str) -> dict[str, Location]:
    """Place an assembly by named local frames. Return a build123d Location per part.

    Each frame has an origin in mm, a +Z axis and a perpendicular +X clock
    direction in that part's own coordinates. Align moving to base, then
    offset along base +Z and roll about it (right hand, degrees, both
    signed and optional). The anchor part stays in its original pose.

        from build123d import Box
        from hotend_fit.frames import solve_frames

        PARAMS = {}
        ASSEMBLY = {"lug": {"mate": "plate.side", "seat_at": [6, 2, 0], "gap_mm": 0}}

        def build(p, ctx):
            parts = {"plate": Box(12, 14, 8), "lug": Box(6, 2, 4)}
            frames = {
                "plate": {"side": {"origin": (6, 2, 0), "axis": (1, 0, 0), "clock": (0, 1, 0)}},
                "lug": {"foot": {"origin": (0, 0, -2), "axis": (0, 0, 1), "clock": (1, 0, 0)}},
            }
            mates = {"mount": {"base": "plate.side", "moving": "lug.foot",
                               "offset_mm": 0, "roll_deg": 90}}
            pose = solve_frames(frames, mates, anchor="plate")
            return {name: pose[name] * part for name, part in parts.items()}

    Connect every part to the anchor in either direction. Conflicting cycles
    raise ValueError. Use ASSEMBLY targets to check the actual geometry.
    """
    from build123d import Location, Pos, Rot

    layout = _Layout(anchor=anchor, frames=frames, mates=mates)
    if layout.anchor not in layout.frames:
        raise ValueError(f"unknown anchor part {layout.anchor!r}")

    features = {f"{part}.{key}": frame for part, local in layout.frames.items()
                for key, frame in local.items()}
    graph = {part: [] for part in layout.frames}
    # Stable traversal order even when two paths reach a part at the same depth.
    for name, mate in sorted(layout.mates.items()):
        for ref in (mate.base, mate.moving):
            if ref not in features:
                raise ValueError(f"mate {name!r} references unknown frame {ref!r}")
        a, b = mate.base.split(".")[0], mate.moving.split(".")[0]
        if a == b:
            raise ValueError(f"mate {name!r} needs two different parts")
        # A * here = B * there. Carry the offset with the base, even in reverse.
        here = features[mate.base].location() * Pos(0, 0, mate.offset_mm) * Rot(0, 0, mate.roll_deg)
        there = features[mate.moving].location()
        graph[a].append((name, b, here, there))
        graph[b].append((name, a, there, here))

    poses = {layout.anchor: Location()}
    queue = deque(poses)
    visited = set()
    while queue:
        part = queue.popleft()
        for name, other, here, there in graph[part]:
            if name in visited:
                continue
            visited.add(name)
            target = poses[part] * here
            if other not in poses:
                poses[other] = target * there.inverse()
                queue.append(other)
                continue
            # Close the loop at the actual datum. Euler angles can wrap or be singular.
            error = target.inverse() * poses[other] * there
            mm = error.position.length
            angle = abs(math.degrees(error.wrapped.Transformation().GetRotation().GetRotationAngle()))
            if mm > 1e-6 or angle > 1e-6:
                mate = layout.mates[name]
                raise ValueError(f"conflicting mate {name!r} ({mate.base} to {mate.moving}): "
                                 f"cycle misses by {mm:.6g} mm and {angle:.6g} degrees")

    if missing := sorted(graph.keys() - poses.keys()):
        raise ValueError(f"parts disconnected from anchor {layout.anchor!r}: {', '.join(missing)}")
    return poses
