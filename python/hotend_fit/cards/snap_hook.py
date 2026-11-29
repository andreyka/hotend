"""The snap_hook feature card. Its use is documented on the class `SnapHook`."""

from __future__ import annotations

import math
from typing import Any

from ..fit import Clearance
from ..materials import SNAP_STRAIN_PROVENANCE, is_filled, material_label, snap_strain
from ..verify import CARD, HOST, Side
from .base import ABOVE_THE_BED, Card, CardError, Port
from .rules import BRIDGE_MAX_MM, LAYER_MAX_MM, finite, print_rules, round_up
from .snap_lid import CREST_MM, MIN_LIP_MM, MIN_RAIL_MM, SnapLid

# The catch window is cut this much past the outside of the wall so that no skin is left. It
# is cut into air, not a clearance between printed faces.
THROUGH_OVERSHOOT_MM = 0.5
# The plain bodies the gauge's halves are built on reach this far past the window (mm);
# Hotend's choice, as for the other cards' gauges.
HOST_MARGIN_MM = 3.0
HOST_PLATE_MM = 1.6
# The arm's root is rounded on its inner side with this fraction of its thickness: a design
# choice, so the bending arm has no sharp inside corner to crack from. (The outer side faces
# the wall and stays square.)
ROOT_FILLET_RATIO = 0.5
# A strain within this of the limit counts as at the limit.
STRAIN_TOLERANCE = 1e-9


