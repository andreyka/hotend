"""The product contract: the checkable promise a model is built against.

A contract (docs/PROTOCOL.md section 4.1) names the printed parts and lists requirements.
Every requirement carries a provenance tag that says where its numbers came from:

- `measured`: the user measured the real object.
- `standard`: taken from a standard or a datasheet (a screw size, a bought insert).
- `calibrated`: resolved from this printer's measured calibration.
- `guessed`: nobody measured it; the model's author picked it.
- `style`: a matter of taste that no fit depends on.

Guarantees:
- Validation is strict: unknown keys, repeated ids, a part that is not in `parts`, or a fit
  between a part and itself are rejected, so a contract that validates is internally whole.
- `open_questions` lists every requirement that rests on a guessed number, either because the
  requirement itself is tagged `guessed` or because it names a model parameter that is, and
  then every guessed model parameter that no requirement lists (`param_<name>`). Those are
  optional checks. They keep uncertainty visible without requiring a reply.

This module is data and validation only. The engine's `contract` check
(`hotend_engine.checks.contract`) measures the requirements on the built solids.

Other declarations of a model script are validated here as well, because they name
the same parts: `ASSEMBLY` (named mates and optional assembled-pose checks),
`MOTION` (sampled paths of moving parts, checked by `hotend_engine.checks.motion`),
`PRINT` (the orientation a part prefers on the bed, read by the engine's print preparation)
and `TEST_PIECES` (regions of a part to print alone first, to try an opening that rests on a
guess; the engine cuts them at build, `hotend_engine.region_pieces`). `USE`, what the product
is for and what it needs, is validated here too (`parse_use`); the engine shows it
(`hotend_engine.use_brief`) and checks none of its needs yet.
"""

from __future__ import annotations

import re
import typing
import unicodedata
from functools import cached_property
from typing import Annotated, Any, Literal

from pydantic import ConfigDict, Field, StrictFloat, model_validator

from . import PROTOCOL_VERSION
from ._schema import Name, _Strict
from ._schema import Vector as _MotionVector
from .calibration import Provenance
from .fit import FitClass
from .mechanism import Mechanism

PROVENANCES = ("measured", "standard", "calibrated", "guessed", "style")
# The cards that make a fit between two parts (vent_grid and port_cutout shape one part).
CARD_NAMES = ("snap_lid", "peg_hole", "screw_boss", "snap_hook", "standoff")

Size3 = tuple[
    Annotated[float, Field(gt=0)], Annotated[float, Field(gt=0)], Annotated[float, Field(gt=0)]
]


class _Requirement(_Strict):
    id: Name
    provenance: Provenance
    # Model parameters (PARAMS names) this requirement's numbers come from, if any.
    params: tuple[Name, ...] = ()
    note: str = Field(default="", max_length=400)

    def parts_named(self) -> tuple[str, ...]:
        return ()

    def subject(self) -> str:
        """What the requirement is about, for a question to the user."""
        return self.id.replace("_", " ")


class CavityMin(_Requirement):
    """The part has a free inner space at least this large (x, y, z in mm)."""

    kind: Literal["cavity_min"]
    part: Name
    size: Size3

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        x, y, z = self.size
        return f"the space inside '{self.part}' of at least {x:g} x {y:g} x {z:g} mm"


class CylinderMin(_Requirement):
    """Use `cylinder_min` for a round disc or mug base, `cavity_min` for a block.
    The cylinder enters from above along -Z. Set `center` to [x, y, z] on the
    supporting floor in model coordinates. Walls must surround the disc up to
    `depth`. Check the open part on its own. Keep measured sizes in CONTRACT,
    add printer clearance to the modelled pocket, and update `center` if the
    floor moves. A pass proves nominal room only. Example for a round coaster
    with a measured 68 mm cup base and 2 mm of required rim depth (mm).

        from build123d import Align, Cylinder, Pos

        PARAMS = {"cup_d": {"default": 68, "provenance": "measured", "unit": "mm"}}
        CONTRACT = {"name": "Coaster", "parts": ["tray"], "requirements": [
            {"id": "seat", "kind": "cylinder_min", "part": "tray",
             "center": [0, 0, 2], "diameter": 68, "depth": 2,
             "provenance": "measured", "params": ["cup_d"]}]}
        USE = {"kind": "other", "purpose": "protects the desk", "characteristics": [
            {"id": "room", "what": "The cup sits inside the rim", "feature": "rim",
             "part": "tray", "proof": {"requirement": "seat"}}]}

        def build(p, ctx):
            up = (Align.CENTER, Align.CENTER, Align.MIN)
            gap = ctx.fit.clearance("loose", p.cup_d, printed_peg=False).hole_delta
            r = p.cup_d / 2 + gap
            tray = Cylinder(r + 3, 4, align=up)
            return {"tray": tray - Pos(0, 0, 2) * Cylinder(r, 3, align=up)}
    """

    kind: Literal["cylinder_min"]
    part: Name
    center: tuple[float, float, float]
    diameter: float = Field(gt=0)
    depth: float = Field(gt=0)

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return (f"the round pocket in '{self.part}' at least {self.diameter:g} mm across "
                f"and {self.depth:g} mm deep")


class ThroughBore(_Requirement):
    """Use `through_bore` for one straight round through hole. Give the midpoint
    of the required straight wall as `center` [x, y, z] in assembled coordinates,
    `axis` x, y or z (default z), finished `diameter` and straight `length` in mm.
    Keep countersinks outside that length. Require a clear path through the
    entire named part and at least `min_wall` of material around the straight
    section (default 0.1 mm). Diameter error ±`tolerance` and radial centre
    offset `position_tolerance` each default to 0.01 mm in CAD. Use one per hole.

        from build123d import Box, Cylinder, Pos

        PARAMS = {"x": {"default": 8, "provenance": "measured"}}
        CONTRACT = {"name": "Mount", "parts": ["plate"], "requirements": [
            {"id": "bolt", "kind": "through_bore", "part": "plate", "axis": "z",
             "center": [8, 0, 0], "diameter": 4.5, "length": 6, "min_wall": 2,
             "provenance": "measured", "params": ["x"]}]}
        USE = {"kind": "other", "purpose": "locates a bolt", "characteristics": [
            {"id": "mount", "what": "The shank passes through the plate",
             "feature": "bore", "part": "plate", "proof": {"requirement": "bolt"}}]}

        def build(p, ctx):
            plate = Box(36, 24, 6) - Pos(p.x, 0, 0) * Cylinder(2.25, 8)
            return {"plate": plate}
    """

    kind: Literal["through_bore"]
    part: Name
    center: tuple[StrictFloat, StrictFloat, StrictFloat]
    axis: Literal["x", "y", "z"] = "z"
    diameter: float = Field(ge=0.001, strict=True)
    length: float = Field(ge=0.001, strict=True)
    tolerance: float = Field(default=0.01, ge=0, strict=True)
    position_tolerance: float = Field(default=0.01, ge=0, strict=True)
    min_wall: float = Field(default=0.1, ge=0.001, strict=True)

    @model_validator(mode="after")
    def _target_inside_bore(self) -> ThroughBore:
        if self.diameter - self.tolerance <= 2 * self.position_tolerance:
            raise ValueError("the nominal centre must remain inside the smallest allowed bore")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return (f"the position and diameter of the {self.diameter:g} mm through hole "
                f"in '{self.part}'")


