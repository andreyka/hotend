"""The spring_lip feature card. Its use is documented on the class `SpringLip`."""

from __future__ import annotations

import math
from typing import Any

from .base import Card, CardError, Gauge, as_location, as_shape, frame_to_json
from .rules import finite, thinnest_wall

__all__ = ["SpringLip"]

MIN_CUTS, MAX_CUTS, DEFAULT_CUTS = 2, 12, 4
# A slot is cut this far past the wall's outer face and up past the rim, into air (mm).
THROUGH_OVERSHOOT_MM = 1.0
# The coupon (`gauge_set`): a piece of wall this long with one slot in its middle (mm).
COUPON_LENGTH_MM = 20.0
# The corner bands cleared of lip reach this much further toward the sides (mm), so a ray
# along a band's edge meets no lip.
CORNER_CLEAR_MARGIN_MM = 0.5
# The slot's width when none is given, unless the thinnest wall is wider (mm).
DEFAULT_CUT_WIDTH_MM = 1.0


class SpringLip(Card):
    """spring_lip: corner slots that let a stiff lip spring over a held thing.

        lip = cards.spring_lip(pocket, wall=p.wall, cut_depth=p.cut_depth, ctx=ctx)
        case = lip.apply_a(case)

    A `pocket` with fit "hold": `cuts` slots (4, at corners cleared of lip), `cut_width`
    wide, through the `wall` from the rim down `cut_depth`. Bend as cut at the tightest gap
    (limit guessed); only as drawn: not decided; else trapped.
    """

    kind = "spring_lip"
    half_a = "wall"
    half_b = None

    def __init__(self, pocket: Any, wall: float, *, ctx: Any, cut_depth: float,
                 cuts: int = DEFAULT_CUTS, cut_width: float | None = None, name: str | None = None,
                 _at: Any = None) -> None:
        from ..materials import material_label, snap_strain
        from ..reference import Pocket

        super().__init__(ctx, name, _declare=False)
        if not isinstance(pocket, Pocket):
            raise CardError("spring_lip cuts the wall of a pocket: pass the pocket that "
                            "reference.pocket(\"hold\", ...) made")
        if pocket.fit != "hold":
            raise CardError('spring_lip needs a pocket with fit "hold"')
        if pocket.resolver is not self.resolver:
            raise CardError("spring_lip and its pocket need the same ctx")
        facts = self.resolver.material
        if facts.flexible:
            raise CardError("spring_lip: TPU holds by stretch; leave the cuts out")
        material = {"id": self.resolver.material_id, "family": self.resolver.material_family}
        strain = snap_strain(material)
        if strain is None:
            raise CardError(
                f"spring_lip: {material_label(material, strain=None)} has no spring strain "
                "Hotend knows; split the frame (name it in removable) or print in TPU")
        thinnest = thinnest_wall(self.resolver)
        if cut_width is None:
            cut_width = max(DEFAULT_CUT_WIDTH_MM, thinnest)
        finite("spring_lip", wall=wall, cut_depth=cut_depth, cut_width=cut_width)
        if not (wall > 0 and cut_depth > 0):
            raise CardError("spring_lip wall and cut_depth must be positive")
        if isinstance(cuts, bool) or not isinstance(cuts, int) or not MIN_CUTS <= cuts <= MAX_CUTS:
            raise CardError(f"spring_lip cuts must be a whole number from {MIN_CUTS} to "
                            f"{MAX_CUTS}, got {cuts!r}")
        if not cut_width >= thinnest - 1e-9:
            raise CardError(f"a spring cut {cut_width:g} mm wide does not print open; use at "
                            f"least {thinnest:g} mm")
        self.pocket, self.strain = pocket, strain
        self.wall, self.cut_depth = float(wall), float(cut_depth)
        self.cuts, self.cut_width = cuts, float(cut_width)
        self.slots = self._layout(pocket, cuts) if _at is None else [tuple(float(v) for v in s) for s in _at]
        if len(self.slots) != self.cuts:
            raise CardError(f"spring_lip places {len(self.slots)} slots for {self.cuts} cuts")

    # ---- layout -----------------------------------------------------------------------

    @staticmethod
    def _layout(pocket: Any, cuts: int) -> list[tuple[float, float, float, float]]:
        """Where the slots go, in the pocket's own frame: per slot its point on the thing's
        outline and the direction out of it. Four cuts go one to each corner (the point of
        the outline farthest out along that diagonal, the slot along the outline's normal
        there); another count is spread evenly along the outline."""
        import numpy as np

        from ..reference import _outline_stations, _signed_area

        frame = pocket._frame
        polygons = [p for p in (np.array(q) for q in frame.base.to_polygons())
                    if len(p) >= 3 and _signed_area(p) > 0]
        if cuts != DEFAULT_CUTS:
            points, normals = _outline_stations(polygons, cuts)
            return [(float(p[0]), float(p[1]), float(n[0]), float(n[1]))
                    for p, n in zip(points, normals, strict=True)]
        x0, y0, x1, y1 = frame.bounds
        centre = np.array([(x0 + x1) / 2, (y0 + y1) / 2])
        half = np.array([max((x1 - x0) / 2, 1e-9), max((y1 - y0) / 2, 1e-9)])
        slots = []
        for sx, sy in ((1, 1), (1, -1), (-1, -1), (-1, 1)):
            best = None
            for polygon in polygons:
                scaled = (polygon - centre) / half
                index = int(np.argmax(sx * scaled[:, 0] + sy * scaled[:, 1]))
                value = float(sx * scaled[index, 0] + sy * scaled[index, 1])
                if best is None or value > best[0]:
                    best = (value, polygon, index)
            _, polygon, index = best
            before, here, after = polygon[index - 1], polygon[index], polygon[(index + 1) % len(polygon)]
            normal = np.zeros(2)
            for a, b in ((before, here), (here, after)):
                edge = b - a
                length = float(np.linalg.norm(edge))
                if length > 1e-12:
                    normal += np.array([edge[1], -edge[0]]) / length
            normal /= max(float(np.linalg.norm(normal)), 1e-12)
            slots.append((float(here[0]), float(here[1]), float(normal[0]), float(normal[1])))
        return slots

    def _top(self, shape: Any, frame: Any) -> tuple[float, float]:
        """The part's highest and lowest point along the pocket's direction, in its frame."""
        import numpy as np

        from ..reference import _matrix_of

        rotation, translation = _matrix_of(frame)
        to_local = self.pocket._frame.rotation @ rotation.T
        box = shape.bounding_box()
        corners = np.array([[x, y, z] for x in (box.min.X, box.max.X)
                            for y in (box.min.Y, box.max.Y) for z in (box.min.Z, box.max.Z)])
        heights = ((corners - translation) @ to_local.T)[:, 2]
        return float(heights.max()), float(heights.min())

    def _cut(self, top: float) -> Any:
        """The slots in the pocket's own frame (its direction along +Z), from `top` down."""
        from build123d import Align, Box, Location, Pos

        from ..reference import HOLD_PROBE_MM

        inside, outside = HOLD_PROBE_MM, self.pocket.offset + self.wall + THROUGH_OVERSHOOT_MM
        height = self.cut_depth + THROUGH_OVERSHOOT_MM
        cut = None
        for u, v, du, dv in self.slots:
            slot = Pos((outside - inside) / 2, 0, top + THROUGH_OVERSHOOT_MM) * Box(
                inside + outside, self.cut_width, height,
                align=(Align.CENTER, Align.CENTER, Align.MAX))
            turned = Location((u, v, 0), (0, 0, 1), math.degrees(math.atan2(dv, du))) * slot
            cut = turned if cut is None else cut + turned
        return cut

    def _corners(self, top: float) -> Any:
        """What reaches inside the pocket's wall line in the four corner bands, from the
        thing's far end up past `top`, in the reference's frame: a lip there would sit on the
        curved wall, where the bend of the straight arms says nothing."""
        from build123d import Align, Box, Pos

        from ..reference import HOLD_CORNER_SHARE

        local = self.pocket._frame
        x0, y0, x1, y1 = local.bounds
        cx, cy, hx, hy = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
        far = local.z0 + (local.z1 - local.z0) * self.pocket.scale
        reach = max(hx, hy) + self.pocket.offset + self.wall + 10.0
        boxes = None
        for sx, sy in ((1, 1), (1, -1), (-1, -1), (-1, 1)):
            inner_x = HOLD_CORNER_SHARE * hx - CORNER_CLEAR_MARGIN_MM
            inner_y = HOLD_CORNER_SHARE * hy - CORNER_CLEAR_MARGIN_MM
            size = (reach - inner_x, reach - inner_y, top + THROUGH_OVERSHOOT_MM - far)
            corner = Pos(cx + sx * (inner_x + size[0] / 2), cy + sy * (inner_y + size[1] / 2),
                         far) * Box(*size, align=(Align.CENTER, Align.CENTER, Align.MIN))
            boxes = corner if boxes is None else boxes + corner
        room = self.pocket.room(top=0.0, sweep=top + THROUGH_OVERSHOOT_MM - far)
        return room & (local.to_reference * boxes)

    # ---- card interface ---------------------------------------------------------------

    def _solids_a(self) -> tuple[Any, Any]:
        return None, None

    def _solids_b(self) -> tuple[Any, Any]:
        return None, None

    def apply_a(self, part: Any, at: Any = None) -> Any:
        """Cut the slots into `part`, the part the pocket was cut from, where the pocket sits
        (`at`, if given, must be that place), and with four slots clear the corner bands of
        lip above the thing; returns the new part and records the cuts on the pocket, where
        the check reads them. Refused when the cut is deeper than the wall is high."""
        from build123d import Location

        if self.pocket.at is None:
            raise CardError("spring_lip cuts where the pocket sits: cut or place the pocket first")
        frame = self.pocket.at
        if at is not None and any(abs(a - b) > 1e-6 for a, b in zip(
                frame_to_json(as_location(at)), frame_to_json(frame), strict=True)):
            raise CardError("spring_lip goes where its pocket was cut; leave 'at' out")
        shape = as_shape(part)
        top, bottom = self._top(shape, frame)
        if self.cut_depth > top - bottom + 1e-9:
            raise CardError(f"spring_lip: cut_depth {self.cut_depth:g} mm is deeper than the "
                            f"wall is high ({top - bottom:.1f} mm)")
        cut = self.pocket._frame.to_reference * self._cut(top)
        if self.cuts == DEFAULT_CUTS:
            cut = cut + self._corners(top)
        cut = frame * cut
        result = self._apply("a", shape, Location(), None, cut)
        self.pocket.spring_lip = {
            "cuts": self.cuts, "cut_depth": self.cut_depth, "cut_width": self.cut_width,
            "wall": self.wall, "at": [tuple(slot) for slot in self.slots]}
        return result

    def _make_ports(self) -> dict:
        return {}

    def _hosts(self) -> tuple[Any, Any]:
        from build123d import Align, Box

        return Box(COUPON_LENGTH_MM, self.wall, self.cut_depth + 2.0,
                   align=(Align.CENTER, Align.CENTER, Align.MIN)), None

    def gauge_set(self) -> Gauge:
        """One coupon: a piece of the wall with one slot in its middle, cut from its top
        `cut_depth` deep. Nothing on it is measured to calibrate the printer."""
        from build123d import Align, Box, Pos

        host, _ = self._hosts()
        slot = Pos(0, 0, self.cut_depth + 2.0) * Box(
            self.cut_width, self.wall + 2 * THROUGH_OVERSHOOT_MM, self.cut_depth,
            align=(Align.CENTER, Align.CENTER, Align.MAX))
        return Gauge(self.kind, {"gauge_wall": host - slot}, [], [])

    def _gauge_card(self) -> Card:
        return self

    def _args(self) -> dict:
        return {"wall": self.wall, "cut_depth": self.cut_depth, "cuts": self.cuts,
                "cut_width": self.cut_width}
