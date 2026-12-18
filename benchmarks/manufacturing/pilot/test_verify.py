"""Run python3 -B -m unittest test_verify from the exported dataset."""

import json
import tempfile
import unittest
from pathlib import Path

import verify

ROOT = Path(__file__).resolve().parent
EXAMPLES = ROOT / "examples/placements.jsonl"


@unittest.skipIf(
    (ROOT / "export.py").is_file() and not EXAMPLES.exists(),
    "Run in the exported dataset",
)
class GeometryChecks(unittest.TestCase):
    def setUp(self):
        self.tasks = verify.rows(ROOT / "tasks.jsonl")
        self.answers = verify.rows(EXAMPLES)

    def check(self, name, **overrides):
        task = self.tasks[name]
        return verify.check(
            task, verify.load_mesh(ROOT, task), self.answers[name] | overrides
        )

    def test_examples(self):
        self.assertEqual(verify.grade(ROOT, EXAMPLES)["passed"], 12)
        self.assertEqual(self.check("ordinary_box"), "pass")

    def test_no_credit_for_false_blocks_or_changes_to_shape(self):
        task = self.tasks["rail"]
        answer = {"task_id": "rail", "status": "blocked"}
        self.assertEqual(
            verify.check(task, verify.load_mesh(ROOT, task), answer),
            "uncertified_block",
        )
        for scale in (-1, 0.9, float("nan"), True):
            r = [[scale, 0, 0], [0, 1, 0], [0, 0, 1]]
            self.assertEqual(
                self.check("ordinary_box", rotation=r), "invalid_transform"
            )
        self.assertEqual(self.check("ordinary_box", scale=0.1), "invalid_submission")

    def test_limits_and_ground_contact(self):
        for t in ([25.9, 128, 6], [128, 128, 5.9], [128, 128, 138]):
            self.assertEqual(
                self.check("ordinary_box", translation_mm=t), "outside_build_volume"
            )
        self.assertEqual(
            self.check("ordinary_box", translation_mm=[128, 128, 7]), "above_bed"
        )
        self.assertEqual(
            self.check("ordinary_box", translation_mm=[128, 24, 6]), "inside_keepout"
        )
        self.assertEqual(
            self.check("ordinary_box", translation_mm=[128, 27, 6]), "pass"
        )

    def test_edge_crossing_and_separation(self):
        rect = [[55, 145], [0, 8]]
        self.assertTrue(verify.intersects(((10, 6), (220, 6), (100, 100)), rect))
        self.assertFalse(verify.intersects(((140, 20), (200, 6), (199, 90)), rect))

    def test_invalid_payloads(self):
        rows = list(self.answers.values())
        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder) / "submission.jsonl"
            for bad in (
                rows[:-1],
                rows + rows[:1],
                rows[:-1] + rows[:1],
                rows[:-1] + [{"task_id": "unknown"}],
            ):
                dest.write_text("".join(json.dumps(x) + "\n" for x in bad))
                with self.assertRaises(ValueError):
                    verify.grade(ROOT, dest)
            dest.write_bytes(b" " * (verify.MAX_BYTES + 1))
            with self.assertRaisesRegex(ValueError, "exceeds"):
                verify.grade(ROOT, dest)


if __name__ == "__main__":
    unittest.main()