class KeepoutBox(_Requirement):
    """Check the exact location of a rectangular keep-out against a named part.

    Use keepout_box for a device feature, connector plug, button travel, or a
    straight insertion path. Coordinates are in the model's assembled frame,
    centre of the box, sides along X, Y, Z in millimetres. The box must overlap
    the part's bounding box and must contain no part material. For insertion,
    extend the box along the whole approach. Check each obstructing part.

        {"id": "port_path", "kind": "keepout_box", "part": "housing",
         "center": [0, -24, 9], "size": [12, 18, 7],
         "provenance": "measured", "params": ["port_w", "port_z"]}

    Pair with the complete device's cavity_min or reference_fit. An empty
    passage alone proves neither support nor retention. Mark an unknown offset
    guessed, and do not claim fit until the maker or a source locates it.
    """

    kind: Literal["keepout_box"]
    part: Name
    center: tuple[float, float, float]
    size: Size3

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return f"the position and free space for '{self.id}' in '{self.part}'"


class OuterMax(_Requirement):
    """The part is no larger than this outside (x, y, z in mm)."""

    kind: Literal["outer_max"]
    part: Name
    size: Size3

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        x, y, z = self.size
        return f"the outside of '{self.part}' of at most {x:g} x {y:g} x {z:g} mm"


class WallMin(_Requirement):
    """No wall of the part is thinner than `value` mm."""

    kind: Literal["wall_min"]
    part: Name
    value: float = Field(gt=0)

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return f"the wall of '{self.part}' of at least {self.value:g} mm"


class Dimension(_Requirement):
    """A part's overall extent in the specified world axis, in millimetres.

    Set axis to x, y or z for an independent measurement on the finished solid.
    A name without an axis is a target only. Use a bore or cavity check for internal features.
    """

    kind: Literal["dimension"]
    axis: Literal["x", "y", "z"] | None = None
    part: Name
    name: str = Field(min_length=1, max_length=80)
    value: float
    tolerance: float = Field(default=0.1, gt=0)

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return f"{self.name} of '{self.part}' ({self.value:g} mm)"


class Position(_Requirement):
    """Check a signed coordinate of the finished part in the assembled model frame.

    Set kind to `position`, axis to x, y or z and bound to min or max. The lowest
    or highest coordinate on the whole named part must equal value within tolerance
    (default 0.1 mm). Zero and negative coordinates are valid. Use `dimension` for
    the total extent. Neither check locates a feature inside the part.
    """

    kind: Literal["position"]
    part: Name
    axis: Literal["x", "y", "z"]
    bound: Literal["min", "max"]
    value: StrictFloat
    tolerance: StrictFloat = Field(default=0.1, gt=0)

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    @property
    def coordinate_label(self) -> str:
        side = "minimum" if self.bound == "min" else "maximum"
        return f"{side} {self.axis.upper()} coordinate"

    def subject(self) -> str:
        return f"the {self.coordinate_label} of '{self.part}' ({self.value:g} mm)"


Datum = Literal["min", "center", "max"]


class Offset(_Requirement):
    """Signed displacement between two part envelopes on one world axis in mm.

    Use between [a,b] and bounds [max,min] for b.min - a.max, or [center,center]
    for pitch between envelope midpoints. These are projections of entire solids.
    Check local contacts, bore axes, access and collisions separately.
    """

    kind: Literal["offset"]
    between: tuple[Name, Name]
    axis: Literal["x", "y", "z"]
    bounds: tuple[Datum, Datum]
    value: StrictFloat
    tolerance: StrictFloat = Field(default=0.1, gt=0)

    @model_validator(mode="after")
    def _distinct(self) -> Offset:
        if self.between[0] == self.between[1]:
            raise ValueError("offset requires two different parts")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return self.between

    @property
    def coordinate_label(self) -> str:
        a, b = self.between
        start, end = self.bounds
        return f"{self.axis.upper()} offset {b}.{end} - {a}.{start}"

    def subject(self) -> str:
        return f"the {self.coordinate_label} ({self.value:g} mm)"


class Fit(_Requirement):
    """Two parts mate through a feature card with a named fit class."""

    kind: Literal["fit"]
    card: Literal["snap_lid", "peg_hole", "screw_boss", "snap_hook", "standoff"]
    between: tuple[Name, Name]
    fit_class: FitClass

    @model_validator(mode="after")
    def _two_parts(self) -> Fit:
        if self.between[0] == self.between[1]:
            raise ValueError("a fit is between two different parts")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return self.between

    def subject(self) -> str:
        return (
            f"the {self.fit_class.replace('_', ' ')} fit ({self.card.replace('_', ' ')}) "
            f"between '{self.between[0]}' and '{self.between[1]}'"
        )


class ReferenceFit(_Requirement):
    """A real thing (a reference object of the request, or the body of a bought component)
    fits the room a printed part keeps for it: every pocket made for it is proven by the
    `reference_fit` check. `fit_class`, when given, is the class those pockets must have. A
    `hold` fit lists the sizes of its lip in `params`: a print report that says it is too
    loose or too tight reopens them."""

    kind: Literal["reference_fit"]
    reference: Name
    fit_class: Literal["cradle", "stretch", "loose", "slide", "snug", "hold"] | None = None

    @model_validator(mode="after")
    def _lip_listed(self) -> ReferenceFit:
        if self.fit_class == "hold" and not self.params:
            raise ValueError("a hold fit lists the size of its lip in params")
        return self

    def subject(self) -> str:
        fit = f" with a {self.fit_class} fit" if self.fit_class else ""
        return f"the room for '{self.reference}'{fit}"


