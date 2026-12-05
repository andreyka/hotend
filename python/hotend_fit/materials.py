"""Material facts the fits and checks need: is it flexible, how it prints, where it prints.

A request names a material by `id` and `family` (`{"id": "tpu-95a", "family": "TPU"}`).
`material_facts(material)` answers with what Hotend knows about that family. The numbers
are general practice collected from the sources named on each entry, not measurements of
the user's filament, so every entry is tagged `guessed`; a fit that depends on them is
proven only by its gauge.

Flexible materials (TPU). A flexible part can be stretched over the thing it holds, so it is
the only kind of material the `stretch` fit class accepts (a rigid shell asked to stretch is
a failure of the `reference_fit` check: it cracks or never goes on). On a printer with a
Bowden second nozzle (the Bambu Lab X2D) flexible filament prints only on the main,
direct-drive nozzle; print preparation fails a flexible part given to another nozzle.
"""

from __future__ import annotations

import re
from dataclasses import asdict, dataclass
from typing import Any

_SHORE = re.compile(r"(\d{2})\s*a\b", re.IGNORECASE)


@dataclass(frozen=True)
class MaterialFacts:
    """What Hotend assumes about a material family. Lengths in mm, angles in degrees."""

    family: str
    flexible: bool
    # Shore hardness when the material's id names one (`tpu-95a` -> "95A").
    shore: str | None
    # Steepest overhang from vertical that prints without support.
    max_overhang_deg: float
    # Walls a part of this material is usually given: (thinnest that holds its shape,
    # thickest that is still worth it).
    wall_mm: tuple[float, float]
    # How far a rim of this material may be stretched to put the part on, as a fraction of
    # its width. None for a rigid material: it is not stretched at all.
    stretch_strain: float | None
    # `direct_drive`: only a direct-drive nozzle feeds it (the X2D's main nozzle).
    nozzle: str
    guidance: tuple[str, ...]
    sources: tuple[str, ...]
    provenance: str = "guessed"

    def to_json(self) -> dict:
        return asdict(self)


_RIGID_SOURCE = "https://www.hubs.com/knowledge-base/how-design-parts-fdm-3d-printing/"
_FACTS: dict[str, MaterialFacts] = {
    "PLA": MaterialFacts(
        "PLA", False, None, 45.0, (0.8, 2.4), None, "any",
        ("Stiff and brittle: cracks at snap points and thin tabs that are bent repeatedly.",),
        (_RIGID_SOURCE, "https://3dstarter.com/en/howto/phone-case-diy"),
    ),
    "PETG": MaterialFacts(
        "PETG", False, None, 45.0, (0.8, 2.4), None, "any",
        (("Tougher than PLA but still rigid: a shell needs room to go on (one designer's "
         "figure: 0.20 mm per side around a phone)."),),
        (_RIGID_SOURCE, "https://raw.githubusercontent.com/peterdsharpe/phone-case/main/README.md"),
    ),
    "ABS": MaterialFacts("ABS", False, None, 45.0, (0.8, 2.4), None, "any", (), (_RIGID_SOURCE,)),
    "ASA": MaterialFacts("ASA", False, None, 45.0, (0.8, 2.4), None, "any", (), (_RIGID_SOURCE,)),
    # TPU. Walls: 1.5 to 2.5 mm in a phone case (Qidi), 1.4 mm by a designer with printed
    # results (the phone-case source below); "a 2 mm wall in 95A TPU is floppy" (uavmodel).
    # Overhang: no TPU-specific source was found, so the general FDM 45 degrees stands.
    # Stretch: lips of 1.0 to 1.4 mm per side on phones about 75 mm wide (3 to 4 % of the
    # width) are printed practice in those sources; twice that is assumed to be the most a
    # rim is asked to stretch until the gauge says otherwise. Nozzle and feeding: Bambu
    # Lab's TPU guide (95A to 80A print, may buckle in the AMS, 0.4 mm nozzle, dry at 65 to
    # 75 C for 8 h, sticks strongly to the plate) and the X2D facts in
    # docs/IMPLEMENTATION_BRIEF.md section 7 (TPU only on the main nozzle; unverified on a
    # real printer).
    "TPU": MaterialFacts(
        "TPU", True, None, 45.0, (1.2, 2.5), 0.08, "direct_drive",
        (
            ("Prints only on a direct-drive nozzle (the main nozzle of the X2D) and from "
            "outside the AMS; 0.4 mm nozzle; dry the spool first."),
            ("Design a fit around a rigid thing as a `stretch` fit and print its gauge "
            "first: published practice ranges from 0.1 to 0.3 mm of drawn clearance per "
            "side, and no source ties the number to the Shore hardness."),
            ("Print slowly with few objects per plate; TPU strings across openings and "
            "bonds strongly to the plate."),
            "Softer than 80A is not recommended on this class of printer.",
        ),
        (
            "https://wiki.bambulab.com/en/knowledge-sharing/tpu-printing-guide",
            "https://qidi3d.com/blogs/print-lab/tpu-phone-cases",
            "https://raw.githubusercontent.com/peterdsharpe/phone-case/main/README.md",
            ("https://blog.uavmodel.com/tpu-3d-printing-guide-flexible-filament-settings-"
            "extruder-mods-and-fpv-part-design-2026/"),
        ),
    ),
}
# What is assumed of a family this table does not know: rigid, general FDM practice.
_UNKNOWN = MaterialFacts("", False, None, 45.0, (0.8, 2.4), None, "any", (), (_RIGID_SOURCE,))
FLEXIBLE_FAMILIES = tuple(name for name, facts in _FACTS.items() if facts.flexible)

