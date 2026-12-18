"""Run with python3 -B benchmarks/manufacturing/external/compat_test.py."""

import tempfile
import unittest
from pathlib import Path

from compat import MARKERS, checked
from compat_arcs import arc_limit
from compat_tags import large_arc, translate


class CorpusTests(unittest.TestCase):
    def test_translates_only_standalone_comments(self):
        source = (
            b";BEFORE_LAYER_CHANGE\n;LAYER_CHANGE\n;TYPE:External perimeter\n"
            b";WIDTH:0.42\nG1 X12.3 E0.4 ;TYPE:Perimeter\n"
            b";AFTER_LAYER_CHANGE\n;LAYER_CHANGE\nG2 I1 J3 E0.2\n"
        )
        translated = translate(source)
        self.assertEqual(len(MARKERS.findall(source)), 2)
        self.assertEqual(translated.count(b"MACHINE_START_GCODE_END"), 1)
        self.assertEqual(translated.count(b"; CHANGE_LAYER"), 2)
        self.assertIn(b"; FEATURE:Outer wall\n; LINE_WIDTH:0.42\n", translated)

        def commands(data):
            return [
                line
                for line in data.splitlines(keepends=True)
                if not line.startswith(b";")
            ]

        self.assertEqual(commands(source), commands(translated))

    def test_does_not_invent_cura_widths_or_brim(self):
        source = b";LAYER_COUNT:2\r\n;LAYER:0\r\n;TYPE:SKIRT\r\n;LAYER:1\r\n;TYPE:WALL-OUTER\r\n"
        self.assertEqual(len(MARKERS.findall(source)), 2)
        translated = translate(source)
        self.assertEqual(translated.count(b"; CHANGE_LAYER"), 2)
        self.assertNotIn(b"LINE_WIDTH", translated)
        self.assertNotIn(b"Brim", translated)

    def test_arc_detection_only_for_relative_extrusion(self):
        travel = b"G3 X1 I1200 J2\nG2 I1200 E-.1\nG2 J1000 E.1\n"
        motion = b"G3 I-900 J1200 E.02\n"
        self.assertIsNone(large_arc(b"M82\n" + motion))
        self.assertIsNone(large_arc(b"M83\n" + travel))
        self.assertEqual(
            large_arc(b"M83\n" + travel + motion),
            {"byte_offset": len(travel) + 4, "radius_mm": 1500},
        )

    def test_distinguishes_arc_radius_from_cumulative_subdivisions(self):
        start = b"M83\n;LAYER_CHANGE\nG0 X0 Y0\n"
        circle = b"G3 X0 Y0 I1000 E.1\n"
        self.assertIsNone(arc_limit(start + circle)["limit"])
        self.assertEqual(arc_limit(start + circle * 24)["limit"], "subdivisions")
        self.assertEqual(arc_limit(start + b"G3 X0 Y0 I1001 E.1\n")["limit"], "radius")
        self.assertEqual(arc_limit(b"M82\n")["limit"], "not_m83")

    def test_rejects_modified_input(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "input"
            path.write_bytes(b"bad")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                checked(path, "0" * 64)


if __name__ == "__main__":
    unittest.main()