class Standoff(_Requirement):
    """Contract requirement `standoff` (not the feature card of the same name).

    A printed part stands at least `value` mm beyond a real thing on one side, so the
    thing's face there (a screen, a lens) stays off a flat surface the part lies on.

    `reference` is a reference object of the request or a bought component the model made
    a pocket for; `side` is a direction in the reference's own frame (`+z` is the front of
    a phone). The thing is taken where it ends up when it is pushed towards that side as
    far as the parts let it go, not where it was drawn. `feature` names a feature of a
    component that stands proud on that side (the camera lens): the stand-off is then
    measured from that feature's face. `at_most` bounds it from above as well (the
    thickness of a case's back). `region` limits the measurement to a rectangle across
    the side, given as two corners in the reference's frame (the two coordinates other
    than the side's axis, in axis order): the part must cover it everywhere, and its
    thinnest and thickest place there must both lie within the limits."""

    kind: Literal["standoff"]
    part: Name
    reference: Name
    side: Literal["+x", "-x", "+y", "-y", "+z", "-z"]
    value: float = Field(ge=0)
    at_most: float | None = Field(default=None, gt=0)
    feature: Name | None = None
    region: tuple[tuple[float, float], tuple[float, float]] | None = None

    @model_validator(mode="before")
    @classmethod
    def _not_the_card(cls, raw: Any) -> Any:
        if isinstance(raw, dict) and "card" in raw:
            raise ValueError(
                "kind 'standoff' is the requirement that a part stands beyond a real thing; "
                "for the standoff feature card write kind 'fit' with card 'standoff'")
        return raw

    @model_validator(mode="after")
    def _a_range(self) -> Standoff:
        if self.at_most is not None and self.at_most < self.value:
            raise ValueError("at_most is smaller than value")
        if self.region is not None and not all(
                high - low >= 1.0 for low, high in zip(*self.region, strict=True)):
            raise ValueError("region needs two corners at least 1 mm apart, the lower first")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        thing = f"the {self.feature.replace('_', ' ')} of '{self.reference}'" if self.feature \
            else f"'{self.reference}'"
        upper = f" and at most {self.at_most:g} mm" if self.at_most is not None else ""
        return (f"the stand-off of '{self.part}' beyond {thing} on its {self.side} side "
                f"(at least {self.value:g} mm{upper})")


# The places of use a heat limit names (`hotend_fit.materials.PLACES`; a test holds the two
# together).
HeatPlace = Literal["indoors", "sunny_window", "outdoors_shade", "outdoors_sun", "car_cabin",
                    "car_dashboard", "dishwasher", "steam"]


class HeatLimit(_Requirement):
    """Keeps its shape where it is used: the material's heat limit against the hottest the
    place of use gets. `place_from` is `said` when the request names where it is used, else
    `assumed`: an assumed place is a guess the assistant says to the maker. Names no part
    and no size. A card's characteristic takes_heat is proven by it:

        {"id": "heat", "kind": "heat_limit", "place": "indoors", "place_from": "assumed",
         "provenance": "guessed"}

    Places: indoors, sunny_window, outdoors_shade, outdoors_sun, car_cabin, car_dashboard,
    dishwasher, steam."""

    kind: Literal["heat_limit"]
    place: HeatPlace
    place_from: Literal["said", "assumed"]

    def subject(self) -> str:
        return f"the heat where it is used ({self.place.replace('_', ' ')})"


class Stability(_Requirement):
    """The stand stays up with the thing on it: the combined centre of mass of the parts and
    of the thing where its reference fit placed it, against the footprint the parts stand
    on. `reference` is the thing a pocket placed (a request reference or a component);
    `mass` names the PARAMS entry in grams (`unit: "g"`, listed in `params` too), else a
    component's stated mass counts; `parts` are the stand's parts (default: all). Worked out
    at a sparse and a solid print: met at both, on a guess at one, NOT met at neither (a
    warning). A tap is checked against a flat thing whose face leans: it pushes into the
    face, backwards on a steep stand and on a low one. Without a placed thing, a weight or a
    density: cannot check.

        {"id": "stable", "kind": "stability", "reference": "phone", "mass": "phone_g",
         "params": ["phone_g"], "provenance": "measured"}"""

    kind: Literal["stability"]
    reference: Name
    mass: Name | None = None
    parts: tuple[Name, ...] = ()

    @model_validator(mode="after")
    def _mass_listed(self) -> Stability:
        if self.mass is not None and self.mass not in self.params:
            raise ValueError("list the mass parameter in params too")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return self.parts

    def subject(self) -> str:
        return f"the stand staying up with '{self.reference}' on it"


class _RadialFit(_Requirement):
    axis: Literal["x", "y", "z"] = "z"
    length: StrictFloat = Field(gt=0, le=100_000)
    min_gap: StrictFloat = Field(default=0, ge=0)
    max_gap: StrictFloat = Field(gt=0, le=100_000)

    @model_validator(mode="after")
    def _gap_range(self) -> _RadialFit:
        if self.max_gap < self.min_gap:
            raise ValueError("max_gap cannot be less than min_gap")
        return self


class DShaft(_RadialFit):
    """Use d_shaft for a D-shaped drive socket. Give the center of its working
    length, the shaft's full diameter and flat (axis-to-flat distance), all in mm.
    The outward flat normal at flat_angle_deg=0 is +X (+Y for an X axis).
    Positive angles follow the right-hand rule about the positive axis.
    min_gap and max_gap bound the offset of the sampled wall from the nominal
    arc and flat. max_play_deg limits centered free rotation to either side.
    Exclude chamfers. The seated fit is separate from straight entry into this
    host from either end, which is reported when measurable. Check clearance
    past other parts separately. This tests rigid geometry, without predicting torque.

        {"id":"drive","kind":"d_shaft","part":"gear","center":[0,0,4],
         "axis":"z","diameter":4,"flat":1.5,"length":8,"min_gap":0.02,
         "max_gap":0.15,"max_play_deg":10,"provenance":"guessed"}
    """

    kind: Literal["d_shaft"]
    part: Name
    center: _MotionVector
    diameter: StrictFloat = Field(gt=0, le=100_000)
    flat: StrictFloat = Field(gt=0)
    flat_angle_deg: StrictFloat = Field(default=0, ge=-360, le=360)
    max_play_deg: StrictFloat = Field(ge=0, lt=180)

    @model_validator(mode="after")
    def _chord(self) -> DShaft:
        if self.flat >= self.diameter / 2:
            raise ValueError("flat must be smaller than the shaft radius")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return (self.part,)

    def subject(self) -> str:
        return f"the D-shaft clearance and rotational play of '{self.part}'"


