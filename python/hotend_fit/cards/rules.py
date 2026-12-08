"""Print rules the cards size their features by. Every number is copied from data Hotend
already holds; tests/fit/test_fit_cards_more.py holds each copy here against its file.

- `thinnest_wall(resolver)`: the thinnest wall or web a card or recipe draws: the
  material's thinnest wall or two nozzle widths, whichever is larger (the core holds the
  engine's `min_wall` check to the same, crates/hotend-core/src/profiles.rs `wall_limit`).
- `print_rules(resolver)`: the thinnest web and the narrowest opening for this printer and
  material (`hotend_fit.materials` and the request's nozzle, through the calibration).
- `BRIDGE_MAX_MM`, `HOLE_CEILING_MAX_MM`: a flat bridge up to 20 mm and the round ceiling of
  a hole up to 8 mm print without support (copied from
  crates/hotend-settings/data/print-rules.toml, `[supports]` bridge_max_mm and hole_max_mm,
  the SUP-1..4 rules; marked judgment there).
- `LAYER_MAX_MM`: the thickest layer of the presets Hotend prints with (`draft-0.24mm` in
  crates/hotend-settings/data/intents.toml); a gap along Z that must stay open is at least
  this.
- `MAX_SIZE_MM`: the largest size a card argument may have, the fit resolver's largest
  nominal (`hotend_fit.fit.MAX_NOMINAL_MM`).
"""

from __future__ import annotations

import math
import numbers
from typing import Any

from ..fit import MAX_NOMINAL_MM

BRIDGE_MAX_MM = 20.0
HOLE_CEILING_MAX_MM = 8.0
LAYER_MAX_MM = 0.24
MAX_SIZE_MM = MAX_NOMINAL_MM


def thinnest_wall(resolver: Any) -> float:
    """The thinnest wall or web this printer and material allow (mm): the material's thinnest
    wall that holds its shape (`hotend_fit.materials`, `wall_mm[0]`: 0.8 mm for PLA, PETG,
    ABS and ASA, 1.2 mm for TPU), and never less than two nozzle widths, two extrusion lines
    (0.8 mm with a 0.4 mm nozzle, 1.2 mm with a 0.6 mm one). The core holds the engine's
    `min_wall` check to two nozzle widths too, never under its own limit, so a wall drawn
    at this passes it. The material's figure stays a fact of the material."""
    nozzle = float(resolver.calibration.nozzle_diameter)
    return max(float(resolver.material.wall_mm[0]), 2.0 * nozzle)


def print_rules(resolver: Any) -> dict[str, float]:
    """The thinnest web and the narrowest opening this printer and material allow (mm):
    - web: `thinnest_wall` (above);
    - opening: two nozzle widths (the `small_features` check: a hole thinner than that does
      not print open)."""
    nozzle = float(resolver.calibration.nozzle_diameter)
    return {"web": thinnest_wall(resolver), "opening": 2.0 * nozzle, "nozzle": nozzle}


def round_up(value: float, above: bool = False) -> float:
    """A least value a refusal names, rounded up to 0.01 mm (a design choice: the steps a
    maker types), so that given back it is accepted: at least `value`, or more than it when
    `above` (a refusal that wants more than `value`)."""
    named = round(math.ceil(value * 100) / 100, 2)
    while named < value or (above and named <= value):
        named = round(named + 0.01, 2)
    return named


def round_down(value: float) -> float:
    """A largest value a refusal names, rounded down to 0.01 mm: at most `value`."""
    named = round(math.floor(value * 100) / 100, 2)
    while named > value:
        named = round(named - 0.01, 2)
    return named


def finite(card: str, unit: str = "mm", optional: tuple[str, ...] = (), **values: Any) -> None:
    """Refuse an argument that is not a finite real number (a flag, text, a list, NaN,
    infinity or a number too large for a float), and a length (`unit="mm"`) larger than
    MAX_SIZE_MM. Any real number is taken (numpy's too). None is refused unless the
    argument is named in `optional`."""
    from .base import CardError

    for name, value in values.items():
        if value is None:
            if name in optional:
                continue
            raise CardError(f"{card} {name} must be given, a number in {unit}")
        if isinstance(value, bool) or not isinstance(value, numbers.Real):
            raise CardError(f"{card} {name} must be a finite number in {unit}, got "
                            f"{str(value)[:40]!r}")
        try:
            number = float(value)
        except OverflowError:
            number = math.inf
        if not math.isfinite(number):
            raise CardError(f"{card} {name} must be a finite number in {unit}, got "
                            f"{str(value)[:40]}")
        if unit == "mm" and abs(number) > MAX_SIZE_MM:
            raise CardError(f"{card} {name} must be at most {MAX_SIZE_MM:g} mm, got {number:g}")
