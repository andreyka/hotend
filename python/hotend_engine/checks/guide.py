"""Check lateral play separately from forward travel and nearest-face gaps."""

from __future__ import annotations

from .engagement import overlap_volume
from .intersect import OVERLAP_TOLERANCE_MM3, boolean_solids

# A stop exactly at the limit may just touch the runner. Require actual
# interference within one extra micron and report that resolution.
_RESOLUTION = 0.001


def _overlap(a, b):
    return overlap_volume(boolean_solids(a, b, common=True)) > OVERLAP_TOLERANCE_MM3


def _sweep_box(moving, delta):
    """A conservative superset of all occupied positions on a straight path."""
    from build123d import Box, Pos

    bb = moving.bounding_box()
    sizes = [d + abs(x) for d, x in zip(bb.size, delta, strict=True)]
    center = [c + x / 2 for c, x in zip(bb.center(), delta, strict=True)]
    return Pos(*center) * Box(*sizes)


def side_play(a, b, direction, req, data):
    """Bound motion both ways at three stations, regardless of the nearest gap.

    An empty swept envelope can establish clearance. Its intersection may
    be empty space around the runner, so only the actual solid proves a stop.
    """
    x = "xyz".index(req.side_axis)
    low, high = req.min_side_play_mm, req.max_side_play_mm
    checks = []
    data.update(side_tests=checks, side_resolution_mm=_RESOLUTION)
    inconclusive = False
    for fraction in (0.0, 0.5, 1.0):
        station = req.travel_mm * fraction
        placed = a.translate(tuple(v * station for v in direction))
        for sign in (-1, 1):
            def shift(distance, sign=sign):
                return tuple(sign * distance if i == x else 0.0 for i in range(3))

            row = {"station_mm": station, "sign": sign}
            checks.append(row)
            where = f"{'+' if sign > 0 else '-'}{req.side_axis} at {station:g} mm travel"
            if low:
                if _overlap(placed.translate(shift(low)), b):
                    row["minimum_clear"] = False
                    return False, f"side play below {low:g} mm toward {where}"
                if _overlap(_sweep_box(placed, shift(low)), b):
                    # A collision with a loose bounding box is not a collision
                    # with a nonrectangular runner. Do not fail or certify it.
                    inconclusive = True
                    row["minimum_clear"] = None
                else:
                    row["minimum_clear"] = True
            delta = shift(high + _RESOLUTION)
            if _overlap(placed.translate(delta), b):
                row["stop_witnessed"] = True
            elif not _overlap(_sweep_box(placed, delta), b):
                row["stop_witnessed"] = False
                return False, f"side play exceeds {high:g} mm toward {where}"
            else:
                inconclusive = True
                row["stop_witnessed"] = None
    if inconclusive:
        return None, "side play unverified on a nonrectangular path or between stop samples"
    return True, (f"side play {low:g}–{high:g} mm both ways along {req.side_axis} at "
                  "start, middle and end (0.001 mm stop resolution)")