class ThreadPair(_RadialFit):
    """Use thread_pair to sample mating screw motion. Give the male and female
    parts in that order. centers are corresponding working-span midpoints on
    their parallel axes in model coordinates. Exclude runouts and chamfers.
    length covers at least one pitch. Travel per turn is pitch times starts.
    phase_deg rotates the male about the positive axis before travel.
    min_gap and max_gap bound the tightest sampled radial gap per pose in mm.
    This checks geometry, without predicting friction, load or printed fit.

        {"id":"mate","kind":"thread_pair","between":["bolt","nut"],
         "centers":[[-14,0,4],[14,0,4]],"length":6,"pitch":1.35,"starts":2,
         "hand":"right","min_gap":0.05,"max_gap":0.25,"provenance":"guessed"}
    """

    kind: Literal["thread_pair"]
    between: tuple[Name, Name]
    centers: tuple[_MotionVector, _MotionVector]
    pitch: StrictFloat = Field(gt=0, le=100_000)
    starts: int = Field(default=1, strict=True, ge=1, le=8)
    hand: Literal["right", "left"] = "right"
    phase_deg: StrictFloat = Field(default=0, ge=-360, le=360)

    @model_validator(mode="after")
    def _mating_span(self) -> ThreadPair:
        if self.between[0] == self.between[1]:
            raise ValueError("thread_pair needs distinct male and female parts")
        if self.length < self.pitch:
            raise ValueError("length must span at least one pitch")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return self.between

    def subject(self) -> str:
        return f"the screw travel and clearance between '{self.between[0]}' and '{self.between[1]}'"


# Closed inclusive intervals, in millimetres. Bound the whole measured range,
# not the nearest gap alone. Negative recess (flush offset) is meaningful.
_ProfileBound = Annotated[StrictFloat, Field(ge=-100_000, le=100_000)]
_ProfileRange = tuple[_ProfileBound, _ProfileBound]


class ProfileLimits(_Strict):
    """Optional assembled measurements. Each interval is [minimum, maximum] in mm."""

    radial_gap: _ProfileRange | None = None
    side_gap: _ProfileRange | None = None
    engagement: _ProfileRange | None = None
    axial_play: _ProfileRange | None = None
    shoulder_overlap: _ProfileRange | None = None
    floor: _ProfileRange | None = None
    seat_depth: _ProfileRange | None = None
    flush: _ProfileRange | None = None

    def intervals(self):
        return {k: bounds for k, bounds in self if bounds is not None}

    @model_validator(mode="after")
    def _limits(self) -> ProfileLimits:
        if not self.intervals():
            raise ValueError("specify at least one profile interval")
        for name, (low, high) in self.intervals().items():
            if low > high or (name != "flush" and low < 0):
                raise ValueError(f"invalid {name} interval")
        return self


class FunctionalInterface(_Requirement):
    """Exercise two actual solids, first moving relative to second. Choose drive
    for shape-based coupling (not glue or external hardware), free_rotation for
    a journal, slide for signed translation, retention for a rigid stop on that
    translation, or seat for a specific planar gap. No load or flex prediction.

        {"id":"drive","kind":"interface","between":["shaft","knob"],
         "behavior":"drive","axis":"z","max_play_deg":5,"provenance":"guessed"}

    The rotation center is inferred from two matching cylindrical surfaces
    unless origin is supplied. Set min_engagement_mm for minimum axial overlap
    of a drive or free-rotation journal. This requires one unambiguous span
    of continuous cylindrical walls. Use travel_mm for signed slide or retention,
    seat_at on the fixed face and gap_mm for seat. Use one slide per direction.
    Use min_gap_mm and max_gap_mm for optional bounds on the nearest clearance
    during slide and free_rotation. On a slide add a perpendicular side_axis
    and max_side_play_mm to test lateral restraint in both directions. Optionally
    set min_side_play_mm. Retention tests an obstruction in the
    indicated direction only. Use params to identify bounded style inputs.
    For simple stock add profile_limits with inclusive [min, max] mm intervals.
    Use radial_gap on coaxial journals or pockets, side_gap on each opposed
    pair of straight guide or socket walls, engagement for assembled overlap,
    axial_play and shoulder_overlap for a retaining shoulder in the travel
    direction, floor, seat_depth and flush (positive proud) for blind seats.
    Example: "profile_limits":{"side_gap":[0.15,0.3],"engagement":[8,15]}.
    Inspect with measure kind joint_profile on moving, fixed and axis. Omit
    unavailable targets. Keep estimates guessed. Unsupported profiles remain
    unverified. No pressure, deformation, friction or torque is predicted.

    Probe a linked style slider with plan_design, sizes_only=false and goal
    nearest before a local repair. Keep the original requirement and recheck.
    Use solve_frames for placement in a Hotend model. For a restricted export
    see portable assembly. Distinguish friction and external hardware from
    geometric drive. State all assumptions.
    """

    kind: Literal["interface"]
    between: tuple[Name, Name]
    behavior: Literal["drive", "free_rotation", "slide", "retention", "seat"]
    axis: Literal["x", "y", "z"] = "z"
    origin: _MotionVector | None = None
    max_play_deg: StrictFloat | None = Field(default=None, gt=0, le=90)
    # Preserve the exact declaration and digest of earlier interface targets.
    profile_limits: ProfileLimits | None = Field(default=None, exclude_if=lambda v: v is None)
    min_engagement_mm: StrictFloat | None = Field(
        default=None, gt=0, le=100_000, exclude_if=lambda v: v is None,
    )
    travel_mm: StrictFloat | None = Field(default=None, ge=-100_000, le=100_000)
    min_gap_mm: StrictFloat = Field(default=0, ge=0, le=100_000)
    max_gap_mm: StrictFloat | None = Field(default=None, ge=0, le=100_000)
    side_axis: Literal["x", "y", "z"] | None = None
    min_side_play_mm: StrictFloat = Field(default=0, ge=0, le=100_000)
    max_side_play_mm: StrictFloat | None = Field(default=None, gt=0, le=100_000)
    seat_at: _MotionVector | None = None
    gap_mm: StrictFloat | None = Field(default=None, ge=0, le=100_000)
    tolerance_mm: StrictFloat = Field(default=0.01, gt=0, le=1)

    @model_validator(mode="after")
    def _scope(self) -> FunctionalInterface:
        if self.profile_limits is not None:
            given = self.profile_limits.intervals().keys()
            if {"radial_gap", "side_gap"} <= given:
                raise ValueError("choose radial or side gap for one profile")
            if given & {"axial_play", "shoulder_overlap"} and self.behavior != "retention":
                raise ValueError("axial play and shoulder overlap require retention")
            if given & {"floor", "seat_depth", "flush"} and self.behavior != "seat":
                raise ValueError("floor, seat depth and flush require a seat")
        if self.between[0] == self.between[1]:
            raise ValueError("an interface needs two distinct parts")
        for key, kinds in (("max_play_deg", ("drive",)), ("travel_mm", ("slide", "retention")),
                           ("seat_at", ("seat",)), ("gap_mm", ("seat",))):
            if (getattr(self, key) is not None) != (self.behavior in kinds):
                raise ValueError(f"use {key} only and always with {' or '.join(kinds)}")
        if self.max_gap_mm is not None and self.min_gap_mm > self.max_gap_mm:
            raise ValueError("minimum clearance exceeds maximum")
        if self.behavior not in ("slide", "free_rotation") and (
                self.min_gap_mm or self.max_gap_mm is not None):
            raise ValueError("clearance bounds need slide or free_rotation")
        if self.side_axis is not None or self.min_side_play_mm or self.max_side_play_mm is not None:
            if self.behavior != "slide" or self.side_axis is None or self.side_axis == self.axis:
                raise ValueError("side play needs a slide and a perpendicular side_axis")
            if self.max_side_play_mm is None or self.max_side_play_mm < self.min_side_play_mm:
                raise ValueError("set max_side_play_mm at or above the minimum")
        if self.travel_mm == 0:
            raise ValueError("travel_mm cannot be zero")
        if self.min_engagement_mm is not None and self.behavior not in ("drive", "free_rotation"):
            raise ValueError("min_engagement_mm requires a rotating journal")
        if self.origin is not None and self.behavior not in ("drive", "free_rotation"):
            raise ValueError("only a rotating pair uses origin")
        if self.behavior != "seat" and self.tolerance_mm != 0.01:
            raise ValueError("only a seat uses tolerance_mm")
        return self

    def parts_named(self) -> tuple[str, ...]:
        return self.between

    def subject(self) -> str:
        return f"{self.behavior} between '{self.between[0]}' and '{self.between[1]}'"


