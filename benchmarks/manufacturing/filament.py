"""Measure commanded filament in pinned single-tool Bambu Studio slices.

This offline diagnostic counts positive path extrusion after retraction recovery.
It excludes startup, shutdown and extruder-only travel. Support includes interface
and transition material. Lengths describe nominal feed, not physical consumption.
"""

from math import isfinite
from pathlib import Path

_MODEL = {
    b"Outer wall",
    b"Inner wall",
    b"Overhang wall",
    b"Bridge",
    b"Internal Bridge",
    b"Internal solid infill",
    b"Sparse infill",
    b"Top surface",
    b"Bottom surface",
    b"Gap infill",
    b"Floating vertical shell",
    b"Ironing",
}
_SUPPORT = {b"Support", b"Support interface", b"Support transition"}
_ADHESION = {b"Skirt", b"Brim"}
_HEADER = b"; total filament length [mm] :"
# Plane, units, dwell, progress, fan, temperature, acceleration, camera and
# layer-event commands in the pinned X2D profile. Do not silently ignore an
# unknown mode, tool change, firmware retract or flow multiplier.
_PASS = set(
    b"G17 G21 G4 M73 M106 M140 M142 M204 M622 M622.1 M623 M971 M9711 M981 M991 M1002 M1003 M1004".split()
)
# The header has two decimals. The emitted move lengths have five and their
# cumulative rounding error is sometimes greater than half a header unit.
_HEADER_TOLERANCE_MM = 0.02


def _number(raw: bytes) -> float:
    value = float(raw)
    if not isfinite(value):
        raise ValueError("Non-finite filament length")
    return value


def measure(path: Path) -> dict[str, float]:
    """Return lengths in mm. Reject incomplete, ambiguous or unreconciled runs."""
    totals = dict.fromkeys(
        ("support_mm", "interface_mm", "model_mm", "adhesion_mm", "other_mm"), 0.0
    )
    header = previous = relative = feature = None
    pinned = begun = ended = False
    expected_layers = layers = 0
    debt = 0.0
    with path.open("rb") as stream:
        for raw in stream:
            line = raw.strip()
            if line == b"; MACHINE_START_GCODE_END":
                if begun or ended or not pinned or header is None or header <= 0:
                    raise ValueError(
                        "Expected a pinned Bambu Studio single-filament header"
                    )
                begun = True
                continue
            if line == b"; MACHINE_END_GCODE_START":
                if not begun or ended:
                    raise ValueError("Invalid end marker")
                ended = True
                continue
            if not begun:
                if line == b"; BambuStudio 02.09.01.70":
                    pinned = True
                elif line.startswith(_HEADER):
                    if header is not None:
                        raise ValueError("Multiple filament headers")
                    header = _number(line[len(_HEADER) :])
                elif line.startswith(b"; total layer number:"):
                    expected_layers = int(line.split(b":", 1)[1])
                continue
            if ended or not line:
                continue
            if line.startswith(b";"):
                if line == b"; CHANGE_LAYER":
                    layers += 1
                elif line.startswith(b"; FEATURE:"):
                    feature = line.removeprefix(b"; FEATURE:").strip()
                    if feature in _SUPPORT:
                        bucket = "support_mm"
                    elif feature in _MODEL:
                        bucket = "model_mm"
                    elif feature in _ADHESION:
                        bucket = "adhesion_mm"
                    elif b"support" in feature.lower():
                        raise ValueError(f"Unknown support feature {feature!r}")
                    else:
                        bucket = "other_mm"
                continue
            line = line.partition(b";")[0]
            op, *args = line.split()
            if op in (b"M82", b"M83"):
                relative = op == b"M83"
                continue
            if op in (b"G90", b"G91"):
                # Require an explicit extrusion mode after a coordinate-mode change.
                relative = None
                continue
            if op in _PASS:
                continue
            if op not in (b"G0", b"G1", b"G2", b"G3", b"G92"):
                raise ValueError(f"Unsupported print command {op!r}")
            if b"E" not in line:
                continue
            words = [word[1:] for word in args if word.startswith(b"E")]
            if len(words) != 1:
                raise ValueError("Ambiguous extrusion word")
            e = _number(words[0])
            if op == b"G92":
                previous = e
                continue
            if relative is None or (not relative and previous is None):
                raise ValueError("Missing extrusion mode or absolute E origin")
            if relative:
                delta = e
                if previous is not None:
                    previous += e
            else:
                delta = e - previous
                previous = e
            if delta < 0:
                debt -= delta
                continue
            if debt:
                recovered = min(debt, delta)
                debt -= recovered
                delta -= recovered
                # A split wipe followed by a single unretract can differ by
                # several units of the last printed E decimal.
                if debt < 0.0001:
                    debt = 0.0
            if not delta:
                continue
            if b"X" not in line and b"Y" not in line and op not in (b"G2", b"G3"):
                if delta > 0.0001:
                    raise ValueError("Unexplained stationary extrusion")
                continue
            if not layers or not feature:
                raise ValueError("Extrusion outside a labeled print feature")
            totals[bucket] += delta
            if feature == b"Support interface":
                totals["interface_mm"] += delta
    if not ended or not layers or expected_layers != layers:
        raise ValueError("Missing or incomplete print section")
    total = sum(v for k, v in totals.items() if k != "interface_mm")
    if total <= 0 or not isfinite(total) or abs(total - header) > _HEADER_TOLERANCE_MM:
        raise ValueError(
            f"Measured {total:.5f} mm disagrees with Bambu header {header} mm"
        )
    return {
        key: round(value, 5)
        for key, value in dict(totals, total_mm=total, header_mm=header).items()
    }
