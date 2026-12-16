"""Offline launcher tests. Set BENCHCAD_TEST_CHECKOUT to enable v2.1 integration."""

import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

if __package__:
    from .run_core import check_report
else:
    from run_core import check_report

SCRIPT = Path(__file__).with_name("run_core.py")
CHECKOUT = os.environ.get("BENCHCAD_TEST_CHECKOUT")


class LauncherTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.jobs = self.root / "private jobs"
        self.bundle = self.root / "bundle.tar.gz"
        with tarfile.open(self.bundle, "w:gz") as tar:
            contents = b'{"version":"test","source":"offline","commit":"fixture"}'
            info = tarfile.TarInfo("version.json")
            info.size = len(contents)
            tar.addfile(info, io.BytesIO(contents))

    def invoke(self, *args, checkout=None, **env):
        return subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--benchcad",
                str(checkout or self.root / "missing"),
                "--bundle",
                str(self.bundle),
                "--model",
                "openai/test-model",
                "--effort",
                "high",
                "--jobs-dir",
                str(self.jobs),
                "--job-name",
                "offline",
                *args,
            ],
            text=True,
            capture_output=True,
            check=False,
            env={**os.environ, "OPENAI_API_KEY": "", **env},
        )

    def test_invalid_arguments_fail_before_upstream(self):
        for args in (
            ("--job-name", "../existing"),
            ("--model", "provider/unknown"),
            ("--n-concurrent", "0"),
            ("--budget", "100"),
            ("--max-retries", "2"),
            ("--execute",),
            ("--execute-paid", "--dry-run"),
            ("--execute-paid",),
        ):
            with self.subTest(args=args):
                result = self.invoke(*args)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertFalse(self.jobs.exists())

    def test_incomplete_or_mixed_results_are_flagged(self):
        self.jobs.mkdir()
        (self.jobs / "summary.json").write_text('[{"label":"CORE"}]')
        results = self.jobs / "results.jsonl"
        rows = [
            {
                "agent": "hotend",
                "agent_version": "test",
                "case": f"synthetic-{i}",
                "reportable": True,
                "exception": None,
            }
            for i in range(100)
        ]

        def write(records):
            results.write_text("".join(json.dumps(r) + "\n" for r in records))

        for records in (
            rows[:-1],
            rows[:-1] + [rows[0]],
            rows[:-1] + [dict(rows[-1], agent_version="other")],
            rows[:-1] + [dict(rows[-1], reportable=False)],
        ):
            write(records)
            with self.assertRaises(SystemExit):
                check_report(self.jobs)
        write(rows)
        check_report(self.jobs)

    def test_untrusted_checkout_is_never_executed(self):
        fake = self.root / "fake"
        (fake / "own_agent").mkdir(parents=True)
        (fake / "own_agent/benchcad.py").write_text("print('wrong checkout')")
        result = self.invoke(checkout=fake)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("wrong checkout", result.stdout)

    @unittest.skipUnless(CHECKOUT, "Set BENCHCAD_TEST_CHECKOUT to a clean v2.1 clone")
    def test_official_offline_preview(self):
        result = self.invoke(
            checkout=CHECKOUT,
            OPENAI_API_KEY="never-print-test-key",
            BENCHCAD_HARBOR="wrong-harbor",
            BENCHCAD_CACHE="wrong-cache",
            OPENAI_BASE_URL="https://wrong-base",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.jobs.exists())
        for expected in (
            "Dry run only",
            "harbor run",
            "--agent hotend_harbor:HotendAgent",
            "-m openai/test-model",
            "--ak reasoning_effort=high",
            "--max-retries 0",
            "--ae OPENAI_BASE_URL=http://meter:8080/openai/v1",
            "own-agent-tasks-500000",
            "collect.py",
            "summary.json",
            "results.jsonl",
        ):
            self.assertIn(expected, result.stdout)
        for forbidden in (
            "never-print-test-key",
            "wrong-harbor",
            "wrong-cache",
            "wrong-base",
        ):
            self.assertNotIn(forbidden, result.stdout + result.stderr)
        self.jobs.mkdir()
        (self.jobs / "offline").mkdir()
        result = self.invoke("--dry-run", checkout=CHECKOUT)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh job name", result.stderr)


if __name__ == "__main__":
    unittest.main()
