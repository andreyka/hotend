"""Offline tests for the private, non-reportable Public launcher."""

import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import run_public as runner
else:
    import run_public as runner


class PublicRunTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.out = self.root / "private"
        self.bundle = self.root / "bundle.tar.gz"
        info = json.dumps(
            {"version": "fixture", "commit": "fixture", "source": "fixture"}
        ).encode()
        entry = tarfile.TarInfo("version.json")
        entry.size = len(info)
        with tarfile.open(self.bundle, "w:gz") as bundle:
            bundle.addfile(entry, io.BytesIO(info))
        self.base = [
            "--benchcad",
            os.getenv("BENCHCAD_REPO", str(self.root / "checkout")),
            "--data",
            str(self.root / "missing"),
            "--out",
            str(self.out),
            "--bundle",
            str(self.bundle),
        ]

    def test_invalid_flags_rejected(self):
        for options in (
            ["--execute-paid"],
            ["--model", "gemini/gemini-4-neon", "--effort", "high"],
            ["--model", "gemini/gemini-4-neon", "--execute-paid"],
            ["--execute"],
            ["--dry-run", "--simulate"],
            ["--execute-paid", "--simulate"],
            ["--cases", "../outside"],
            ["--cases", "task1/case001,task1/case001"],
            ["--budget", "1"],
            ["--model", "openai/name", "--execute-paid"],
        ):
            with (
                self.subTest(options=options),
                redirect_stderr(io.StringIO()),
                patch.dict(os.environ, {"OPENAI_API_KEY": "", "GEMINI_API_KEY": ""}),
                self.assertRaises(SystemExit),
            ):
                runner.parse_args(self.base + options)
        self.assertFalse(self.out.exists())

    def test_gemini_uses_only_dummy_key_and_the_google_meter_in_simulation(self):
        args = runner.parse_args(
            self.base + ["--simulate", "--model", "gemini/gemini-4-neon"]
        )
        with patch.dict(
            os.environ, {"GEMINI_API_KEY": "never-use", "OPENAI_API_KEY": "unrelated"}
        ):
            env = runner.agent_environment(args, {})
        self.assertEqual(env["GEMINI_API_KEY"], "hotend-offline")
        self.assertEqual(env["GOOGLE_GEMINI_BASE_URL"], "http://meter:8080/gemini")
        self.assertNotIn("OPENAI_API_KEY", env)
        cmd = runner.harbor_command(args)
        self.assertIn("GOOGLE_GEMINI_BASE_URL=http://meter:8080/gemini", cmd)
        self.assertNotIn("--ak", cmd)
        self.assertNotIn("hotend-offline", cmd)

    def test_explicit_stub_and_isolated_key(self):
        args = runner.parse_args(self.base + ["--simulate", "--effort", "high"])
        with patch.dict(
            os.environ, {"OPENAI_API_KEY": "never-use", "HF_TOKEN": "never-use"}
        ):
            env = runner.agent_environment(args, {})
        self.assertEqual(env["OPENAI_API_KEY"], "hotend-offline")
        self.assertNotIn("HF_TOKEN", env)
        cmd = runner.harbor_command(args)
        self.assertIn("--extra-docker-compose", cmd)
        self.assertTrue(str(cmd[-1]).endswith("metertest/stub_compose.yaml"))
        self.assertEqual(cmd[cmd.index("--max-retries") + 1], "0")
        self.assertIn("OPENAI_BASE_URL=http://meter:8080/openai/v1", cmd)
        self.assertIn("hotend_harbor:HotendAgent", cmd)
        self.assertIn("reasoning_effort=high", cmd)
        with self.assertRaises(SystemExit):
            runner.agent_environment(runner.parse_args(self.base), {})

    @unittest.skipUnless(
        os.environ.get("BENCHCAD_REPO"), "Supply a clean v2.1 checkout"
    )
    def test_default_offline_preview_and_missing_access(self):
        env = dict(os.environ, OPENAI_API_KEY="never-use", HF_TOKEN="never-use")
        cmd = [sys.executable, "-B", runner.__file__, *self.base]
        preview = subprocess.run(
            cmd, env=env, text=True, capture_output=True, check=True
        )
        self.assertIn("No local Public snapshot", preview.stdout)
        self.assertIn("not reportable", preview.stdout)
        self.assertNotIn("never-use", preview.stdout + preview.stderr)
        actual = subprocess.run(
            cmd + ["--simulate"], env=env, text=True, capture_output=True, check=False
        )
        self.assertNotEqual(actual.returncode, 0)
        self.assertIn("authorized local", actual.stderr)
        self.assertFalse(self.out.exists())

    def test_aggregate_excludes_cases_and_scripted_mean(self):
        args = runner.parse_args(self.base + ["--simulate", "--cases", "task1/case001"])
        job = self.out / "jobs/public"
        trial = job / "temporary"
        (self.out / "tasks").mkdir(parents=True)
        (trial / "agent").mkdir(parents=True)
        (trial / "artifacts/meter").mkdir(parents=True)
        (trial / "verifier").mkdir()
        public = runner.public
        pins = {
            "dataset": public.DATASET,
            "reportable": False,
            "data_repo": public.PUBLIC_REPO,
            "data_commit": public.PUBLIC_COMMIT,
            "data_revision": "v2.1",
            "harness_commit": public.REVISION,
        }
        public.write_json(trial / "verifier/detail.json", {"pins": pins})
        public.write_json(
            self.out / "tasks/dataset.json",
            {
                "dataset": public.DATASET,
                "reportable": False,
                "data_repo": public.PUBLIC_REPO,
                "data_commit": public.PUBLIC_COMMIT,
                "tasks": [{"name": "t1-case001"}],
            },
        )
        public.write_json(
            trial / "agent/accounting.json",
            {
                "submitted": True,
                "review_calls": 0,
                "review_end": None,
                "output_tokens": 3000,
            },
        )
        public.write_json(
            trial / "artifacts/meter/usage.json",
            {"upstreams": {"openai": "http://stubapi:8000"}, "blocked": 0},
        )
        row = {
            "agent": "hotend",
            "agent_version": "fixture",
            "trial": "temporary",
            "case": "t1-case001",
            "model": args.model,
            "effort": args.effort,
            "model_requests": 3,
            "output_tokens": 3000,
            "budget": 500000,
            "pins": {"data_commit": public.PUBLIC_COMMIT},
            "usage_unread": 0,
            "reportable": False,
            "exception": None,
            "scorer_failed": None,
            "status": "scored",
        }
        public.write_json(
            job / "summary.json",
            [{"label": "NOT REPORTABLE", "pending": [], "mean": 0}],
        )
        (job / "results.jsonl").write_text(json.dumps(row))
        result = runner.check(args, job)
        self.assertFalse(result["reportable"])
        self.assertEqual(result["reviews"], 0)
        self.assertEqual(result["cases"], 1)
        self.assertNotIn("mean", result)
        self.assertNotIn("case001", json.dumps(result))
        for invalid in (
            {"reportable": True},
            {"status": "pending"},
            {"pins": {"data_commit": "wrong"}},
        ):
            (job / "results.jsonl").write_text(json.dumps({**row, **invalid}))
            with self.assertRaises(SystemExit):
                runner.check(args, job)
        public.write_json(
            job / "summary.json", [{"label": "CORE", "pending": [], "mean": 0}]
        )
        (job / "results.jsonl").write_text(json.dumps(row))
        with self.assertRaises(SystemExit):
            runner.check(args, job)


if __name__ == "__main__":
    unittest.main()
