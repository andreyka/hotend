"""The port_cutout feature card. Its use is documented on the class `PortCutout`."""

from __future__ import annotations

import math
from typing import Any

from ..fit import Clearance, FitError
from .base import Card, CardError, Port, as_location, as_shape
from .rules import finite, print_rules, round_down

# The fit classes an opening around a bought feature can have: the same as
# `Feature.opening` offers for a printed part around a rigid thing.
FITS = ("loose", "slide", "snug")
# The opening runs this much past the outside of the wall so that no skin is left. It is cut
# into air, not a clearance between printed faces.
THROUGH_OVERSHOOT_MM = 0.5
# The limits `Feature.opening` and `keep_out` take for their reach and inward lengths (mm).
MAX_WALL_MM = 1000.0
MAX_INWARD_MM = 100.0
# A flare is an angle from the face's normal (0: none). Where the opening starts to widen,
# the wall's material ends in a wedge of 90 degrees less the flare, and the engine's
# `min_wall` check counts two faces within 30 degrees of facing each other as the two sides
# of one wall (hotend_engine/checks/min_wall.py, OPPOSING_COS = -0.866): a flare of 60
# degrees or more leaves a knife edge that check fails, so the card stops below it.
MAX_FLARE_DEG = 60.0
# The coupon (`gauge_set`) has this many webs of wall around the opening (Hotend's choice).
COUPON_BORDER_WEBS = 2.0


