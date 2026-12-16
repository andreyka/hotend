"""Local archive tests. No credentials, network access or real submissions."""

import hashlib
import json
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import pack


class ArchiveTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tasks = {str(i): "generation" for i in range(100, 181)}

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.run = self.root / "run"
        self.run.mkdir()
        self.meta = self.root / "meta.json"
        self.out = self.root / "submission.zip"
        self.draft = {
            "submitter_name": "Example",
            "submission_name": "Draft",
            "agent_url": None,
            "notes": "Local\nexample",
            "agree_to_publish": False,
        }
        self.meta.write_text(json.dumps(self.draft))

    def build(self, mode="live"):
        # Unit-test only the archive boundary with synthetic meter records and
        # two different byte strings. The actual validity gate is tested below.
        (self.run / "run.json").write_text(json.dumps({"mode": mode}))
        candidates = {"100": "output.step", "101": "output.stp"}
        for name in self.tasks:
            folder = self.run / name
            folder.mkdir()
            digest = None
            if name in candidates:
                (folder / candidates[name]).write_bytes(name.encode())
                digest = hashlib.sha256(name.encode()).hexdigest()
            (folder / "completed.json").write_text(
                json.dumps({"mode": mode, "step_sha256": digest})
            )
            (folder / "meter").mkdir()
            (folder / "meter/usage.json").write_text(
                json.dumps(
                    {
                        "generation_requests": 1,
                        "usage_unread": 0,
                        "upstreams": {"openai": "https://api.openai.com"},
                    }
                )
            )
            (folder / "result.json").write_text("Private trace")

    def check(self):
        with patch.object(pack, "validate_step", return_value={"status": "valid"}):
            return pack.preflight(self.run, self.tasks)

    def test_missing_cases_preserved_and_private_files_excluded(self):
        self.build()
        report = self.check()
        self.assertEqual((report["n_valid"], report["n_missing"]), (2, 79))
        self.assertFalse(pack.package(self.run, report, self.meta, self.out))
        with zipfile.ZipFile(self.out) as z:
            self.assertEqual(
                set(z.namelist()),
                {f"{k}/" for k in self.tasks}
                | {"meta.json", "100/output.step", "101/output.stp"},
            )
            self.assertEqual(z.read("100/output.step"), b"100")
            self.assertEqual(
                json.loads(z.read("meta.json")), dict(self.draft, notes="Local example")
            )

    def test_consent_never_inferred_or_coerced(self):
        for override in (
            {"agree_to_publish": 1},
            {"agree_to_publish": "true"},
            {"submitter_name": " "},
            {"notes": "x" * 501},
            {"key": "secret"},
        ):
            self.meta.write_text(json.dumps(self.draft | override))
            with self.assertRaises(ValueError):
                pack.metadata(self.meta)
        self.meta.write_text('{"agree_to_publish":false,"agree_to_publish":true}')
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            pack.metadata(self.meta)

    def test_rejects_stub_and_changed_mode_with_stub_meter(self):
        self.build("stub")
        with self.assertRaisesRegex(ValueError, "Simulated"):
            pack.package(self.run, self.check(), self.meta, self.out)
        (self.run / "run.json").write_text('{"mode":"live"}')
        with self.assertRaisesRegex(ValueError, "completion"):
            pack.package(self.run, self.check(), self.meta, self.out)
        self.assertFalse(self.out.exists())

    def test_missing_output_still_needs_completion_and_usage(self):
        self.build()
        folder = self.run / "180"
        seal = folder / "completed.json"
        seal.unlink()
        report = self.check()
        self.assertEqual(report["n_missing"], 79)
        with self.assertRaisesRegex(ValueError, "completed.json"):
            pack.package(self.run, report, self.meta, self.out)
        seal.write_text('{"mode":"live","step_sha256":"old"}')
        with self.assertRaisesRegex(ValueError, "completion"):
            pack.package(self.run, report, self.meta, self.out)
        seal.write_text('{"mode":"live","step_sha256":null}')
        (folder / "meter/usage.json").write_text(
            '{"upstreams":{"openai":"http://stub"},"usage_unread":0,"generation_requests":1}'
        )
        with self.assertRaisesRegex(ValueError, "usage evidence"):
            pack.package(self.run, self.check(), self.meta, self.out)
        self.assertFalse(self.out.exists())

    def test_candidate_edited_before_preflight_breaks_completion_receipt(self):
        self.build()
        (self.run / "100/output.step").write_text("changed")
        report = self.check()
        self.assertEqual(report["n_valid"], 2)
        with self.assertRaisesRegex(ValueError, "completion"):
            pack.package(self.run, report, self.meta, self.out)
        self.assertFalse(self.out.exists())

    def test_rejects_changed_repeated_and_linked_candidates(self):
        self.build()
        report = self.check()
        step = self.run / "101/output.stp"
        step.write_text("100")
        with self.assertRaisesRegex(ValueError, "changed"):
            pack.package(self.run, report, self.meta, self.out)
        with self.assertRaisesRegex(ValueError, "repeated"):
            pack.package(self.run, self.check(), self.meta, self.out)
        step.unlink()
        step.symlink_to(self.meta)
        with self.assertRaisesRegex(ValueError, "Unsafe"):
            self.check()
        self.assertFalse(self.out.exists())

    @unittest.skipUnless(
        os.getenv("CADGENBENCH_DATA"), "Supply the public CADGenBench inputs"
    )
    def test_public_inputs_and_official_gate(self):
        from build123d import Box, export_step

        tasks = pack.fixtures(Path(os.environ["CADGENBENCH_DATA"]))
        self.assertEqual(len(tasks), 81)
        self.assertEqual(list(tasks.values()).count("editing"), 32)
        step = self.root / "block.step"
        export_step(Box(20, 20, 10), step)
        verdict = pack.validate_step(step)
        self.assertEqual(verdict["status"], "valid")
        self.assertTrue(verdict["watertight"])
        step.write_bytes(b"")
        self.assertEqual(pack.validate_step(step)["status"], "invalid")


if __name__ == "__main__":
    unittest.main()