Requirement = Annotated[
    CavityMin | CylinderMin | ThroughBore | KeepoutBox | OuterMax | WallMin | Dimension | Position | Offset
    | Fit | ReferenceFit | Standoff | HeatLimit | Stability | DShaft | ThreadPair | FunctionalInterface,
    Field(discriminator="kind")
]


class Contract(_Strict):
    protocol: Literal[0] = PROTOCOL_VERSION
    name: str = Field(min_length=1, max_length=120)
    parts: tuple[Name, ...] = Field(min_length=1, max_length=64)
    requirements: tuple[Requirement, ...] = Field(default=(), max_length=256)

    @model_validator(mode="after")
    def _consistent(self) -> Contract:
        if len(set(self.parts)) != len(self.parts):
            raise ValueError("a part is listed twice")
        if sum(r.kind == "interface" for r in self.requirements) > 6:
            raise ValueError("use at most six functional interfaces per model")
        seen: set[str] = set()
        for requirement in self.requirements:
            if requirement.id in seen:
                raise ValueError(f"requirement id {requirement.id!r} is used twice")
            seen.add(requirement.id)
            for part in requirement.parts_named():
                if part not in self.parts:
                    raise ValueError(
                        f"requirement {requirement.id!r} names part {part!r}, which is not in "
                        f"parts ({', '.join(self.parts)})"
                    )
        return self


class Question(_Strict):
    """An assumption to disclose, with an optional way to refine it."""

    requirement: str
    text: str
    guessed_params: tuple[str, ...] = ()


def parse_contract(raw: Any) -> Contract:
    """Validate a CONTRACT value from a model script. Raises pydantic.ValidationError."""
    return Contract.model_validate(raw)


# MOTION uses world coordinates, read from source before model code runs.
class Rotation(_Strict):
    """Right-handed rotation about a line in the initial assembly frame."""

    origin: _MotionVector
    axis: _MotionVector
    degrees: StrictFloat = Field(ge=-360, le=360)

    @model_validator(mode="after")
    def _rotation(self) -> Rotation:
        if sum(v * v for v in self.axis) < 1e-12:
            raise ValueError("rotation needs a nonzero axis")
        if abs(self.degrees) < 1e-6:
            raise ValueError("rotation needs a nonzero angle")
        return self


class RigidMove(_Strict):
    part: Name
    translate: _MotionVector = (0.0, 0.0, 0.0)
    rotate: Rotation | None = None

    @model_validator(mode="after")
    def _moves(self) -> RigidMove:
        if not self.rotate and max(map(abs, self.translate)) < 1e-6:
            raise ValueError("a move needs a translation or rotation")
        return self


class TravelPath(_Strict):
    model_config = ConfigDict(serialize_by_alias=True)
    id: Name
    steps: int = Field(default=16, strict=True, ge=2, le=64, multiple_of=2)
    explicit_moves: tuple[RigidMove, ...] = Field(
        alias="moves", default=(), min_length=1, max_length=8, exclude_if=lambda v: not v)
    mechanism: Mechanism | None = None

    @cached_property
    def moves(self) -> tuple[RigidMove, ...]:
        if self.mechanism is None:
            return self.explicit_moves
        return tuple(RigidMove.model_validate(m) for m in self.mechanism.resolve(self.steps))

    @model_validator(mode="after")
    def _path(self) -> TravelPath:
        if bool(self.explicit_moves) == bool(self.mechanism):
            raise ValueError("give a path either moves or a mechanism")
        if len({move.part for move in self.moves}) != len(self.moves):
            raise ValueError("only one move per part in a path")
        if any(m.rotate and abs(m.rotate.degrees) > 45 * self.steps for m in self.moves):
            raise ValueError("use enough steps to rotate at most 45 degrees per step")
        return self


class Motion(_Strict):
    """Declare rigid motion with MOTION = {"paths": [{"id": "slide", "steps": 16,
    "moves": [{"part": "tray", "translate": [0, 40, 0]}]}]}. For a hinge use
    "rotate": {"origin": [0, 0, 5], "axis": [1, 0, 0], "degrees": 90}.
    Each path starts from build's nominal assembly. All moves share one fraction
    of travel, rotating before translating in world mm. Check moving parts
    against one another and every fixed part. Use 2 to 64 even steps.

    For translations the worker checks the full travel of axis-aligned
    rectangular solids and can prove other shapes stay apart when their
    conservative bounds separate. Read data.continuous for each path.
    Rotations and unresolved pairs are sampled only. Choose closely spaced
    samples near thin obstacles. Contact is allowed. More than 0.001 mm³ of
    overlap fails. Test physical fit separately.
    Search read_docs for "motion gate" for a complete sampled rotation,
    or "joint motion" for derived gear travel and sampled clearance limits.
    """

    paths: tuple[TravelPath, ...] = Field(min_length=1, max_length=4)

    @model_validator(mode="after")
    def _unique(self) -> Motion:
        if len({path.id for path in self.paths}) != len(self.paths):
            raise ValueError("motion path ids must be unique")
        removed = set()
        for path in self.paths:
            if path.mechanism and path.mechanism.removal:
                if path.mechanism.removal != len(removed) + 1 or path.moves[0].part in removed:
                    raise ValueError("number removals in path order from 1, once per part")
                removed.add(path.moves[0].part)
        return self

    def parts_named(self) -> tuple[str, ...]:
        named = [m.part for path in self.paths for m in path.moves]
        for path in self.paths:
            if path.mechanism:
                named.extend(part for gap in path.mechanism.interfaces for part in gap.parts)
        return tuple(dict.fromkeys(named))