# SNAP_STRAIN_SOURCE. The largest bending strain a printed snap (a snap rail, the arm of a
# snap hook) may see while it is pushed home, as a fraction, by family. These are the numbers
# the snap_lid card has used since it was written: general practice for a snap printed with
# its layers along the bending part, guessed. No source was found for a permissible snap
# strain of printed PLA or PETG, and none at all for the other families of this table, so
# those have no entry. Both snap cards read the figure through `snap_strain` and refuse a
# filled filament (`is_filled`); for any other material without a figure snap_hook refuses
# (print in PLA or PETG, join with screw_boss, or draw the joint by hand) and snap_lid takes
# the lowest entry and says so. The figures are for the plain families only: a filled
# filament (carbon or glass fibre) is stiffer and breaks sooner, so it gets none.
SNAP_STRAIN: dict[str, float] = {"PLA": 0.02, "PETG": 0.04}
SNAP_STRAIN_PROVENANCE = "guessed"
# HOLD_SOURCE. A `hold` fit's lip must still reach past the thing by this much (mm) when the
# thing sits as far over as the loosest printed gap lets it, by kind of family: guessed;
# adjusted from print reports. A flexible lip gives way under a pull, so it needs more.
HOLD_MARGIN_MM: dict[str, float] = {"flexible": 0.8, "stiff": 0.3}
HOLD_MARGIN_PROVENANCE = "guessed"
# A corner band of the rim holds when at least this share of its stations reaches that far:
# guessed, so that a single nub does not count.
HOLD_MIN_SHARE = 0.25
HOLD_MIN_SHARE_PROVENANCE = "guessed"
# A side of the rim holds when at least HOLD_SIDE_SHARE of its straight length reaches that far
# and no stretch of it that does not is longer than HOLD_SIDE_GAP of that length: both guessed.
# Half, so a lip along the middle third of a side does not pass for a lip along the side; 40 %,
# so one button or port cut through the lip leaves the side holding and a run of them does not.
HOLD_SIDE_SHARE = 0.5
HOLD_SIDE_GAP = 0.4
HOLD_SIDE_PROVENANCE = "guessed"


# HEAT_SOURCE. The temperature (degrees C) up to which a printed part of each family keeps
# its shape under its own weight and a light load, by family: guessed, each with its reason.
# Hotend keeps no datasheet of a filament, so none is a published figure (`source` None); a
# figure read from a datasheet would carry its source. Equal to a place's peak counts as met.
@dataclass(frozen=True)
class HeatLimit:
    """A family's heat limit in degrees C, guessed with its reason (HEAT_SOURCE). A CONTRACT
    requirement compares it with the place of use: hotend_fit.contract.HeatLimit."""

    limit_c: float
    why: str
    source: str | None = None
    provenance: str = "guessed"


