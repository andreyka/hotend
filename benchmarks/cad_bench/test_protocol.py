"""No provider, container, CAD engine or API key is needed for these tests."""

import hashlib
import json
import tempfile
import unittest
from collections import Counter
from pathlib import Path

from meter import tally, value
from prepare import digest
from score import index_trials, read_trial, tier_scores


class ProtocolTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.sealed = self.root / "sealed"
        self.job = self.root / "job"
        self.trial = self.job / "arbitrary-id"
        self.task = {
            "id": "cube",
            "sha256": digest("Create a cube"),
            "difficulty": "easy",
        }
        self.artifact = self.trial / "artifacts/workspace/final.py"
        self.reward = self.trial / "verifier/reward.json"
        self.reward.parent.mkdir(parents=True)
        submission = self.sealed / "cube/final.py"
        for file in (submission, self.artifact):
            file.parent.mkdir(parents=True)
            file.write_bytes(b"# sealed source")
        meta = {
            "id": "cube",
            "instruction_sha256": self.task["sha256"],
            "final_sha256": hashlib.sha256(submission.read_bytes()).hexdigest(),
            "review": {"end": "nothing_more"},
            "seconds": 12,
            "usage": {"calls": 2, "estimated_usd": 0.45},
        }
        submission.with_name("metrics.json").write_text(json.dumps(meta))
        reward = {"overall_score": 1, "build_success": 1, "task_score": 1}
        self.reward.write_text(json.dumps(reward))
        self.reward.with_name("grading.json").write_text(
            json.dumps({"task_id": "cube", "metrics": reward})
        )
        self.record = {
            "task_name": "cad-bench/cube",
            "agent_info": {"name": "hotend"},
            "agent_result": {"metadata": meta},
            "verifier_result": {"rewards": reward},
        }
        (self.trial / "result.json").write_text(json.dumps(self.record))

    def read_result(self):
        return read_trial(self.task, index_trials(self.job)["cube"], self.sealed)

    def test_missing_reward_is_zero_not_success(self):
        self.assertEqual(self.read_result()[0]["overall_score"], 1)
        self.reward.unlink()
        row, reward = self.read_result()
        self.assertIsNone(reward)
        self.assertIsNone(row["overall_score"])
        self.assertIn("zero", row["error"])

    def test_tier_weights_and_missing_reward_denominator(self):
        entries = [
            ("easy", 1),
            ("easy", None),
            ("medium", 1),
            ("hard", 0),
            ("insane", 0.5),
        ]
        result = tier_scores(
            [{"difficulty": k, "overall_score": v} for k, v in entries]
        )
        self.assertEqual(result["easy_score"], 0.5)
        self.assertAlmostEqual(result["benchmark_score"], 0.45)
        with self.assertRaises(ValueError):
            tier_scores([])

    def test_changed_artifact_rejected(self):
        self.artifact.write_text("different")
        with self.assertRaisesRegex(ValueError, "Submission changed"):
            self.read_result()

    def test_wrong_prompt_rejected(self):
        self.task["sha256"] = digest("Another instruction")
        with self.assertRaisesRegex(ValueError, "Mismatched"):
            self.read_result()

    def test_repeated_attempt_and_oracle_rejected(self):
        folder = self.job / "another-attempt"
        folder.mkdir()
        dup = folder / "result.json"
        dup.write_text(json.dumps(self.record))
        with self.assertRaisesRegex(ValueError, "Multiple attempts"):
            index_trials(self.job)
        dup.unlink()
        self.record["agent_info"]["name"] = "oracle"
        (self.trial / "result.json").write_text(json.dumps(self.record))
        with self.assertRaisesRegex(ValueError, "Expected Hotend"):
            index_trials(self.job)

    def test_inconsistent_grade_rejected(self):
        self.reward.write_text('{"build_success":0}')
        with self.assertRaisesRegex(ValueError, "Inconsistent"):
            self.read_result()

    def test_review_and_cache_cost_once(self):
        designer, review = Counter(), Counter()
        tally(
            {
                "input_tokens": 4000,
                "output_tokens": 500,
                "cache_read_tokens": 1000,
                "cache_write_tokens": 2000,
                "cache_write_1h_tokens": 1000,
            },
            designer,
        )
        tally({"input_tokens": 1000, "output_tokens": 500}, review)
        bill = value(designer + review)
        self.assertEqual(bill["calls"], 2)
        self.assertAlmostEqual(
            bill["estimated_usd"], (8 + 0.2 + 10 + 16 + 40 + 8) / 1000
        )
        self.assertIsNone(bill["logged_usd"])
        tally({"cache_read_tokens": 10000}, review)
        with self.assertRaises(ValueError):
            value(designer + review)


if __name__ == "__main__":
    unittest.main()