def parse_motion(raw: Any) -> Motion:
    """Validate the literal MOTION declaration of a model."""
    return Motion.model_validate(raw)


class Mate(_Strict):
    """One entry of ASSEMBLY: the part mates with `mate`, written `<part>` or
    `<part>.<feature>` (the feature is a free label such as `rim`)."""

    mate: str = Field(pattern=r"^[a-z][a-z0-9_]{0,31}(\.[a-z][a-z0-9_]{0,31})?$")
    note: str = Field(default="", max_length=400)

    # Optional checks in assembly coordinates. A label alone is documentation.
    gap_mm: Annotated[StrictFloat, Field(ge=0, le=100_000)] | None = None
    seat_at: _MotionVector | None = None
    pin_at: _MotionVector | None = None
    radial_gap_mm: Annotated[StrictFloat, Field(ge=0, le=100_000)] | None = None
    min_engagement_mm: Annotated[StrictFloat, Field(gt=0, le=100_000)] | None = None
    tolerance_mm: Annotated[StrictFloat, Field(gt=0, le=1)] = 0.01

    @model_validator(mode="after")
    def _targets(self) -> Mate:
        if self.seat_at is not None and self.gap_mm is None:
            raise ValueError("seat_at needs gap_mm (zero for contact)")
        if self.radial_gap_mm is not None and self.pin_at is None:
            raise ValueError("radial_gap_mm needs pin_at inside the engaged span")
        if self.min_engagement_mm is not None and self.pin_at is None:
            raise ValueError("min_engagement_mm needs pin_at inside the engaged span")
        if "tolerance_mm" in self.model_fields_set and self.gap_mm is None and self.pin_at is None:
            raise ValueError("tolerance_mm needs gap_mm or pin_at")
        return self

    @property
    def part(self) -> str:
        return self.mate.split(".", 1)[0]


class Assembly(_Strict):
    """ASSEMBLY of a model script: part name -> what it mates with."""

    mates: dict[Name, Mate] = Field(max_length=64)

    @model_validator(mode="after")
    def _not_with_itself(self) -> Assembly:
        for name, entry in self.mates.items():
            if entry.part == name:
                raise ValueError(f"part {name!r} cannot mate with itself")
        return self

    def parts_named(self) -> tuple[str, ...]:
        named = list(self.mates)
        named += [entry.part for entry in self.mates.values() if entry.part not in named]
        return tuple(named)


def parse_assembly(raw: Any) -> Assembly:
    """Validate an ASSEMBLY value (`{"lid": {"mate": "box.rim"}}`). Raises
    pydantic.ValidationError; the error locations start with `mates`."""
    return Assembly.model_validate({"mates": raw})


AXES = {"+x": (1.0, 0.0, 0.0), "-x": (-1.0, 0.0, 0.0), "+y": (0.0, 1.0, 0.0),
        "-y": (0.0, -1.0, 0.0), "+z": (0.0, 0.0, 1.0), "-z": (0.0, 0.0, -1.0)}


class PrintHint(_Strict):
    """One entry of PRINT: `up` is the direction of the part, as modelled, that should point
    up on the bed: an axis name (`+z` is as modelled, `-z` is upside down) or a vector."""

    up: Literal["+x", "-x", "+y", "-y", "+z", "-z"] | tuple[float, float, float]
    note: str = Field(default="", max_length=400)

    @model_validator(mode="after")
    def _a_direction(self) -> PrintHint:
        if sum(c * c for c in self.vector) < 1e-12:
            raise ValueError("up must not be the zero vector")
        return self

    @property
    def vector(self) -> tuple[float, float, float]:
        """`up` as a vector (not normalised)."""
        return AXES[self.up] if isinstance(self.up, str) else self.up


class PrintHints(_Strict):
    """PRINT of a model script: part name -> how it prefers to be printed."""

    parts: dict[Name, PrintHint] = Field(max_length=64)


def parse_print(raw: Any) -> PrintHints:
    """Validate a PRINT value (`{"lid": {"up": "-z"}}`). Raises pydantic.ValidationError;
    the error locations start with `parts`."""
    return PrintHints.model_validate({"parts": raw})


# TEST_PIECES (docs/PROTOCOL.md section 4.1). The margin is a design choice: room for a clean
# edge round an opening, so that the piece shows the whole opening and some wall around it.
MAX_TEST_PIECES = 4
DEFAULT_TEST_PIECE_MARGIN_MM = 5.0
MAX_TEST_PIECE_LABEL = 60
_AROUND = r"^[a-z][a-z0-9_]{0,31}\.[a-z][a-z0-9_]{0,31}$"
Size = Annotated[float, Field(ge=1, le=300)]


def _plain_line(text: str) -> bool:
    """True for text of one line with nothing that changes how it is laid out: no control,
    format, separator or private character, and no white space but the plain space."""
    return all(c == " " or not (c.isspace() or unicodedata.category(c)[0] in "CZ")
               for c in text)


class PieceBox(_Strict):
    """A box in the part's model frame: its centre and its size along x, y and z, mm."""

    center: tuple[float, float, float]
    size: tuple[Size, Size, Size]


class RegionPiece(_Strict):
    """One entry of TEST_PIECES: the region of `part` to print alone, either `around` a
    feature of a bought device the build used (`<component>.<feature>`) or a `box`."""

    part: Name
    around: Annotated[str, Field(pattern=_AROUND)] | None = None
    box: PieceBox | None = None
    margin: Annotated[float, Field(ge=2, le=30)] = DEFAULT_TEST_PIECE_MARGIN_MM
    tests: tuple[Name, ...] | None = Field(default=None, min_length=1, max_length=16)
    label: str = Field(default="", max_length=MAX_TEST_PIECE_LABEL)

    @model_validator(mode="after")
    def _one_region(self) -> RegionPiece:
        if (self.around is None) == (self.box is None):
            raise ValueError("give exactly one of around or box")
        if self.box is not None and self.tests is None:
            raise ValueError("a box needs tests: the sizes or requirements it tries")
        if not _plain_line(self.label):
            raise ValueError("label must be plain text on one line")
        return self