class PortCutout(Card):
    """port_cutout: an opening in a wall in front of a bought device's port or button.

        phone = ctx.component("sample_phone")
        card = cards.port_cutout("sample_phone", "usb_c", wall=2.0, ctx=ctx)
        case = card.apply_a(case, at=Pos(0, 0, 0))     # `at`: where the phone's pocket is

    Frame: the component's (`read_docs` "bought components"); one half (`wall`), no apply_b.

    `component`, `feature`: a component's feature (`sample_phone`, `usb_c`). The opening is its
    outline grown by the `fit` clearance (`loose`, `slide`, `snug`), cut along the face's
    normal from `inward` mm inside to `wall` mm beyond (pocket gap plus wall); the maker's
    keep-out is cut as stated. `flare` (0 to under 60 degrees) widens it outside the face and
    needs material around it. Refused when it removes nothing or leaves a skin. `size`,
    `clearance` and `cut_extent` say what was cut. The feature counts as used:
    `reference_fit` checks its keep-out (place the device with a pocket) and its unverified
    numbers become questions.
    """

    kind = "port_cutout"
    half_a = "wall"
    half_b = None

    def __init__(self, component: str, feature: str, wall: float, *, ctx: Any,
                 fit: str = "loose", flare: float = 0.0, inward: float = 1.0,
                 name: str | None = None,
                 _shared: dict[str, Clearance] | None = None) -> None:
        from ..components import FACES, ComponentError, use_component

        finite("port_cutout", wall=wall, inward=inward)
        finite("port_cutout", unit="degrees", flare=flare)
        if not isinstance(component, str) or not isinstance(feature, str):
            raise CardError("port_cutout component and feature must be names (text)")
        if fit not in FITS:
            raise CardError(f"port_cutout fit must be one of {', '.join(FITS)}, got {fit!r}")
        if not 0 < wall <= MAX_WALL_MM:
            raise CardError(f"port_cutout wall must be more than 0 and at most "
                            f"{MAX_WALL_MM:g} mm, got {wall!r}")
        if not 0 <= inward <= MAX_INWARD_MM:
            raise CardError(f"port_cutout inward must be 0 to {MAX_INWARD_MM:g} mm, "
                            f"got {inward!r}")
        if not 0 <= flare < MAX_FLARE_DEG:
            raise CardError(f"port_cutout flare must be 0 or more and less than "
                            f"{MAX_FLARE_DEG:g} degrees (a steeper flare leaves a knife edge at "
                            f"the opening's rim), got {flare!r}")
        super().__init__(ctx, name, _declare=False)
        try:
            self.component = use_component(self.resolver, component)
            found = self.component.features.get(feature)
            shape = None if found is None else found.body or found.keep_outs[0]
            if found is not None and (found.kind == "area" or shape.kind == "cone"):
                raise CardError(
                    f"the feature '{feature}' ({found.kind}) has no outline to cut an "
                    "opening from; use its keep_out() instead"
                )
            # Marks the feature as used (refused above before that).
            self.feature = self.component.feature(feature)
        except ComponentError as exc:
            raise CardError(str(exc)) from None
        self.wall, self.fit, self.flare, self.inward = float(wall), fit, float(flare), float(inward)
        self._shape = shape
        axis = FACES[self.feature.face][0]
        across = [value for index, value in enumerate(self.feature.size) if index != axis]
        try:
            if _shared is not None:
                self.clearance = _shared["opening"]
            else:
                self.clearance = self.resolver.clearance(fit, max(max(across), 0.1),
                                                         printed_peg=False)
                self.component.clearances.append(self.clearance)
        except FitError as exc:
            raise CardError(str(exc)) from None
        proud = (self.feature._stands_out(shape) or 0.0) if shape is self.feature.body else 0.0
        self.length = proud + self.wall + THROUGH_OVERSHOOT_MM
        if self.length > MAX_WALL_MM:
            raise CardError(
                f"port_cutout wall {self.wall:g} mm reaches past the {MAX_WALL_MM:g} mm a "
                f"feature's cut may reach; use at most "
                f"{round_down(MAX_WALL_MM - proud - THROUGH_OVERSHOOT_MM):g} mm"
            )
        self.size = tuple(value + 2 * self.clearance.gap for value in across)
        self.widening = self.length * math.tan(math.radians(self.flare))
        self.min_web = print_rules(self.resolver)["web"]

    def _outline(self) -> list:
        from ..components import _grow

        outline = self.feature._outline(self._shape)
        return _grow(outline, self.clearance.gap) if abs(self.clearance.gap) > 1e-12 else [outline]

    def _place(self) -> Any:
        from ..components import _face_location

        return _face_location(self.feature.face, tuple(d.value for d in self._shape.center))

    def _flare_outline(self) -> Any:
        """The outline a flare widens from: the convex hull of the grown outline and of the
        maker's keep-out outlines on the face. Widening that one outline, the flared walls
        never cross a keep-out's straight walls inside the part, where two cuts crossing at a
        slant would leave a knife edge of material."""
        import numpy as np

        from ..components import FACES, _hull_polygon
        from ..reference import tidy_polygon

        axis, sign = FACES[self.feature.face]
        base = [d.value for d in self._shape.center]
        points = [tuple(point) for polygon in self._outline() for point in polygon]
        for shape in self.feature.keep_outs:
            if shape.kind == "cone":
                continue
            moved = [d.value - b for d, b in zip(shape.center, base, strict=True)]
            dx, dy = moved[(axis + 1) % 3], sign * moved[(axis + 2) % 3]
            points += [(x + dx, y + dy) for x, y in self.feature._outline(shape)]
        return tidy_polygon(np.array(_hull_polygon(points)))

    def _cut(self) -> Any:
        from ..components import ComponentError, _flared
        from ..reference import _prism

        try:
            if self.flare > 0:
                opening = _flared([self._flare_outline()], self.inward, self.length,
                                  math.tan(math.radians(self.flare)))
            else:
                opening = _prism(self._outline(), -self.inward, self.length)
            cut = self._place() * opening
            if self.feature.keep_outs:
                cut = cut + self.feature._keep_out(self.length, self.inward)
        except ComponentError as exc:
            hint = "use a smaller flare" if self.flare > 0 else "use a smaller wall"
            raise CardError(f"the opening for '{self.feature.id}' could not be drawn "
                            f"({exc}); {hint}") from None
        return cut

    def apply_a(self, part: Any, at: Any = None) -> Any:
        """Cut the opening into `part` with the component's frame at `at`; returns the new
        part. Refused when the cut removes nothing (the part is not in front of the feature)
        or does not go through (material right behind the cut's outer end)."""
        from ..reference import _prism

        shape, frame = as_shape(part), as_location(at)
        cut = frame * self._cut()
        # What the cut removes, as the cut less what of it lies outside the part (taken this
        # way round because a part made from a mesh, a pocket's shell, intersects to faces).
        solids = _inside(cut, shape).solids()
        if sum(float(solid.volume) for solid in solids) <= 1e-6:
            raise CardError(
                f"{self.name} removes nothing: the part has no material in front of "
                f"'{self.feature.id}' within {self.wall:g} mm of it; check 'at' and `wall`"
            )
        beyond = frame * self._place() * _prism(self._outline(), self.length, self.length + 0.5)
        if sum(float(s.volume) for s in _inside(beyond, shape).solids()) > 1e-6:
            raise CardError(
                f"{self.name} does not go through: the part is thicker than {self.wall:g} mm in "
                f"front of '{self.feature.id}'; give `wall` as the distance from the face to "
                "the part's outside"
            )
        low = [min(float(tuple(s.bounding_box().min)[i]) for s in solids) for i in range(3)]
        high = [max(float(tuple(s.bounding_box().max)[i]) for s in solids) for i in range(3)]
        self.cut_extent = tuple(h - lo for lo, h in zip(low, high, strict=True))
        return self._apply("a", shape, frame, None, self._cut())

    def _solids_a(self) -> tuple[Any, Any]:
        return None, self._cut()

    def _solids_b(self) -> tuple[Any, Any]:
        return None, None

    def _make_ports(self) -> dict[str, Port]:
        from ..components import FACES

        place = self._place()
        axis, sign = FACES[self.feature.face]
        arrives = tuple(-float(sign) if index == axis else 0.0 for index in range(3))
        return {
            "wall": Port("wall", place, arrives, place.inverse() * self._cut(),
                         f"the opening for {self.component.id}'s {self.feature.id}; keep it "
                         f"free for {self.wall:g} mm beyond the face"),
        }

    def _hosts(self) -> tuple[Any, Any]:
        """A slab `wall` thick in front of the feature's face, larger than the cut by two
        webs all round."""
        from build123d import Align, Box, Pos

        place = self._place()
        box = (place.inverse() * self._cut()).bounding_box()
        border = COUPON_BORDER_WEBS * self.min_web
        start = self.length - THROUGH_OVERSHOOT_MM - self.wall
        slab = Pos((box.min.X + box.max.X) / 2, (box.min.Y + box.max.Y) / 2, start) * Box(
            box.size.X + 2 * border, box.size.Y + 2 * border, self.wall,
            align=(Align.CENTER, Align.CENTER, Align.MIN))
        return place * slab, None

    def _coupon_turn(self) -> Any:
        # The coupon lies flat: the outside of the wall up.
        return self._place().inverse()

    def _gauge_card(self) -> Card:
        return PortCutout(self.component.id, self.feature.id, self.wall, ctx=self.resolver,
                          fit=self.fit, flare=self.flare, inward=self.inward, name=self.name,
                          _shared={"opening": self.clearance})

    def _args(self) -> dict:
        return {"component": self.component.id, "feature": self.feature.id, "wall": self.wall,
                "fit": self.fit, "flare": self.flare, "inward": self.inward}


def _inside(tool: Any, shape: Any) -> Any:
    """The part of `tool` that lies inside `shape`: the tool less what lies outside."""
    return tool - (tool - shape)
