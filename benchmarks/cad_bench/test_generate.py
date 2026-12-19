"""Exercise the generator with a stub CLI and synthetic usage. No Hotend or provider."""

import json
import re
import runpy
import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from meter import read_db
from prepare import REVISION, digest


class ReviewModeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.queue = self.root / "queue.json"
        tasks = [
            {"id": f"part{i}", "prompt": "test", "sha256": digest("test")}
            for i in range(17)
        ]
        self.queue.write_text(json.dumps({"revision": REVISION, "tasks": tasks}))
        self.cli = Mock()
        self.evals = SimpleNamespace(
            Hotend=self.cli,
            CHAT_TIMEOUT=1800,
            REVIEW_TIMEOUT=900,
            USAGE_LINE=re.compile(r"usage (\d+) (\d+) (\d+) (\d+)"),
            _review_metadata=Mock(),
        )
        self.enterContext(
            patch.dict(sys.modules, {"hotend_agent": SimpleNamespace(evals=self.evals)})
        )
        self.cli.return_value.run.side_effect = self.synthetic_run

    def synthetic_run(self, *args, timeout):
        folder = self.cli.call_args.args[1]
        with closing(sqlite3.connect(folder / "hotend.db")) as db:
            db.executescript("""
                CREATE TABLE versions (number, status, project_id, params_json);
                CREATE TABLE projects (id, current_version);
                CREATE TABLE chat_messages (history_json);
                INSERT INTO chat_messages VALUES ('[{"usage":{"input_tokens":50,"output_tokens":4}}]');
                CREATE TABLE audit (id, kind, name, detail_json);
                INSERT INTO audit VALUES (1,'egress','anthropic','{}');
            """)
            stderr = "usage 1 0 50 4"
            if "--review-rounds" in args:
                db.executescript("""
                    INSERT INTO audit VALUES (2,'egress','anthropic','{}');
                    INSERT INTO audit VALUES (3,'review','v1','{"usage":{"input_tokens":20,"output_tokens":6}}');
                """)
                stderr += "\nHOTEND_REVIEW_JSON={}"
                self.evals._review_metadata.return_value = {
                    "end": "report_only",
                    "reviews": 1,
                    "input_tokens": 20,
                    "output_tokens": 6,
                }
        return SimpleNamespace(stderr=stderr, returncode=0)

    def invoke(self, out, *flags):
        script = Path(__file__).with_name("generate.py")
        args = [
            str(script),
            str(self.queue),
            str(out),
            "--binary",
            str(script),
            "--paid",
            "--ceiling",
            "11",
            "--limit",
            "1",
            *flags,
        ]
        # The script sets its own umask. Keep the test process unchanged.
        with patch.object(sys, "argv", args), patch("os.umask"):
            runpy.run_path(str(script), run_name="__main__")

    def test_default_is_off_and_resume_cannot_change_policy(self):
        out = self.root / "off"
        self.invoke(out)
        args = self.cli.return_value.run.call_args
        self.assertNotIn("--review-rounds", args.args)
        self.assertEqual(args.kwargs["timeout"], self.evals.CHAT_TIMEOUT)
        self.evals._review_metadata.assert_not_called()
        self.assertIsNone(json.loads((out / "manifest.json").read_text())["rounds"])
        row = json.loads((out / "part0/metrics.json").read_text())
        self.assertEqual(row["review"]["end"], "off")
        self.assertEqual(row["usage"]["calls"], 1)
        self.assertEqual(row["reviewer"]["calls"], 0)
        with self.assertRaisesRegex(ValueError, "Protocol changed"):
            self.invoke(out, "--review-rounds", "0")
        self.cli.return_value.run.assert_called_once()

    def test_rejects_unexpected_review_audit(self):
        path = self.root / "hotend.db"
        with closing(sqlite3.connect(path)) as db:
            db.executescript("""
                CREATE TABLE audit (kind);
                INSERT INTO audit VALUES ('review_start');
            """)
        with self.assertRaisesRegex(ValueError, "Unexpected review"):
            read_db(path, review_enabled=False)

    def test_report_only_and_correction_modes_include_review_usage(self):
        for rounds in (0, 3, 5):
            with self.subTest(rounds=rounds):
                out = self.root / str(rounds)
                self.invoke(out, "--review-rounds", str(rounds))
                args = self.cli.return_value.run.call_args
                self.assertEqual(args.args[-2:], ("--review-rounds", str(rounds)))
                self.assertEqual(args.kwargs["timeout"], 2700)
                self.assertEqual(self.evals._review_metadata.call_args.args[-1], rounds)
                self.assertEqual(
                    json.loads((out / "manifest.json").read_text())["rounds"], rounds
                )
                row = json.loads((out / "part0/metrics.json").read_text())
                self.assertEqual(row["usage"]["calls"], 2)
                self.assertEqual(row["reviewer"]["calls"], 1)
                self.assertAlmostEqual(row["usage"]["estimated_usd"], 0.00096)
