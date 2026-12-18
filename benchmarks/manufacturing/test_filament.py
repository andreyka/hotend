"""Local G-code fixtures only. No printer, model or slicer needed."""

import tempfile
import unittest
from pathlib import Path
from filament import measure


def sample(body, length=2):
    return f"""; BambuStudio 02.09.01.70
; total filament length [mm] : {length}
; total layer number: 1
G1 E40
; MACHINE_START_GCODE_END
G90
G21
M83 ; relative E
; CHANGE_LAYER
{body}
; FEATURE: Custom
; MACHINE_END_GCODE_START
G1 X5 E50
"""


class FilamentTests(unittest.TestCase):
    def read(self, code):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d, "unit.gcode")
            p.write_text(code, encoding="ascii")
            return measure(p)

    def test_feature_accounting_excludes_unretraction_and_start_and_end_scripts(self):
        code = sample("""G1 E-.8
G1 X12 Y8
G1 E.8
; FEATURE: Brim
G1 X8 E.3
; FEATURE: Support
G1 Y18 E.45
G1 X20 E-.55
G1 E-.25
G1 E.8
; FEATURE: Support transition
G1 Y20 E.05
; FEATURE: Support interface
G2 X28 Y15 I4 J0 E.2
; FEATURE: Top surface
G3 X36 Y10 I4 J0 E.9
; FEATURE: Unrecognized line
G1 X25 E.1 ; E50
G1 E-.8""")
        self.assertEqual(
            self.read(code),
            dict(
                support_mm=0.7,
                interface_mm=0.2,
                model_mm=0.9,
                adhesion_mm=0.3,
                other_mm=0.1,
                total_mm=2.0,
                header_mm=2.0,
            ),
        )

    def test_absolute_e_resets_and_combined_recovery(self):
        code = sample("""M82
G92 E30
; FEATURE: Outer wall
G1 X4 Y5 E30.8
G1 X9 E30.3
G92 E0
; FEATURE: Support
G1 X10 E1.5
M83
G1 Y3 E.1
M82
G1 X11 E1.7""")
        value = self.read(code)
        self.assertEqual(value["model_mm"], 0.8)
        self.assertEqual(value["support_mm"], 1.2)

    def test_untrusted_or_incomplete_evidence_is_rejected(self):
        base = sample("; FEATURE: Inner wall\nG1 X4 Y3 E2")
        for invalid in [
            base.replace("02.09.01.70", "unknown"),
            base.replace("number: 1", "number: 2"),
            base.replace("M83", "M82"),
            base.replace("M83", "G20"),
            base.replace("M83", "M221 S80"),
            base.replace("Inner wall", "Support mysterious"),
            base.replace("; FEATURE: Inner wall", ""),
            base.replace("E2", "E1.95"),
            base.replace("E2", "Enan"),
            base.replace("E2", "E1 E2"),
            base.replace("X4 Y3 E2", "E2"),
            base.replace("G1 X4", "T1\nG1 X4"),
            base.replace("; MACHINE_END_GCODE_START", ""),
        ]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                self.read(invalid)


if __name__ == "__main__":
    unittest.main()