class RegionPieces(_Strict):
    """TEST_PIECES of a model script: region name -> the piece."""

    pieces: dict[Name, RegionPiece] = Field(max_length=MAX_TEST_PIECES)

    @model_validator(mode="after")
    def _short_names(self) -> RegionPieces:
        for name, piece in self.pieces.items():
            if len(piece.part) + 1 + len(name) > 32:
                raise ValueError(f"the piece {piece.part}_{name} has a name longer than 32 "
                                 "characters; use a shorter region name")
        return self


def parse_test_pieces(raw: Any) -> RegionPieces:
    """Validate a TEST_PIECES value (`{"camera": {"part": "case", "around": ...}}`). Raises
    pydantic.ValidationError; the error locations start with `pieces`."""
    return RegionPieces.model_validate({"pieces": raw})


# USE (docs/PROTOCOL.md section 4.1, "What a product is for"): what the product is for and what
# it needs, as data the script declares. It is the output of untrusted script code, so it is
# held like TEST_PIECES: closed lists, bounded counts and sizes, one plain line per text.
UseKind = Literal["case", "holder", "stand", "clip", "enclosure", "bracket", "articulated",
                  "other"]
UseNeed = Literal["grips", "removable", "moves", "carries", "heat"]
UseWay = Literal["stretch", "spring_cuts", "split_frame", "none"]
# The families of `hotend_fit.materials` (`_FACTS`); a test holds the two together.
UseFamily = Literal["PLA", "PETG", "ABS", "ASA", "TPU"]
USE_KINDS: tuple[str, ...] = typing.get_args(UseKind)
USE_NEEDS: tuple[str, ...] = typing.get_args(UseNeed)
USE_WAYS: tuple[str, ...] = typing.get_args(UseWay)
USE_FAMILIES: tuple[str, ...] = typing.get_args(UseFamily)
# A text is shown cut at MAX_USE_TEXT characters; what a script may write is bounded too, far
# above that, so a long line is cut rather than refused.
MAX_USE_TEXT = 120
MAX_USE_TEXT_IN = 2000
MAX_USE_NEEDS = 5
MAX_USE_SOURCES = 8
UseText = Annotated[str, Field(min_length=1, max_length=MAX_USE_TEXT_IN)]
NoteId = Annotated[str, Field(pattern=r"^r[0-9]{1,6}$")]


def clip_use_text(text: str) -> tuple[str, bool]:
    """A text of USE as it is shown: at most MAX_USE_TEXT characters, a longer one cut to
    three fewer and marked with "...". Returns (the text, whether it was cut)."""
    if len(text) <= MAX_USE_TEXT:
        return text, False
    return text[:MAX_USE_TEXT - 3] + "...", True


class UseMaterial(_Strict):
    """How the part holds in one material family, and why: `way` and one plain line."""

    way: UseWay
    why: UseText

    @model_validator(mode="after")
    def _plain(self) -> UseMaterial:
        if not _plain_line(self.why):
            raise ValueError("why must be plain text on one line")
        return self


# The use contract (docs/PROTOCOL.md section 4.1, "The use contract"): what the part must do,
# each tied to a proof, and the known ways such a part fails, each answered.
MAX_USE_CHARACTERISTICS = 12
MAX_USE_CAVEATS = 12
# The aspects of a requirement a proof may name, by requirement kind: one answer of the
# requirement's rows each (hotend_engine.use_brief reads them). Without an aspect a proof
# reads the requirement's own `met`. A fit's aspect is the joint it is: it counts only when
# the fit's card makes that joint (FIT_JOINTS); a fit is always between two printed parts.
USE_ASPECTS: dict[str, tuple[str, ...]] = {
    "reference_fit": ("hold", "way_out", "insertion", "keep_outs", "room"),
    "fit": ("lid", "mount", "seat", "hinge"),
}
UseAspect = Literal["hold", "way_out", "insertion", "keep_outs", "room", "lid", "mount", "seat",
                    "hinge"]
# The feature cards that make each joint a fit's aspect names.
FIT_JOINTS: dict[str, tuple[str, ...]] = {
    "lid": ("snap_lid", "screw_boss", "snap_hook", "standoff"),
    "mount": ("standoff", "screw_boss"),
    "seat": ("peg_hole", "snap_hook"),
    "hinge": ("peg_hole",),
}


def _plain(value: str | None, what: str) -> None:
    if value is not None and not _plain_line(value):
        raise ValueError(f"{what} must be plain text on one line")


class UseProof(_Strict):
    """How a characteristic is proven: exactly one of a CONTRACT requirement (optionally one
    `aspect` of it), a TEST_PIECES piece, a PARAMS size the maker settles by measuring, or
    `cannot_check` with the reason, shown to the maker."""

    requirement: Name | None = None
    aspect: UseAspect | None = None
    test_piece: Name | None = None
    measure: Name | None = None
    cannot_check: UseText | None = None

    @model_validator(mode="after")
    def _one(self) -> UseProof:
        given = [key for key in ("requirement", "test_piece", "measure", "cannot_check")
                 if getattr(self, key) is not None]
        if len(given) != 1:
            raise ValueError("a proof is exactly one of requirement, test_piece, measure or "
                             "cannot_check")
        if self.aspect is not None and self.requirement is None:
            raise ValueError("an aspect goes only with a requirement")
        _plain(self.cannot_check, "cannot_check")
        return self

    @property
    def kind(self) -> str:
        return next(key for key in ("requirement", "test_piece", "measure", "cannot_check")
                    if getattr(self, key) is not None)


class UseCharacteristic(_Strict):
    """One thing the part must do: `what` (one plain line), `feature` (what in the model
    delivers it), optionally the `part` it is in, and its `proof`."""

    id: Name
    what: UseText
    feature: UseText
    part: Name | None = None
    proof: UseProof

    @model_validator(mode="after")
    def _plain_texts(self) -> UseCharacteristic:
        _plain(self.what, "what")
        _plain(self.feature, "feature")
        return self


class UseCaveat(_Strict):
    """A known way such a part fails: `what`, and exactly one of `handled_by` (a
    characteristic of this USE) or `accepted` (one plain line why it does not matter here)."""

    id: Name
    what: UseText
    handled_by: Name | None = None
    accepted: UseText | None = None

    @model_validator(mode="after")
    def _one(self) -> UseCaveat:
        if (self.handled_by is None) == (self.accepted is None):
            raise ValueError("a caveat is answered by exactly one of handled_by or accepted")
        _plain(self.what, "what")
        _plain(self.accepted, "accepted")
        return self


