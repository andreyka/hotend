"""Guard against counting missing measurements as support savings."""

import json
import unittest
from pathlib import Path

from compare import compare

RESULTS = Path(__file__).parent / "results"


def read(name):
    return json.loads((RESULTS / (name + ".json")).read_text())


class ComparisonTests(unittest.TestCase):
    def test_reproduces_paired_summary(self):
        after = read("after")
        self.assertEqual(compare(read("before"), after), read("summary"))
        for row in after["rows"]:
            if row["status"] == "sliced":
                self.assertAlmostEqual(
                    row["material"]["support_mm"],
                    row["toolpath"]["support_filament_mm"],
                    places=4,
                )

    def test_missing_inputs_and_changed_sources_are_rejected(self):
        after = read("after")
        after["rows"][0]["source_sha256"] = "changed"
        with self.assertRaises(ValueError):
            compare(read("before"), after)
        after["rows"] = after["rows"][1:]
        with self.assertRaises(ValueError):
            compare(read("before"), after)

    def test_a_block_cannot_save_material(self):
        after = read("after")
        after["rows"][0]["status"] = "blocked"
        summary = compare(read("before"), after)
        self.assertEqual(summary["paired"], 11)
        self.assertEqual(summary["before"]["sliced"], 12)
        self.assertEqual(summary["after"]["sliced"], 11)
        self.assertAlmostEqual(
            summary["before"]["grams"],
            sum(r["grams"] for r in read("before")["rows"][1:]),
        )
        after["rows"][1]["material"]["support_mm"] = None
        summary = compare(read("before"), after)
        self.assertIsNone(summary["after"]["estimated_support_g"])
        self.assertIsNone(summary["after"]["support_mm"])
