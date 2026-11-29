"""The vent_grid feature card. Its use is documented on the class `VentGrid`."""

from __future__ import annotations

import math
from typing import Any

from ..verify import common_volume
from .base import Card, CardError, Port, as_location, as_shape
from .rules import BRIDGE_MAX_MM, HOLE_CEILING_MAX_MM, finite, print_rules, round_up

__all__ = ["VentGrid", "print_rules"]

PATTERNS = ("slots", "hex")
# The openings are cut this much past both faces of the wall so that no skin is left. It is
# cut into air, not a clearance between printed faces.
THROUGH_OVERSHOOT_MM = 0.5
# At most this many openings in one grid: Hotend's limit, so that cutting one grid stays a
# small part of a build's time. A larger area is several cards.
MAX_OPENINGS = 400
# The coupon (`gauge_set`) is a piece of the grid at most this many openings across each way,
# with a border of this many webs: Hotend's choice, enough to show how webs and openings print.
COUPON_OPENINGS = 3
COUPON_BORDER_WEBS = 2.0
# Host material may differ from a full slab by this fraction of its volume (kernel rounding).
FLAT_TOLERANCE = 1e-6
SQRT3 = math.sqrt(3.0)


class VentGrid(Card):
    """vent_grid: a grid of slots or hexagons cut through a flat wall, for air.

        card = cards.vent_grid(size=(40, 20), wall=2.0, opening=2.5, ctx=ctx)
        case = card.apply_a(case, at=Plane.XZ.offset(30))   # the -Y face, 30 mm out

    Frame: origin at the grid's centre on the wall's outer face, +Z out of the part, the wall
    from z = 0 to -`wall`. `Plane.XZ` faces -Y: on a part centred on the origin,
    `Plane.XZ.offset(d)` is its -Y face d mm out, grid Y up. One half (`wall`): no apply_b.

    `size` (x, y): the area of the openings, mm; whole openings only, centred. `wall`: the
    wall there; flat over `size` plus one web, air in front and behind, or refused.
    `opening`: slot width or hexagon across flats, at least two nozzle widths. `pattern`:
    `slots` (along Y; split by a tie past 20 mm) or `hex` (flats along X). `web`: default
    and minimum the material's thinnest wall, at least a nozzle (`print_rules`). With Y up the
    roofs are hole ceilings of at most 8 mm and short bridges the print rules allow without
    support; the `overhangs` check still lists them.
    `count`, `open_area` (mm2), `open_ratio` report what it lets through.
    """

    kind = "vent_grid"
    half_a = "wall"
    half_b = None

    def __init__(self, size: tuple[float, float], wall: float, opening: float, *, ctx: Any,
                 pattern: str = "slots", web: float | None = None,
                 name: str | None = None) -> None:
        try:
            width, height = size
        except (TypeError, ValueError):
            raise CardError("vent_grid size must be (x size, y size) in mm") from None
        finite("vent_grid", optional=("web",), size_x=width, size_y=height, wall=wall,
               opening=opening, web=web)
        if pattern not in PATTERNS:
            raise CardError(f"vent_grid pattern must be one of {', '.join(PATTERNS)}, "
                            f"got {pattern!r}")
        if not (width > 0 and height > 0 and wall > 0 and opening > 0):
            raise CardError("vent_grid size, wall and opening must be positive")
        super().__init__(ctx, name, _declare=False)
        rules = print_rules(self.resolver)
        self.min_web, self.min_opening = rules["web"], rules["opening"]
        self.size, self.wall, self.opening = (float(width), float(height)), float(wall), float(opening)
        self.pattern = pattern
        self.web = self.min_web if web is None else float(web)
        family = self.resolver.material.family or "an unknown material"
        if not self.web >= self.min_web - 1e-9:
            raise CardError(
                f"a web of {self.web:g} mm is thinner than {family} with a "
                f"{rules['nozzle']:g} mm nozzle prints; use a web of at least "
                f"{self.min_web:g} mm"
            )
        if not self.opening >= self.min_opening - 1e-9:
            raise CardError(
                f"an opening of {self.opening:g} mm does not print open with a "
                f"{rules['nozzle']:g} mm nozzle; use at least {self.min_opening:g} mm"
            )
        if pattern == "slots" and self.opening > HOLE_CEILING_MAX_MM + 1e-9:
            raise CardError(
                f"slots {self.opening:g} mm wide have round ends wider than the "
                f"{HOLE_CEILING_MAX_MM:g} mm a hole's roof prints without support; use at most "
                f"{HOLE_CEILING_MAX_MM:g} mm or hexagons"
            )
        if pattern == "hex" and self.opening / SQRT3 > BRIDGE_MAX_MM + 1e-9:
            raise CardError(
                f"hexagons {self.opening:g} mm across have a flat roof longer than the "
                f"{BRIDGE_MAX_MM:g} mm bridge that prints without support; use at most "
                f"{BRIDGE_MAX_MM * SQRT3:.1f} mm"
            )
        self.segments, self.slot_length = self._segments()
        count = self._count()
        if count > MAX_OPENINGS:
            raise CardError(
                f"this vent_grid would cut {count} openings, more than the {MAX_OPENINGS} "
                "one card cuts; use a larger opening or several cards"
            )
        self.centers = self._centers()
        if not self.centers:
            low_x, low_y = self._one_opening()
            raise CardError(
                f"a vent_grid of {width:g} x {height:g} mm holds no whole opening; make it "
                f"at least {round_up(low_x):g} x {round_up(low_y):g} mm"
            )
        self.count = len(self.centers)
        self.open_area = self.count * self._opening_area()
        self.open_ratio = self.open_area / (self.size[0] * self.size[1])

    # ---- layout -----------------------------------------------------------------------

    def _segments(self) -> tuple[int, float]:
        """How many slots one column holds and how long each is. A slot longer than a bridge
        Hotend prints without support is split by ties one web wide: with the grid turned so
        its slots lie flat, each slot's roof is then a bridge of at most BRIDGE_MAX_MM. This
        is a design choice, made with that rule's number."""
        height = self.size[1]
        if self.pattern != "slots" or height <= BRIDGE_MAX_MM:
            return 1, height
        segments = math.ceil((height + self.web) / (BRIDGE_MAX_MM + self.web) - 1e-9)
        length = (height - (segments - 1) * self.web) / segments
        if length < self.opening:
            # Too short for two whole slots and a tie: one row of 20 mm slots, centred.
            return 1, BRIDGE_MAX_MM
        return segments, length

    def _one_opening(self) -> tuple[float, float]:
        """(x, y) extent of one opening."""
        if self.pattern == "slots":
            return self.opening, self.opening
        return 2.0 * self.opening / SQRT3, self.opening

    def _opening_area(self) -> float:
        if self.pattern == "slots":
            # A stadium: the rectangle between the two half circles and the circle.
            return (self.slot_length - self.opening) * self.opening + math.pi * self.opening**2 / 4
        return SQRT3 / 2.0 * self.opening**2

    def _honeycomb_rows(self) -> tuple[float, float, float, int]:
        """The honeycomb laid out with points along Y' = X: (half extent across rows, half
        extent along a row, row spacing, rows each side of the middle)."""
        pitch = self.opening + self.web
        along = self.size[1] / 2.0 - self.opening / 2.0
        across = self.size[0] / 2.0 - self.opening / SQRT3
        row = pitch * SQRT3 / 2.0
        rows = math.floor(across / row + 1e-9) if across >= -1e-9 else -1
        return along, across, row, rows

    def _count(self) -> int:
        """How many openings the layout holds, counted before any is listed."""
        if self.pattern == "slots":
            if self.slot_length < self.opening - 1e-9 or self.size[0] < self.opening - 1e-9:
                return 0
            columns = math.floor((self.size[0] - self.opening) / (self.opening + self.web) + 1e-9) + 1
            return columns * self.segments
        along, _, _, rows = self._honeycomb_rows()
        if rows < 0 or along < -1e-9:
            return 0
        pitch = self.opening + self.web
        total = 0
        for j in range(-rows, rows + 1):
            shift = 0.5 * pitch if j % 2 else 0.0
            total += max(0, math.floor((along - shift) / pitch + 1e-9)
                         + math.floor((along + shift) / pitch + 1e-9) + 1)
        return total

    def _centers(self) -> list[tuple[float, float]]:
        pitch = self.opening + self.web
        if self.pattern == "slots":
            if self._count() == 0:
                return []
            columns = self._count() // self.segments
            first = -(columns - 1) * pitch / 2.0
            step = self.slot_length + self.web
            low = -(self.segments - 1) * step / 2.0
            return [(first + i * pitch, low + k * step)
                    for k in range(self.segments) for i in range(columns)]
        # Honeycomb with flats along X: neighbours one pitch apart along Y, columns 0.866
        # pitch apart along X and every other column moved half a pitch; flat to flat, the
        # material between two neighbours is one web everywhere.
        along, _, row, rows = self._honeycomb_rows()
        if rows < 0 or along < -1e-9:
            return []
        centers = []
        for j in range(-rows, rows + 1):
            shift = 0.5 * pitch if j % 2 else 0.0
            reach = math.floor((along + shift) / pitch + 1e-9) + 1
            for i in range(-reach, reach + 1):
                y = i * pitch - shift
                if abs(y) <= along + 1e-9:
                    centers.append((j * row, y))
        return sorted(centers, key=lambda c: (c[1], c[0]))

    def _cut(self) -> Any:
        from build123d import (
            BuildSketch,
            Circle,
            Locations,
            Pos,
            RegularPolygon,
            SlotOverall,
            extrude,
        )

        with BuildSketch() as sketch, Locations(*self.centers):
            if self.pattern == "slots" and self.slot_length - self.opening < 1e-6:
                Circle(self.opening / 2)
            elif self.pattern == "slots":
                SlotOverall(self.slot_length, self.opening, rotation=90)
            else:
                RegularPolygon(self.opening / SQRT3, 6, rotation=0)
        depth = self.wall + 2 * THROUGH_OVERSHOOT_MM
        return Pos(0, 0, -self.wall - THROUGH_OVERSHOOT_MM) * extrude(sketch.sketch, depth)

    # ---- card interface ---------------------------------------------------------------

    def _solids_a(self) -> tuple[Any, Any]:
        return None, self._cut()

    def _solids_b(self) -> tuple[Any, Any]:
        return None, None

    def apply_a(self, part: Any, at: Any = None) -> Any:
        """Cut the grid into `part` with the card's frame at `at` on a flat face of it;
        returns the new part. Refused when the face is not flat over the grid or the wall
        there is not `wall` thick."""
        from build123d import Align, Box, Pos

        shape, frame = as_shape(part), as_location(at)
        width, height = (v + 2 * self.min_web for v in self.size)
        top = (Align.CENTER, Align.CENTER, Align.MAX)
        bottom = (Align.CENTER, Align.CENTER, Align.MIN)
        behind = Box(width, height, self.wall, align=top)
        if common_volume(shape, frame * behind) < behind.volume * (1 - FLAT_TOLERANCE):
            raise CardError(
                f"{self.name} is not on a flat face with material all through the {self.wall:g} "
                f"mm wall over {width:g} x {height:g} mm (the grid and one web around it); "
                "check 'at' and the size"
            )
        for room, what in (
            (Box(width, height, THROUGH_OVERSHOOT_MM, align=bottom), "in front of the face"),
            (Pos(0, 0, -self.wall) * Box(width, height, THROUGH_OVERSHOOT_MM, align=top),
             f"behind the {self.wall:g} mm wall"),
        ):
            if common_volume(shape, frame * room) > room.volume * FLAT_TOLERANCE:
                raise CardError(
                    f"{self.name} needs air {what} over the grid; the part has material "
                    "there, so 'at' is not on its outer face or the wall is thicker than "
                    f"{self.wall:g} mm there"
                )
        return self._apply("a", shape, frame, None, self._cut())

    def _make_ports(self) -> dict[str, Port]:
        from build123d import Location

        return {
            "wall": Port("wall", Location(), (0.0, 0.0, -1.0), self._cut(),
                         f"{self.count} openings through the wall, {self.open_area:.1f} mm2 "
                         "open; keep them free on both sides"),
        }

    def _hosts(self) -> tuple[Any, Any]:
        from build123d import Align, Box

        border = COUPON_BORDER_WEBS * self.web
        slab = Box(self.size[0] + 2 * border, self.size[1] + 2 * border, self.wall,
                   align=(Align.CENTER, Align.CENTER, Align.MAX))
        return slab, None

    def _gauge_card(self) -> Card:
        across = COUPON_OPENINGS * (self.opening + self.web)
        if self.pattern == "slots":
            size = (min(self.size[0], across), min(self.size[1], across))
        else:
            size = (min(self.size[0], 2 * self.opening / SQRT3 + across),
                    min(self.size[1], across))
        return VentGrid(size, self.wall, self.opening, ctx=self.resolver, pattern=self.pattern,
                        web=self.web, name=self.name)

    def _args(self) -> dict:
        return {"size": list(self.size), "wall": self.wall, "opening": self.opening,
                "pattern": self.pattern, "web": self.web}
