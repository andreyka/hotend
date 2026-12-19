"""Only synthetic evidence. Import neither Hotend nor the paid generator."""

import hashlib
import json
import re
import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from cutoff import seal
from prepare import digest
from score import read_trial, tier_scores


def sha(data):
    return hashlib.sha256(data).hexdigest()


class CutoffTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.queue = root / "queue.json"
        self.results = root / "runs"
        self.folder = self.results / "cube"
        self.folder.mkdir(parents=True)
        self.final = self.folder / "final.py"
        self.metrics = self.folder / "metrics.json"
        self.stderr = self.folder / "private.stderr"
        self.stderr.write_text("HOTEND_ANSWER_CUT=1\n")
        self.review = Mock(return_value={"end": "not_started", "rounds": 3})
        generator = SimpleNamespace(
            ADAPTER="Synthetic instructions",
            MODEL="test-model",
            REVISION="test-revision",
            digest=digest,
            sha=sha,
            evals=SimpleNamespace(
                _review_metadata=self.review,
                USAGE_LINE=re.compile(r"run finished: \d+ model requests"),
            ),
        )
        self.generator = generator
        self.enterContext(patch.dict(sys.modules, {"generate": generator}))
        self.task = {
            "id": "cube",
            "prompt": "Create a cube.\n",
            "sha256": digest("Create a cube."),
            "difficulty": "easy",
        }
        self.queue.write_text(json.dumps({"tasks": [self.task]}))
        manifest = {
            "queue": sha(self.queue.read_bytes()),
            "revision": generator.REVISION,
            "model": generator.MODEL,
            "rounds": 3,
            "adapter": sha(generator.ADAPTER.encode()),
        }
        (self.results / "manifest.json").write_text(json.dumps(manifest))
        self.sql("""
            CREATE TABLE versions (number INTEGER);
            CREATE TABLE audit (kind TEXT, name TEXT, outcome TEXT, detail_json TEXT);
            INSERT INTO audit VALUES ('agent', 'run', 'error', '{"llm_requests":1}');
            INSERT INTO audit VALUES ('egress', 'anthropic', 'ok', '{}');
            CREATE TABLE original_audit AS SELECT * FROM audit;
        """)

    def sql(self, script):
        with closing(sqlite3.connect(self.folder / "hotend.db")) as db:
            db.executescript(script)

    def checkpoint(self):
        return [
            p.read_bytes() if p.exists() else None for p in (self.final, self.metrics)
        ]

    def reject(self, error=ValueError):
        before = self.checkpoint()
        with self.assertRaises(error):
            seal(self.queue, self.results, "cube")
        self.assertEqual(self.checkpoint(), before)

    def test_single_failed_first_request_counts_as_zero_with_unknown_cost(self):
        seal(self.queue, self.results, "cube")
        self.review.assert_called_once_with(self.stderr.read_text(), 3)
        self.assertEqual(self.final.read_bytes(), b"")
        meta = json.loads(self.metrics.read_text())
        self.assertEqual(meta["final_sha256"], sha(b""))
        self.assertEqual(meta["review"]["end"], "not_started")
        self.assertEqual(meta["usage"]["calls"], 1)
        for key in ("input", "output", "read", "estimated_usd"):
            self.assertIsNone(meta["usage"][key])
        self.assertIn("token limit", meta["error"])

        # No verifier reward or credit can be invented for a missing submission.
        trial = self.results.parent / "trial"
        artifact = trial / "artifacts/workspace/final.py"
        artifact.parent.mkdir(parents=True)
        artifact.write_bytes(self.final.read_bytes())
        (trial / "result.json").write_text(
            json.dumps({"agent_result": {"metadata": meta}})
        )
        row, reward = read_trial(self.task, trial, self.results)
        self.assertIsNone(reward)
        self.assertIsNone(row["estimated_usd"])
        rows = [
            {"difficulty": tier, "overall_score": 1}
            for tier in ("medium", "hard", "insane")
        ]
        scores = tier_scores([row, *rows])
        self.assertEqual(scores["easy_score"], 0)
        self.assertAlmostEqual(scores["benchmark_score"], 0.9)
        self.reject(FileExistsError)

    def test_review_off_requires_no_summary_and_preserves_zero_credit(self):
        path = self.results / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["rounds"] = None
        path.write_text(json.dumps(manifest))
        self.stderr.write_text("HOTEND_ANSWER_CUT=1\nHOTEND_REVIEW_JSON={}\n")
        self.reject()
        self.stderr.write_text("HOTEND_ANSWER_CUT=1\n")
        seal(self.queue, self.results, "cube")
        self.review.assert_not_called()
        self.assertEqual(self.final.read_bytes(), b"")
        meta = json.loads(self.metrics.read_text())
        self.assertEqual(meta["review"], {"end": "off", "rounds": None})
        self.assertIsNone(meta["usage"]["estimated_usd"])

    def test_cutoff_rejects_invalid_manifest_rounds(self):
        path = self.results / "manifest.json"
        manifest = json.loads(path.read_text())
        for rounds in (-1, 6, True, "0"):
            with self.subTest(rounds=rounds):
                manifest["rounds"] = rounds
                path.write_text(json.dumps(manifest))
                self.reject()

    def test_timeout_preserves_the_active_build_with_partial_counts(self):
        self.sql("""
            UPDATE audit SET outcome='timeout', detail_json='{"llm_requests":2}' WHERE kind='agent';
            INSERT INTO audit SELECT * FROM audit WHERE kind='egress';
            INSERT INTO versions VALUES (6);
            CREATE TABLE chat_messages (history_json TEXT);
        """)
        self.generator.evals.USAGE_LINE = re.compile(
            r"(\d+) model requests, (\d+) tool calls, (\d+) input and (\d+) output tokens"
        )
        self.generator.evals.CACHE_LINE = re.compile(r"(\d+) read from the provider")
        self.generator.active_model = Mock(return_value=(6, "ok", "saved", {"n": 4}))
        self.generator.render = Mock(return_value="candidate")
        path = self.results / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["exporter"] = sha(Path(__file__).with_name("portable.py").read_bytes())
        path.write_text(json.dumps(manifest))
        with self.assertRaises(ValueError):
            seal(self.queue, self.results, "cube", timeout=True)
        self.stderr.write_text(
            "1 model requests, 3 tool calls, 150 input and 20 output tokens, "
            "50 read from the provider's cache\nthe run failed (timeout)\n"
        )
        seal(self.queue, self.results, "cube", timeout=True)
        self.generator.render.assert_called_once_with("saved", {"n": 4})
        self.assertEqual(self.final.read_bytes(), b"candidate")
        meta = json.loads(self.metrics.read_text())
        self.assertEqual(meta["version"], 6)
        self.assertEqual(meta["usage"]["calls"], 2)
        self.assertIsNone(meta["usage"]["estimated_usd"])
        self.assertEqual(
            meta["partial_usage"], {"calls": 1, "input": 150, "output": 20, "read": 50}
        )

    def test_neither_existing_file_can_be_overwritten(self):
        for file in (self.final, self.metrics):
            with self.subTest(file=file.name):
                file.write_bytes(b"Keep this")
                self.reject(FileExistsError)
                file.unlink()

    def test_rejects_a_saved_design(self):
        self.sql("INSERT INTO versions VALUES (1)")
        self.reject()

    def test_rejects_review_or_unreadable_summary(self):
        for end in ("nothing_more", "review_failed", "invalid_summary"):
            with self.subTest(end=end):
                self.review.return_value = {"end": end}
                self.reject()

    def test_requires_an_exact_cutoff_marker_without_usage(self):
        for stderr in (
            "",
            "HOTEND_ANSWER_CUT=10",
            "HOTEND_ANSWER_CUT=1\nrun finished: 1 model requests",
        ):
            with self.subTest(stderr=stderr):
                self.stderr.write_text(stderr)
                self.reject()

    def test_rejects_mixed_request_evidence(self):
        for change in (
            "UPDATE audit SET outcome='done' WHERE kind='agent'",
            """UPDATE audit SET detail_json='{"llm_requests":2}' WHERE kind='agent'""",
            "INSERT INTO audit SELECT * FROM audit WHERE kind='agent'",
            "DELETE FROM audit WHERE kind='egress'",
            "UPDATE audit SET outcome='error' WHERE kind='egress'",
            "INSERT INTO audit VALUES ('egress','other','ok','{}')",
            "INSERT INTO audit VALUES ('review','v1','ok','{}')",
            "INSERT INTO audit VALUES ('review_start','v1','started','{}')",
            "INSERT INTO audit SELECT * FROM audit WHERE kind='egress'",
        ):
            with self.subTest(change=change):
                self.sql(
                    "DELETE FROM audit; INSERT INTO audit SELECT * FROM original_audit; "
                    + change
                )
                self.reject()

    def test_rejects_changes_to_the_sealed_queue(self):
        self.queue.write_text(self.queue.read_text() + "\n")
        self.reject()


if __name__ == "__main__":
    unittest.main()
