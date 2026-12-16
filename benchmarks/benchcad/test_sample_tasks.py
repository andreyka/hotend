"""Offline checks. Set BENCHCAD_REPO for a full build using its Python environment."""

import hashlib
import json
import os
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path
from types import SimpleNamespace

import check_inputs
import sample_tasks


class SampleTasksTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_input_check_refuses_reportable_or_duplicate_tasks(self):
        row = {"name": "t1-case1", "kind": "part"}
        for reportable in (True, False):
            (self.root / "dataset.json").write_text(
                json.dumps(
                    {
                        "dataset": sample_tasks.DATASET,
                        "reportable": reportable,
                        "n_tasks": 2,
                        "tasks": [row, row],
                    }
                )
            )
            with self.assertRaisesRegex(
                ValueError, "Expected staged" if reportable else "duplicate"
            ):
                check_inputs.check(self.root)

    def test_preserves_existing_outputs(self):
        state = self.root / "keep"
        state.write_text("existing work")
        with self.assertRaisesRegex(SystemExit, "empty destination"):
            sample_tasks.prepare(self.root / "checkout", self.root)
        self.assertEqual(state.read_text(), "existing work")

    def test_rejects_renamed_reference_and_links(self):
        case = self.root / "tests/case"
        (case / "gt").mkdir(parents=True)
        (self.root / "environment").mkdir()
        (self.root / "tests/pins.json").write_text("{}")
        (self.root / "task.toml").write_text("")
        for name in ("gt/object", "expected.json", "case.json"):
            (case / name).write_text(name)
        build = SimpleNamespace(
            sha256=lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
        )
        leak = self.root / "environment/innocuous"
        leak.write_bytes((case / "gt/object").read_bytes())
        with self.assertRaisesRegex(SystemExit, "Unsafe file"):
            sample_tasks.label_example(self.root, build)
        leak.unlink()
        leak.symlink_to(case)
        with self.assertRaisesRegex(SystemExit, "Unsafe file"):
            sample_tasks.label_example(self.root, build)

    @unittest.skipUnless(
        os.getenv("BENCHCAD_REPO"), "Supply the BenchCAD v2.1 checkout"
    )
    def test_all_official_examples(self):
        repo = Path(os.environ["BENCHCAD_REPO"]).resolve()
        subprocess.run(
            [
                repo / ".venv/bin/python",
                "-B",
                sample_tasks.__file__,
                "--benchcad",
                repo,
                "--out",
                self.root,
            ],
            check=True,
        )
        index = json.loads((self.root / "dataset.json").read_text())
        self.assertFalse(index["reportable"])
        self.assertEqual(len(index["tasks"]), 9)
        totals = check_inputs.check(self.root)
        self.assertEqual(totals["checked"], len(index["tasks"]))
        self.assertEqual(totals["check"], "inputs_only")
        self.assertGreater(totals["views"], totals["attachments"])
        for row in index["tasks"]:
            task = self.root / row["name"]
            cfg = tomllib.loads((task / "task.toml").read_text())
            pins = json.loads((task / "tests/pins.json").read_text())
            self.assertEqual(pins["data_commit"], sample_tasks.REVISION)
            self.assertEqual(cfg["task"]["name"], f"{sample_tasks.DATASET}/{task.name}")
            self.assertEqual(cfg["agent"]["allowed_hosts"], ["meter"])
            self.assertEqual(cfg["verifier"]["environment_mode"], "separate")
            self.assertIn("/work/answer.py", (task / "instruction.md").read_text())
            inputs = task / "environment/task"
            self.assertTrue((inputs / "tools.py").is_file())
            self.assertTrue((task / "tests/case/gt").is_dir())
            denied = {"gt", "case.json", "expected.json", "_oracle"}
            self.assertFalse(denied.intersection(p.name for p in inputs.rglob("*")))


if __name__ == "__main__":
    unittest.main()