HEAT_LIMITS: dict[str, HeatLimit] = {
    "PLA": HeatLimit(50, "PLA softens near its glass transition, about 55 to 60 C; 50 C "
                         "leaves room for a light load"),
    "PETG": HeatLimit(70, "PETG softens near its glass transition, about 80 C; 70 C leaves "
                          "room for a light load"),
    "ABS": HeatLimit(90, "ABS softens near its glass transition, about 100 C; 90 C leaves "
                         "room for a light load"),
    "ASA": HeatLimit(90, "ASA softens near its glass transition, about 100 C; 90 C leaves "
                         "room for a light load"),
}
# Families with no number, and why: the row cannot be checked.
HEAT_NO_LIMIT: dict[str, str] = {
    "TPU": ("TPU is soft at room temperature already, so no single temperature says when a "
            "TPU part stops keeping its shape"),
}
HEAT_FILLED = "Hotend has no heat figure for a filled filament"
HEAT_UNKNOWN = "Hotend has no heat figure for this material"


# The hottest a part gets at each place of use (degrees C), guessed, each with its reason.
@dataclass(frozen=True)
class Place:
    words: str
    peak_c: float
    why: str
    provenance: str = "guessed"


PLACES: dict[str, Place] = {
    "indoors": Place("indoors", 30, "a living room in summer seldom passes 30 C"),
    "sunny_window": Place("behind a sunny window", 55,
                          "a dark part in direct sun behind glass passes 50 C"),
    "outdoors_shade": Place("outdoors in the shade", 40, "summer shade in a warm climate"),
    "outdoors_sun": Place("outdoors in the sun", 60, "a dark part in summer sun"),
    "car_cabin": Place("in a car", 70, "the cabin of a closed car in summer sun"),
    "car_dashboard": Place("on a car dashboard", 90,
                           "a dashboard under the windscreen in summer sun"),
    "dishwasher": Place("in a dishwasher", 75,
                        "the hot cycle and drying of a dishwasher, about 60 to 75 C"),
    "steam": Place("in steam or boiling water", 100, "water boils at 100 C"),
}


# STAND_SOURCE. The numbers of the stability check (hotend_engine.stability), all guesses
# with their reason. The print's fill is not known when the model is built, so the stand's
# weight is worked out at both ends.
STAND_FILLS = (0.2, 1.0)
STAND_FILLS_WHY = ("the fill is not known when the model is built: a sparse print weighs "
                   "about a fifth of solid, a solid one all of it")
TIP_MIN_DEG = 15.0
TIP_MIN_WHY = "a nudge of the desk, a hand or a cable leans a stand this far, and it should come back"
TAP_FORCE_N = 1.0
TAP_FORCE_WHY = "a firm tap on a touch screen is about 1 N"
TAP_FACTOR = 1.5
TAP_FACTOR_WHY = "the weight must outweigh a tap with room to spare"
LEAN_MIN_DEG = 5.0
LEAN_MIN_WHY = ("a face this close to upright gives no telling which way is in, and one this "
                "close to flat is not pushed sideways by a tap")
FACE_SHARE = 0.5
FACE_WHY = ("a phone, tablet or book is far thinner than it is wide; a thing at least half as "
            "thick as it is wide has no face a finger presses on")
STAND_PROVENANCE = "guessed"


def heat_limit(material: Any = None, family: str = "") -> HeatLimit | str:
    """The heat limit of a request's material (HEAT_SOURCE), or why there is none: TPU, a
    filled filament, a family the table does not know."""
    facts = material_facts(material, family)
    if is_filled(material, family):
        return HEAT_FILLED
    if facts.family in HEAT_NO_LIMIT:
        return HEAT_NO_LIMIT[facts.family]
    return HEAT_LIMITS.get(facts.family, HEAT_UNKNOWN)


def hold_margin(flexible: bool) -> float:
    """How far a `hold` lip must reach past the loosest gap (mm), guessed (HOLD_SOURCE)."""
    return HOLD_MARGIN_MM["flexible" if flexible else "stiff"]
# Fill codes: a word of the stated family or of the id, with any percentage after it
# (PLA-CF, PA6-GF, pla-cf, petg-gf30), makes a filament filled whatever the other field says.
FILL_CODES = ("cf", "gf")
# Filler words: they count only in the id of a material without a stated family, since with
# a family they are as often a colour ("PLA carbon black", "glass blue").
FILL_WORDS = ("carbon", "glass")
# Design choice: the grades an id may add to a family's name and still be that plain
# family, read from its id alone (a finish, a flow or the slicer's brand-neutral preset, not
# a filler): `pla-basic`, `petg-hf`, `pla-generic`.
PLAIN_GRADES = ("basic", "generic", "matte", "hf")


def _field(material: Any, name: str) -> str:
    value = material.get(name) if isinstance(material, dict) else getattr(material, name, None)
    return value.strip() if isinstance(value, str) else ""