class SnapHook(Card):
    """snap_hook: a cantilever hook on one part and the catch window it snaps into on the other.

        card = cards.snap_hook(length=10.0, width=6.0, wall=2.0, ctx=ctx)
        box = card.apply_a(box, at=Pos(0, 30, h))   # window in the +Y wall, inner face y = 30
        lid = card.apply_b(lid, at=Pos(0, 30, h))   # the hook hanging from the lid

    Frame: origin on A's inner wall face at the rim, +Z towards B, +Y into the wall (to
    `wall`); for a -Y wall add Rot(0, 0, 180). The arm hangs along -Z just inside the wall.

    `length`: arm from B's face to tip. `width`: across (X); the window's roof is a bridge of
    at most 20 mm, which the print rules allow without support; the `overhangs` check still
    lists it. `wall`: A's wall, at least the material's thinnest. `thickness`: default 1.2 mm.
    The lip locks; press it in through the window to release.

    The bending strain stays under `hotend_fit.materials.snap_strain` (PLA 2 %, PETG 4 %,
    guessed); a shorter arm is refused with the length that is enough; other materials are
    refused (use PLA or PETG, a `screw_boss`, or a joint by hand). Not yet proven by a print.

    Pairs: `wall` (slide), `snap`, `latch` (loose, Z, one layer or more), `side_plus`,
    `side_minus` (loose).
    """

    kind = "snap_hook"
    half_a = "catch"
    half_b = "hook"

    def __init__(self, length: float, width: float, wall: float, *, ctx: Any,
                 thickness: float | None = None, name: str | None = None,
                 _shared: dict[str, Clearance] | None = None, _declare: bool = True) -> None:
        finite("snap_hook", optional=("thickness",), length=length, width=width, wall=wall,
               thickness=thickness)
        if not (length > 0 and width > 0 and wall > 0):
            raise CardError("snap_hook length, width and wall must be positive")
        if thickness is not None and not thickness > 0:
            raise CardError("snap_hook thickness must be positive")
        super().__init__(ctx, name, _declare=_declare)
        facts = self.resolver.material
        self.strain_limit = snap_strain(self.resolver.material_id, self.resolver.material_family)
        family = material_label(self.resolver.material_id, self.resolver.material_family,
                                self.strain_limit)
        if self.strain_limit is None:
            filled = is_filled(self.resolver.material_id, self.resolver.material_family)
            raise CardError(
                (f"{family} is a filled filament: Hotend has no snap strain for it" if filled
                 else f"Hotend has no snap strain for {family}") +
                ", so it cannot tell how far a hook's "
                "arm may bend; print the hook in PLA or PETG, join the parts with a "
                "screw_boss, or draw the joint by hand"
            )
        self.strain_provenance = SNAP_STRAIN_PROVENANCE
        self.length, self.width, self.wall = float(length), float(width), float(wall)
        self.min_section = print_rules(self.resolver)["web"]
        self.thickness = max(MIN_RAIL_MM, self.min_section) if thickness is None else float(thickness)
        for value, what in ((self.thickness, "an arm thickness"), (self.width, "an arm width"),
                            (self.wall, "a catch wall")):
            if value < self.min_section - 1e-9:
                raise CardError(
                    f"{what} of {value:g} mm is thinner than {family} prints; use at least "
                    f"{round_up(self.min_section):g} mm"
                )
        self.c_wall = self._clearance(_shared, "wall", "slide", self.width)
        self.c_snap = self._clearance(_shared, "snap", "snap", self.width)
        self.c_latch = self._clearance(_shared, "latch", "loose", self.length, axis="z")
        self.c_side = self._clearance(_shared, "side", "loose", self.width)
        # A guard: the loose class aims for 0.30 mm along Z, above any layer of LAYER_MAX_MM,
        # so only a broken calibration table can reach this.
        if self.c_latch.gap < LAYER_MAX_MM - 1e-9:
            raise CardError(
                f"this printer's calibration leaves a latch gap of {self.c_latch.gap:.2f} mm, "
                f"less than one {LAYER_MAX_MM:g} mm layer; check the printer's calibration "
                "table (hotend calibrate) before drawing a hook"
            )
        window = self.width + 2 * self.c_side.gap
        if window > BRIDGE_MAX_MM + 1e-9:
            raise CardError(
                f"the catch window would be {window:.2f} mm wide, more than the "
                f"{BRIDGE_MAX_MM:g} mm its roof bridges without support; use a width of at most "
                f"{math.floor((BRIDGE_MAX_MM - 2 * self.c_side.gap) * 10) / 10:g} mm"
            )
        g_wall, g_snap = self.c_wall.gap, self.c_snap.gap
        self.lip = g_wall - g_snap
        # Guards: a slide gap always exceeds a snap gap, and the crest (a few tenths into the
        # wall) is thinner than the thinnest catch wall the check above lets through.
        if self.lip <= 0:
            raise CardError("this printer's calibration leaves no snap undercut to build")
        self.y_arm, self.y_crest = -g_wall, -g_snap
        if self.y_crest >= self.wall:
            raise CardError(
                f"the hook's lip reaches {self.y_crest:.2f} mm into the wall; use a wall of "
                f"at least {round_up(self.y_crest, above=True):g} mm"
            )
        # Heights (z, negative below the rim) of the lip and the window.
        self.lead_angle = float(facts.max_overhang_deg)
        rise = self.lip / math.tan(math.radians(self.lead_angle))
        self.z_tip = -self.length
        self.z_crest_low = self.z_tip + rise
        self.z_lip_top = self.z_crest_low + CREST_MM
        self.z_crest = (self.z_crest_low + self.z_lip_top) / 2
        self.z_window_top = self.z_lip_top + self.c_latch.gap
        self.z_window_bottom = self.z_tip - self.c_side.gap
        self.root_fillet = ROOT_FILLET_RATIO * self.thickness
        # Undercut the printed lip has to ride over, and the bending strain that costs the arm
        # (a cantilever fixed at B's face, deflected at the crest: strain = 1.5 t y / L^2).
        self.undercut = max(0.0, -self.c_snap.target)
        arm = -self.z_crest
        self.insertion_strain = 1.5 * self.thickness * self.undercut / arm**2 if arm > 0 else math.inf
        # The shortest arm that leaves wall above the window, and the shortest the strain
        # allows; a shorter one is refused with the larger, rounded up to 0.1 mm.
        lip_needed = rise + CREST_MM + self.c_latch.gap + MIN_LIP_MM
        strain_needed = (math.sqrt(1.5 * self.thickness * self.undercut / self.strain_limit)
                         + rise + CREST_MM / 2)
        self.min_length = math.ceil(max(lip_needed, strain_needed) * 10 - 1e-9) / 10
        too_bent = self.insertion_strain > self.strain_limit + STRAIN_TOLERANCE
        # The wall-above-the-window branch is a guard: with the figures Hotend holds the
        # strain always asks for the longer arm, so it is the strain that refuses.
        if too_bent or self.length < lip_needed - 1e-9:
            reason = (
                f"would be bent by {100 * min(self.insertion_strain, 9.99):.1f} % when it snaps "
                f"in, more than the {100 * self.strain_limit:g} % {family} takes (a guessed "
                "figure, not a measured one)" if too_bent else
                "leaves no wall above its catch window")
            raise CardError(
                f"a hook arm {self.length:g} mm long {reason}; use a length of at least "
                f"{self.min_length:g} mm" + (" or a thinner arm" if too_bent else "")
            )
        self._declare_pairs()

    def _declare_pairs(self) -> None:
        z_wall = self.z_window_top / 2
        wall_face = Side((0.0, 0.0, z_wall), (0.0, -1.0, 0.0), made=HOST)
        crest = Side((0.0, self.y_crest, self.z_crest), (0.0, 1.0, 0.0), made=CARD)
        self._pair("wall", self.c_wall, wall_face,
                   Side((0.0, self.y_arm, z_wall), (0.0, 1.0, 0.0), made=CARD))
        self._pair("snap", self.c_snap, wall_face, crest)
        self._pair(
            "latch", self.c_latch,
            Side((0.0, self.wall / 2, self.z_window_top), (0.0, 0.0, -1.0), made=CARD),
            Side((0.0, (self.y_arm + self.y_crest) / 2, self.z_lip_top), (0.0, 0.0, 1.0),
                 made=CARD),
        )
        half, g_side = self.width / 2, self.c_side.gap
        for sign, tag in ((1.0, "plus"), (-1.0, "minus")):
            self._pair(
                f"side_{tag}", self.c_side,
                Side((sign * (half + g_side), self.wall / 2, self.z_crest), (-sign, 0.0, 0.0),
                     made=CARD),
                Side((sign * half, self.y_arm - self.thickness / 2, self.z_crest),
                     (sign, 0.0, 0.0), made=CARD),
            )

    def _resolved(self) -> dict[str, Clearance]:
        return {"wall": self.c_wall, "snap": self.c_snap, "latch": self.c_latch,
                "side": self.c_side}

    def _args(self) -> dict:
        return {"length": self.length, "width": self.width, "wall": self.wall,
                "thickness": self.thickness}

    def gauge_dimensions(self) -> list[dict]:
        return [
            {"id": "window_width", "half": self.half_a, "feature": "hole",
             "drawn": self.width + 2 * self.c_side.gap,
             "what": "the inside width of the catch window, across" + ABOVE_THE_BED},
            {"id": "arm_width", "half": self.half_b, "feature": "peg",
             "drawn": self.width,
             "what": "the width of the hook's arm, between the plate and the lip"
                     + ABOVE_THE_BED},
        ]

    def flex_axes(self) -> dict[str, tuple[float, float, float]]:
        # The arm hangs from B's face along the card's Z and bends towards -Y.
        return {"b": (0.0, 0.0, 1.0)}

    # ---- geometry ---------------------------------------------------------------------

    def _solids_a(self) -> tuple[Any, Any]:
        from build123d import Box, Pos

        # The window starts inside the opening (air) so the cut never ends on the wall's face.
        y_low, y_high = -self.c_wall.gap, self.wall + THROUGH_OVERSHOOT_MM
        z_low, z_high = self.z_window_bottom, self.z_window_top
        window = Pos(0, (y_low + y_high) / 2, (z_low + z_high) / 2) * Box(
            self.width + 2 * self.c_side.gap, y_high - y_low, z_high - z_low)
        return None, window

    def _solids_b(self) -> tuple[Any, Any]:
        from build123d import Box, Cylinder, Pos, Rot

        back = self.y_arm - self.thickness
        arm = Pos(0, (back + self.y_arm) / 2, self.z_tip / 2) * Box(
            self.width, self.thickness, self.length)
        # The lip's profile reaches into the arm so the two fuse into one solid.
        inside = self.y_arm - self.thickness / 2
        lip = SnapLid._prism([
            (inside, self.z_tip), (self.y_arm, self.z_tip),
            (self.y_crest, self.z_crest_low), (self.y_crest, self.z_lip_top),
            (inside, self.z_lip_top),
        ], self.width)
        # The concave fillet at the root, on the inner side, under B's face.
        r = self.root_fillet
        fillet = Pos(0, back - r / 2, -r / 2) * Box(self.width, r, r) - Pos(
            0, back - r, -r) * Rot(0, 90, 0) * Cylinder(r, self.width + 1.0)
        return arm + lip + fillet, None

    def _make_ports(self) -> dict[str, Port]:
        from build123d import Box, Location, Pos

        # The arm's room inside A: the arm, the wall gap, how far the arm bends inwards while
        # the lip rides over the wall, and the fillet at the arm's root.
        bend = max(self.undercut, self.y_crest)
        back = self.y_arm - self.thickness
        y_low = min(back - bend - self.c_wall.gap, back - self.root_fillet)
        z_low = self.z_window_bottom
        room = Pos(0, y_low / 2, z_low / 2) * Box(
            self.width + 2 * self.c_side.gap, -y_low, -z_low)
        return {
            "catch": Port("catch", Location(), (0.0, 0.0, -1.0), room,
                          "the hook enters along -Z just inside the wall; keep the inside of "
                          f"the wall free {-y_low:.2f} mm deep and {-z_low:.2f} mm down from "
                          "the rim"),
            "hook": Port("hook", Location(), (0.0, 0.0, -1.0), None,
                         "the hook hangs from B's face at z = 0; that face rests on A's rim"),
        }

    def _hosts(self) -> tuple[Any, Any]:
        from build123d import Align, Box, Pos

        across = self.width + 2 * (self.c_side.gap + HOST_MARGIN_MM)
        depth = self.length + self.c_side.gap + HOST_MARGIN_MM
        wall = Pos(0, self.wall / 2, 0) * Box(
            across, self.wall, depth, align=(Align.CENTER, Align.CENTER, Align.MAX))
        y_low = self.y_arm - self.thickness - HOST_MARGIN_MM
        plate = Pos(0, (y_low + self.wall) / 2, 0) * Box(
            across, self.wall - y_low, HOST_PLATE_MM,
            align=(Align.CENTER, Align.CENTER, Align.MIN))
        return wall, plate

    def _gauge_card(self) -> Card:
        return SnapHook(self.length, self.width, self.wall, ctx=self.resolver,
                        thickness=self.thickness, name=self.name, _shared=self._resolved(),
                        _declare=False)
