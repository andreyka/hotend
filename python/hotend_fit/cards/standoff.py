"""The standoff feature card. Its use is documented on the class `Standoff`."""

from __future__ import annotations

import math
from typing import Any

from ..fit import Clearance
from .base import Card, CardError, Port
from .rules import finite, print_rules
from .screw_boss import ScrewBoss

BASES = ("fillet", "gussets", "plain")
# With base="gussets": this many ribs, at right angles along the frame's X and Y, each
# reaching out from the boss by the boss's own radius, so the foot is twice the boss across.
# Hotend's choice (style).
GUSSETS = 4
GUSSET_REACH_RATIO = 0.5
# The plain body the gauge's standoff stands on is this much wider than the foot (mm), as the
# screw boss's gauge (Hotend's choice).
HOST_MARGIN_MM = 6.0


class Standoff(ScrewBoss):
    """standoff, the feature card (not the contract requirement of the same name): a post.

    It holds a printed part (a cover, a carrier plate) at a height on a floor and makes the
    screw's through hole in it. A bought board is not half B: its holes are its maker's.

        card = cards.standoff(screw="M3", kind="heat_set", height=6.0, plate=1.6, ctx=ctx)
        base = card.apply_a(base, at=Pos(x, y, floor + 6.0))   # the post on the floor
        plate = card.apply_b(plate, at=Pos(x, y, floor + 6.0)) # the screw's through hole

    At 6 mm it takes the M3-0.5-4 insert, the longest that fits (the 5.7 mm one needs 6.02).

    `screw`, `kind`, `height`, `plate`, `insert`, `maker` and the frame are `screw_boss`'s:
    origin on the post's top, floor at z = -height; `self_tap` or `heat_set` (bd_warehouse
    inserts, CNCKitchen or ruthex). `base` on the flat floor:
    - `fillet` (default): concave, radius `fillet`, default the post's wall, at most `height`;
    - `gussets`: four ribs along X and Y, as thick as the wall, reaching out by the post's
      radius at the material's steepest overhang;
    - `plain`: none.
    Pairs: those of `screw_boss`.
    """

    kind = "standoff"
    half_a = "standoff"
    half_b = "plate"

    def __init__(self, screw: str = "M3", kind: str = "self_tap", *, height: float = 8.0,
                 plate: float = 2.4, ctx: Any, base: str = "fillet",
                 fillet: float | None = None, insert: str | None = None,
                 maker: str = "CNCKitchen", name: str | None = None,
                 _shared: dict[str, Clearance] | None = None, _declare: bool = True) -> None:
        finite("standoff", optional=("fillet",), height=height, plate=plate, fillet=fillet)
        if base not in BASES:
            raise CardError(f"standoff base must be one of {', '.join(BASES)}, got {base!r}")
        if fillet is not None and base != "fillet":
            raise CardError("standoff fillet is the radius of base='fillet'; leave it out "
                            f"for base={base!r}")
        if fillet is not None and not 0 < fillet <= height:
            raise CardError(f"standoff fillet must be more than 0 and at most {height:g} mm "
                            f"(the height), got {fillet!r}")
        super().__init__(screw, kind, height=height, plate=plate, ctx=ctx, insert=insert,
                         maker=maker, name=name, _shared=_shared, _declare=_declare)
        self.base = base
        self.post_wall = self.boss_diameter / 2 - self.hole_radius
        self.fillet = None
        self.foot_diameter = self.boss_diameter
        if base == "fillet":
            self.fillet = min(self.post_wall, self.height) if fillet is None else float(fillet)
            self.foot_diameter = self.boss_diameter + 2 * self.fillet
        elif base == "gussets":
            facts = self.resolver.material
            self.gusset_thickness = max(self.post_wall, print_rules(self.resolver)["web"])
            self.gusset_reach = GUSSET_REACH_RATIO * self.boss_diameter
            slope = math.tan(math.radians(float(facts.max_overhang_deg)))
            self.gusset_height = min(self.height, self.gusset_reach / slope)
            self.foot_diameter = self.boss_diameter + 2 * self.gusset_reach

    def _args(self) -> dict:
        return {**super()._args(), "base": self.base, "fillet": self.fillet}

    def _foot(self) -> Any:
        """The fillet or the gussets, standing on z = -height, or None."""
        from build123d import Align, Cylinder, Plane, Polygon, Pos, Rot, Torus, extrude

        radius = self.boss_diameter / 2
        if self.base == "fillet":
            bottom = (Align.CENTER, Align.CENTER, Align.MIN)
            disc = Pos(0, 0, -self.height) * Cylinder(radius + self.fillet, self.fillet,
                                                       align=bottom)
            groove = Pos(0, 0, -self.height + self.fillet) * Torus(radius + self.fillet,
                                                                    self.fillet)
            return disc - groove
        if self.base == "gussets":
            # The rib's profile starts inside the post's wall (not in its hole) so the two fuse,
            # and its slope runs on into the post: a flat top would leave a sliver outside
            # the round post, narrower than a nozzle.
            inside = self.hole_radius + self.post_wall / 2
            z0, outer = -self.height, radius + self.gusset_reach
            rise = self.gusset_height / self.gusset_reach
            z_inside = z0 + rise * (outer - inside)
            if z_inside <= 0.0:
                points = [(inside, z0), (outer, z0), (inside, z_inside)]
            else:
                points = [(inside, z0), (outer, z0), (outer + z0 / rise, 0.0), (inside, 0.0)]
            profile = Plane.XZ * Polygon(*points, align=None)
            rib = extrude(profile, amount=self.gusset_thickness / 2, both=True)
            ribs = rib
            for turn in range(1, GUSSETS):
                ribs = ribs + Rot(0, 0, 360.0 * turn / GUSSETS) * rib
            return ribs
        return None

    def _solids_a(self) -> tuple[Any, Any]:
        boss, hole = super()._solids_a()
        foot = self._foot()
        return (boss if foot is None else boss + foot), hole

    def _make_ports(self) -> dict[str, Port]:
        from build123d import Align, Cylinder, Location

        head = Cylinder(self.screw.head_diameter / 2 + self.free.gap, self.screw.head_height,
                        align=(Align.CENTER, Align.CENTER, Align.MIN))
        return {
            "standoff": Port("standoff", Location(), (0.0, 0.0, -1.0), None,
                             f"a post {self.boss_diameter:.2f} mm across with a foot "
                             f"{self.foot_diameter:.2f} mm across stands on a flat floor at "
                             f"z = -{self.height:g}; the screw arrives along -Z"),
            "plate": Port("plate", Location((0, 0, self.plate)), (0.0, 0.0, -1.0), head,
                          "the screw head rests on the plate's outer face; keep its "
                          "footprint flat and free"),
        }

    def _hosts(self) -> tuple[Any, Any]:
        from build123d import Align, Box, Pos

        side = self.foot_diameter + HOST_MARGIN_MM
        floor = Pos(0, 0, -self.height) * Box(
            side, side, 2.0, align=(Align.CENTER, Align.CENTER, Align.MAX))
        plate = Box(side, side, self.plate, align=(Align.CENTER, Align.CENTER, Align.MIN))
        return floor, plate

    def _gauge_card(self) -> Card:
        return Standoff(
            self.screw.designation, self.boss_kind, height=self.height, plate=self.plate,
            ctx=self.resolver, base=self.base, fillet=self.fillet,
            insert=self.insert.size if self.insert else None, maker=self.maker,
            name=self.name, _shared=self._resolved(), _declare=False,
        )