def material_facts(material: Any = None, family: str = "") -> MaterialFacts:
    """The facts for a request's material: a dict or object with `id` and `family`, or a
    family name. A material whose family is not given is recognised by its id (`tpu-95a`,
    `pla-basic`). An unknown material is taken to be rigid."""
    identifier = _field(material, "id") if material is not None else ""
    family = (family or (_field(material, "family") if material is not None else "")).upper()
    if isinstance(material, str):
        identifier = material
    if family not in _FACTS:
        family = next((name for name in _FACTS if identifier.upper().startswith(name)), family)
    facts = _FACTS.get(family)
    if facts is None:
        return _unknown(family)
    shore = _SHORE.search(identifier)
    if facts.flexible and shore:
        return MaterialFacts(**{**asdict(facts), "shore": f"{shore.group(1)}A"})
    return facts


def _unknown(family: str) -> MaterialFacts:
    return MaterialFacts(**{**asdict(_UNKNOWN), "family": family})


def snap_strain(material: Any = None, family: str = "") -> float | None:
    """The largest bending strain a printed snap of this material may see when it is pushed
    home (a fraction: 0.02 is 2 %), or None when Hotend has no number for it. The numbers
    are guessed (SNAP_STRAIN_SOURCE in this module).

    A stated family is looked up as it is (`PETG-CF` is not `PETG`). A material without a
    family gets a figure from its id only when the id is a family's name or a family and a
    plain grade (`pla`, `pla-basic`, `petg-hf`, PLAIN_GRADES); any other id (`pla-cf10`,
    `pla-wood`, `pla_aero`) gets none. A filled filament (`is_filled`) gets none."""
    identifier, stated = _identity(material, family)
    if is_filled(material, family):
        return None
    if stated:
        return SNAP_STRAIN.get(stated)
    words = _id_words(identifier)
    if len(words) == 1 or (len(words) == 2 and words[1] in PLAIN_GRADES):
        return SNAP_STRAIN.get(words[0].upper())
    return None


def material_label(material: Any = None, family: str = "", strain: float | None = None) -> str:
    """How a card names the material in a sentence: the stated family; else the family
    `snap_strain` recognised from the id (`strain` given); else the id itself, called a
    filled or unrecognised filament, never a family guessed from its prefix. A filament the
    id alone makes filled is named by its id, with the family stated (`'pla-cf' (stated as
    PLA)`), and so is one without a family (`'petg-gf30'`): the cards say it is filled."""
    identifier, stated = _identity(material, family)
    if stated and identifier and _has_fill_code(identifier) and not _has_fill_code(stated):
        return f"'{identifier[:40]}' (stated as {stated[:20]})"
    if stated:
        return stated
    if strain is not None and identifier:
        return _id_words(identifier)[0].upper()
    if identifier and is_filled(material, family):
        return f"'{identifier[:40]}'"
    if identifier:
        return f"'{identifier[:40]}' (a filled or unrecognised filament)"
    return "an unknown material"


def is_filled(material: Any = None, family: str = "") -> bool:
    """True when the stated family or the id has a fill code as a word (FILL_CODES: `PLA-CF`,
    `petg-gf30`, id `pla-cf` with family `PLA`), or, with no family stated, the id has a
    filler word (FILL_WORDS: `pla carbon fibre`; not `pla carbon black` stated as PLA)."""
    identifier, stated = _identity(material, family)
    if _has_fill_code(stated) or _has_fill_code(identifier):
        return True
    return not stated and any(_bare(word) in FILL_WORDS for word in _id_words(identifier))


def _bare(word: str) -> str:
    return word.rstrip("0123456789")


def _has_fill_code(text: str) -> bool:
    return any(_bare(word) in FILL_CODES for word in _id_words(text))


def _identity(material: Any, family: str) -> tuple[str, str]:
    identifier = _field(material, "id") if material is not None else ""
    if isinstance(material, str):
        identifier = material
    stated = (family or (_field(material, "family") if material is not None else "")).upper()
    return identifier, stated


def _id_words(text: str) -> list[str]:
    return [word for word in re.split(r"[-_\s]+", text.lower()) if word]


def is_flexible(material: Any = None, family: str = "") -> bool:
    """True when the material can be stretched over the thing it holds (TPU)."""
    return material_facts(material, family).flexible


def list_materials() -> list[dict]:
    """Every material family Hotend has facts for, as JSON data."""
    return [facts.to_json() for facts in _FACTS.values()]
