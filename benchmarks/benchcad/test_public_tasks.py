"""Offline Public-set guards. Tests use temporary fixtures, never gated data."""

import hashlib
import json
import os
import runpy
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

if __package__:
    from . import public_tasks as public
else:
    import public_tasks as public


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class PublicTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_wrong_dataset_even_if_self_consistent(self):
        meta = self.root / "dataset.json"
        for name in ("benchcad-2.0-core", "benchcad-2.0-public", "examples"):
            public.write_json(
                meta,
                {
                    "name": name,
                    "version": "1.0",
                    "n_cases": 100,
                    "scorer_digest": "test",
                },
            )
            (self.root / "MANIFEST.sha256").write_text(
                f"{digest(meta)}  dataset.json\n"
            )
            with self.assertRaisesRegex(SystemExit, "pinned"):
                public.verify_public(self.root, "test")
        with self.assertRaisesRegex(SystemExit, "pinned"):
            public._blob(self.root, "MANIFEST.sha256")

    def test_manifest_rejects_changes_missing_files_links_and_extras(self):
        case = self.root / "task1/cases/case001"
        case.mkdir(parents=True)
        meta = case / "case.json"
        meta.write_text("{}")
        line = f"{digest(meta)}  task1/cases/case001/case.json\n"

        def verify():
            return public._verify_files(self.root, line)

        self.assertEqual(verify(), ["task1/case001"])
        meta.write_text("[]")
        with self.assertRaisesRegex(SystemExit, "SHA-256"):
            verify()
        meta.unlink()
        with self.assertRaisesRegex(SystemExit, "Missing"):
            verify()
        copy = self.root / "other"
        copy.write_text("{}")
        meta.symlink_to(copy)
        with self.assertRaisesRegex(SystemExit, "linked"):
            verify()
        meta.unlink()
        meta.write_text("{}")
        (case / "brief.txt").write_text("unexpected")
        with self.assertRaisesRegex(SystemExit, "Unexpected"):
            verify()

    def test_subset_only_from_verified_list(self):
        names = ["task1/case001", "task2/case002"]
        self.assertEqual(public.select_cases(names, None), names)
        self.assertEqual(public.select_cases(names, names[1]), names[1:])
        for invalid in ["", "../case", "task2/case999", f"{names[0]},{names[0]}"]:
            with self.assertRaises(SystemExit):
                public.select_cases(names, invalid)

    def test_output_never_overwrites_data(self):
        with self.assertRaisesRegex(SystemExit, "empty directory"):
            public.prepare(self.root / "checkout", self.root, self.root / "tasks")

    def fixture(self, pins):
        (self.root / "tests/case/gt").mkdir(parents=True)
        (self.root / "tests/case/gt/ref").write_text("private")
        (self.root / "environment").mkdir()
        public.write_json(self.root / "tests/pins.json", pins)
        (self.root / "task.toml").write_text('name = "benchcad-2.1-core/test"')

    def test_leak_and_link_are_rejected(self):
        self.fixture({})
        agent = self.root / "environment"
        leak = agent / "renamed"
        leak.write_text("private")
        with self.assertRaisesRegex(SystemExit, "reference"):
            public._label(self.root, SimpleNamespace(sha256=digest))
        leak.unlink()
        leak.symlink_to(self.root / "tests")
        with self.assertRaisesRegex(SystemExit, "reference"):
            public._label(self.root, SimpleNamespace(sha256=digest))

    @unittest.skipUnless(os.getenv("BENCHCAD_REPO"), "Supply the v2.1 checkout")
    def test_official_collector_refuses_public_even_at_matching_budget(self):
        repo = Path(os.environ["BENCHCAD_REPO"]).resolve()
        public.check_checkout(repo)
        collect = runpy.run_path(str(repo / "own_agent/collect.py"))
        self.fixture(collect["STANDARD_PINS"])
        public._label(self.root, SimpleNamespace(sha256=digest))
        pins = json.loads((self.root / "tests/pins.json").read_text())
        self.assertEqual(pins["data_repo"], public.PUBLIC_REPO)
        self.assertEqual(pins["data_commit"], public.PUBLIC_COMMIT)
        self.assertFalse(pins["reportable"])
        self.assertIn(public.DATASET, (self.root / "task.toml").read_text())
        (self.root / "verifier").mkdir()
        (self.root / "artifacts/meter").mkdir(parents=True)
        public.write_json(self.root / "result.json", {"task_name": "fixture"})
        public.write_json(self.root / "verifier/detail.json", {"pins": pins})
        public.write_json(self.root / "verifier/reward.json", {"reward": 0})
        public.write_json(
            self.root / "artifacts/manifest.json", [{"source": "/work", "status": "ok"}]
        )
        public.write_json(
            self.root / "artifacts/meter/usage.json",
            {"upstreams": collect["STANDARD_UPSTREAMS"], "budget": 500000},
        )
        row = collect["row"](self.root)
        self.assertEqual(row["status"], "scored")
        self.assertFalse(row["reportable"])


if __name__ == "__main__":
    unittest.main()