class UseBrief(_Strict):
    """USE of a model script: the kind of product, its purpose in the maker's words, the
    thing it fits around, per material family how it holds, and either the use contract
    (`characteristics` and `caveats`) or, in scripts written before it, `needs`."""

    kind: UseKind
    purpose: UseText | None = None
    holds: Name | None = None
    needs: tuple[UseNeed, ...] = Field(default=(), max_length=MAX_USE_NEEDS)
    characteristics: tuple[UseCharacteristic, ...] = Field(
        default=(), max_length=MAX_USE_CHARACTERISTICS)
    caveats: tuple[UseCaveat, ...] = Field(default=(), max_length=MAX_USE_CAVEATS)
    material: dict[UseFamily, UseMaterial] = Field(default_factory=dict)
    sources: tuple[NoteId, ...] = Field(default=(), max_length=MAX_USE_SOURCES)

    @model_validator(mode="after")
    def _whole(self) -> UseBrief:
        if len(set(self.needs)) != len(self.needs):
            raise ValueError("a need is listed twice")
        if len(set(self.sources)) != len(self.sources):
            raise ValueError("a source is listed twice")
        if self.purpose is not None and not _plain_line(self.purpose):
            raise ValueError("purpose must be plain text on one line")
        ids = [c.id for c in self.characteristics]
        if len(set(ids)) != len(ids):
            raise ValueError("a characteristic id is listed twice")
        caveats = [c.id for c in self.caveats]
        if len(set(caveats)) != len(caveats):
            raise ValueError("a caveat id is listed twice")
        return self

    @property
    def is_contract(self) -> bool:
        """True for a USE written as the use contract (characteristics or caveats)."""
        return bool(self.characteristics or self.caveats)


def parse_use(raw: Any) -> UseBrief:
    """Validate a USE value (`{"kind": "case", "needs": ["grips"]}`). Raises
    pydantic.ValidationError."""
    return UseBrief.model_validate(raw)


def describe_errors(exc: Any, limit: int = 4) -> str:
    """A pydantic ValidationError as one sentence that names each bad field."""
    # ASSEMBLY, PRINT and TEST_PIECES are written as bare dicts and validated inside a wrapper field
    # that the script never typed; it is not part of the field's name.
    wrapper = {"Assembly": "mates", "PrintHints": "parts", "RegionPieces": "pieces"}.get(getattr(exc, "title", ""))
    problems: dict[str, list[str]] = {}
    for error in exc.errors():
        steps = list(error["loc"])
        if steps and steps[0] == wrapper and len(steps) > 1:
            steps = steps[1:]
        # A step such as `tuple[float, float, float]` names an alternative of a union, not
        # a field: the alternatives of one field are joined under the field's name.
        where = ".".join(str(step) for step in steps if "[" not in str(step))
        problems.setdefault(where or "value", []).append(error["msg"])
    shown = [f"{where}: {' / '.join(messages)}"
             for where, messages in list(problems.items())[:limit]]
    more = len(problems) - limit
    return "; ".join(shown) + (f" (and {more} more)" if more > 0 else "")


def guess_words(name: str, spec: dict, value: Any = None) -> str:
    """A guessed parameter as the person reads it: its label, its value and its unit
    ("Camera width 60 mm", "Tilt 15°"). A count or a ratio has no unit word; "deg" is only
    the stored unit's name."""
    number = spec.get("default") if value is None else value
    unit = spec.get("unit", "mm")
    shown = f"{number:g}" if isinstance(number, (int, float)) else str(number)
    words = f"{spec.get('label', name)} {shown}"
    if unit == "deg":
        return f"{words}\N{DEGREE SIGN}"
    return f"{words} {unit}" if unit in ("mm", "g") else words


def unlisted_questions(contract: Contract | None, param_specs: dict[str, dict] | None,
                       params: dict[str, Any] | None = None) -> list[Question]:
    """One question per guessed parameter that no requirement of the contract lists, in the
    order of PARAMS: its id is `param_<name>`, its text names the label, the value the
    version was built with (`params`, else the default) and the unit, and says what to do.
    A guess that no requirement names is still a guess the part rests on."""
    listed = {name for requirement in (contract.requirements if contract else ())
              for name in requirement.params}
    values = params or {}
    return [
        Question(requirement=f"param_{name}",
                 text=(f"{guess_words(name, spec, values.get(name))} is Hotend's guess. "
                       "Use this estimate or adjust it in Sizes."),
                 guessed_params=(name,))
        for name, spec in (param_specs or {}).items()
        if spec.get("provenance") == "guessed" and name not in listed
    ]


def open_questions(contract: Contract, param_specs: dict[str, dict] | None = None,
                   params: dict[str, Any] | None = None, *,
                   unlisted: bool = True) -> list[Question]:
    """Optional checks: every requirement resting on a guessed number, in the
    contract's order, then (with `unlisted`) every guessed parameter no requirement lists
    (`unlisted_questions`).

    `param_specs` is the model's PARAMS (name -> spec with `provenance`); a requirement that
    names a guessed parameter is a question even when its own tag is not `guessed`. A
    requirement naming a parameter the model does not define is reported too, because its
    number cannot be traced. A requirement's `note` says what to measure: it ends the
    question as "Note: <note>", the assistant's own words after Hotend's sentence.
    """
    specs = param_specs or {}
    questions = []
    for requirement in contract.requirements:
        if isinstance(requirement, HeatLimit | Stability):
            continue  # their guesses are said in their own row, never asked as a size
        guessed = tuple(
            name for name in requirement.params
            if specs.get(name, {}).get("provenance") == "guessed"
        )
        unknown = tuple(name for name in requirement.params if param_specs is not None
                        and name not in specs)
        if requirement.provenance != "guessed" and not guessed and not unknown:
            continue
        if isinstance(requirement, Fit):
            text = (
                f"Nobody has measured {requirement.subject()} on this printer yet. An optional fit gauge can test how tight it feels."
            )
        elif isinstance(requirement, ReferenceFit):
            text = (
                f"Nobody has tried {requirement.subject()} with the real thing yet. An optional ring gauge can test the fit."
            )
        elif guessed or unknown:
            labels = ", ".join(
                str(specs.get(name, {}).get("label", name)) for name in guessed + unknown
            )
            text = (
                f"{_capital(requirement.subject())} depends on a value that was guessed "
                f"({labels}). You can use this estimate or refine it."
            )
        else:
            text = f"{_capital(requirement.subject())} was guessed. You can use this estimate or refine it."
        if requirement.note.strip():
            text = f"{text} Note: {requirement.note.strip()}"
        questions.append(
            Question(requirement=requirement.id, text=text, guessed_params=guessed + unknown)
        )
    if unlisted and param_specs is not None:
        questions += unlisted_questions(contract, param_specs, params)
    return questions


def _capital(text: str) -> str:
    return re.sub(r"^[a-z]", lambda m: m.group(0).upper(), text)
