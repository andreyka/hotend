"""Offline CADGenBench input checks. Run with the benchmark-only environment."""

import json
import os
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import patch

from PIL import Image

if __package__:
    from . import inputs
else:
    import inputs

DATASET = os.getenv("CADGENBENCH_TEST_INPUTS")


class TestInputs(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.fixture = self.root / "fixture"
        self.fixture.mkdir()

    def metadata(self, **fields):
        data = {
            "description": "Model this part.",
            "input_type": "text+image",
            "input_files": ["input.png"],
            **fields,
        }
        (self.fixture / "description.yaml").write_text(json.dumps(data))

    def image(self, name):
        path = self.fixture / name
        path.parent.mkdir(exist_ok=True)
        Image.new("RGB", (12, 8)).save(path)
        return path

    def editing(self, brief="Widen the hole."):
        self.metadata(
            description=brief,
            task_type="editing",
            input_type="text+step",
            input_files=["input.step"],
        )
        (self.fixture / "edit_description.txt").write_text(brief)
        for name in ("front", "right", "top", "iso"):
            self.image(f"renders/{name}.png")
        from build123d import Box, Cylinder, Pos, export_step

        shape = Pos(5, 4, 3) * (Box(10, 10, 4) - Cylinder(1, 10))
        export_step(shape, self.fixture / "input.step")

    def test_public_drawings_in_declared_order(self):
        a, b = self.image("input2.png"), self.image("input.png")
        self.metadata(input_files=[a.name, b.name], private="not for the model")
        self.image("reference.png")
        (self.fixture / "solution.txt").write_text("not for the model")
        result = inputs.packet(self.fixture)
        self.assertEqual(result["images"], [str(a), str(b)])
        self.assertEqual(result["task_type"], "generation")
        self.assertNotIn("not for the model", json.dumps(result))
        self.assertNotIn(str(self.root), result["prompt"])
        self.assertIn("Model this part.", result["prompt"])
        self.assertIn("final saved STEP", result["prompt"])

    def test_edits_have_views_and_positioned_starting_geometry(self):
        self.editing()
        result = inputs.packet(self.fixture)
        self.assertEqual(result["task_type"], "editing")
        self.assertTrue(result["valid_source"])
        self.assertEqual(
            [Path(p).stem for p in result["images"]], ["iso", "front", "top", "right"]
        )
        prompt = result["prompt"]
        self.assertEqual(prompt.count("Widen the hole."), 1)
        self.assertIn("min 0,-1,1 max 10,9,5 size 10,10,4", prompt)
        self.assertIn("inner 2 5,4,1 5,4,5 360", prompt)
        self.assertIn("final saved STEP", prompt)
        self.assertNotIn(str(self.root), prompt)

    def test_reject_unexpected_paths_and_modality(self):
        self.image("input.png")
        self.image("reference.png")
        for files in (["../input.png"], ["reference.png"], ["input.png"] * 2, []):
            self.metadata(input_files=files)
            with self.assertRaises(ValueError):
                inputs.packet(self.fixture)
        self.metadata(task_type="editing")
        with self.assertRaises(ValueError):
            inputs.packet(self.fixture)
        self.metadata(input_files=["input2.png"])
        (self.fixture / "input2.png").symlink_to(self.fixture / "input.png")
        with self.assertRaises(ValueError):
            inputs.packet(self.fixture)

    def test_symlinked_render_directory_is_refused(self):
        self.editing()
        renders = self.fixture / "renders"
        renders.rename(self.root / "other")
        renders.symlink_to(self.root / "other")
        with self.assertRaises(ValueError):
            inputs.describe(self.fixture)

    def test_budget_preserves_user_text_and_complete_measurements(self):
        self.editing()
        (self.fixture / "edit_description.txt").write_text(
            "Keep every other dimension."
        )
        full = inputs.packet(self.fixture)["prompt"]
        self.assertIn("Keep every other dimension.", full)
        limit = len(full.encode()) - 40
        with patch.object(inputs, "PROMPT_BYTES", limit):
            partial = inputs.packet(self.fixture)["prompt"]
        self.assertLessEqual(len(partial.encode()), limit)
        self.assertTrue(full.startswith(partial.rsplit("\n", 1)[0]))
        self.assertIn("Smaller faces omitted", partial)
        self.metadata(description="\N{MICRO SIGN}" * inputs.PROMPT_BYTES)
        self.image("input.png")
        with self.assertRaises(ValueError):
            inputs.packet(self.fixture)

    @unittest.skipUnless(DATASET, "Set CADGENBENCH_TEST_INPUTS for all public fixtures")
    def test_public_dataset(self):
        types = Counter()
        image_count = 0
        for fixture in sorted(Path(DATASET).glob("[0-9]*")):
            entry = inputs.packet(fixture)
            types[entry["task_type"]] += 1
            self.assertLessEqual(len(entry["prompt"].encode()), inputs.PROMPT_BYTES)
            self.assertTrue(1 <= len(entry["images"]) <= 4)
            for path in entry["images"]:
                with Image.open(path) as im:
                    im.verify()
                image_count += 1
        self.assertEqual(types, {"generation": 49, "editing": 32})
        self.assertEqual(image_count, 180)
