"""Test packaging from synthetic data without running model-supplied code."""

import ast
import json
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

if __package__:
    from .artifacts import CONTRACT, export
else:
    from artifacts import CONTRACT, export


POSE = [[0, -1, 0, 12], [1, 0, 0, 9], [0, 0, 1, -4], [0, 0, 0, 1]]
GRAPH = {
    "components": [{"id": "r1", "type": "resistor", "terminals": ["r1.1", "r1.2"]}],
    "nets": [{"id": "A"}, {"id": "B"}],
    "incidences": [["r1.1", "A"], ["r1.2", "B"]],
}


def block(text):
    return "The result\n```json\n" + text + "\n```\n"


def model(path, multiple=False):
    from build123d import Box, Pos
    from hotend_engine.export import write_step

    shapes = [SimpleNamespace(name="plate", shape=Box(7, 5, 3), color="#112233")]
    if multiple:
        shapes.append(
            SimpleNamespace(
                name="cap", shape=Pos(0, 0, 10) * Box(9, 2, 1), color="#01abcd"
            )
        )
    write_step(shapes, path)
    return path


class TestArtifacts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.work = self.root / "work"
        self.work.mkdir()
        self.answer = self.work / "answer.py"
        self.out = self.work / "_hotend_output"
        self.step = self.root / "model.step"

    def no_answer(self, kind, step, text):
        self.assertFalse(export(self.work, kind, step, text))
        self.assertFalse(self.answer.exists())
        self.assertFalse(self.out.exists())

    def test_part_preserves_active_step_only(self):
        self.assertEqual(set(CONTRACT), {"part", "assembly", "ecad"})
        model(self.step, multiple=True)
        self.assertTrue(export(self.work, "part", self.step, "irrelevant text"))
        self.assertEqual((self.out / "model.step").read_bytes(), self.step.read_bytes())
        self.assertNotIn("irrelevant", self.answer.read_text())
        ast.parse(self.answer.read_text())
        self.assertFalse(export(self.work, "ecad", None, json.dumps(GRAPH)))

    def test_assembly_separates_saved_types_preserves_frames_and_instances(self):
        from build123d import import_step

        model(self.step, multiple=True)
        source = self.work / "step_files" / "support.step"
        source.parent.mkdir()
        model(source)
        original = source.read_bytes()
        instances = [
            {"part_id": name, "transform": POSE}
            for name in ("plate", "support", "top", "support")
        ]
        payload = {"instances": instances, "parts": {"top": "cap"}}
        self.assertTrue(
            export(self.work, "assembly", self.step, block(json.dumps(payload)))
        )
        self.assertEqual(
            json.loads((self.out / "instances.json").read_text()), instances
        )
        self.assertEqual(source.read_bytes(), original)
        self.assertFalse((self.out / "support.step").exists())
        self.assertAlmostEqual(import_step(self.out / "plate.step").volume, 105)
        cap = import_step(self.out / "top.step")
        self.assertAlmostEqual(cap.volume, 18)
        self.assertAlmostEqual(cap.bounding_box().min.Z, 9.5)
        ast.parse(self.answer.read_text())

    def test_one_new_type_copies_without_reexport(self):
        response = json.dumps([{"part_id": "plate", "transform": POSE}])
        self.assertTrue(export(self.work, "assembly", model(self.step), response))
        self.assertEqual((self.out / "plate.step").read_bytes(), self.step.read_bytes())

    def test_only_the_complete_final_answer_can_supply_placements(self):
        response = block(json.dumps({"instances": [{"part_id": "plate", "transform": POSE}]}))
        model(self.step)
        for text in (
            None,
            response + "\nPrinter checks block printing the saved version.",
            response + "\nThis is obsolete.",
            response + block("{}"),
        ):
            self.no_answer("assembly", self.step, text)
        self.assertTrue(export(self.work, "assembly", self.step, response))

    def test_supplied_only_needs_no_saved_version(self):
        source = self.work / "step_files" / "base.step"
        source.parent.mkdir()
        model(source)
        response = json.dumps({"instances": [{"part_id": "base", "transform": POSE}]})
        self.assertTrue(export(self.work, "assembly", None, response))
        self.assertEqual([p.name for p in self.out.iterdir()], ["instances.json"])

    def test_missing_or_malformed_assembly_and_links_are_refused(self):
        self.no_answer("part", None, "No STEP.")
        self.no_answer("assembly", None, "{}")
        self.no_answer("assembly", None, '{"instances":[]}')
        bad = [[-1, 0, 0, 0], *POSE[1:]]
        for pid, matrix in (
            ("../bad", POSE),
            ("absent", POSE),
            ("plate", bad),
            ("plate", POSE[:2]),
            ("plate", [[1e309] * 4] * 4),
        ):
            self.no_answer(
                "assembly", None, json.dumps([{"part_id": pid, "transform": matrix}])
            )
        model(self.step)
        source = self.work / "step_files" / "plate.step"
        source.parent.mkdir()
        source.symlink_to(self.step)
        self.no_answer("part", source, "")
        self.no_answer(
            "assembly", self.step, json.dumps([{"part_id": "plate", "transform": POSE}])
        )

    def test_graph_is_inert_data(self):
        hostile = "'; raise RuntimeError('Do not execute'); #"
        graph = dict(GRAPH, extra=hostile)
        self.assertTrue(export(self.work, "ecad", None, block(json.dumps(graph))))
        self.assertEqual(json.loads((self.out / "graph.json").read_text()), graph)
        self.assertNotIn(hostile, self.answer.read_text())
        ast.parse(self.answer.read_text())

    def test_no_recovery_from_invalid_final_graph(self):
        earlier = block(json.dumps(GRAPH))
        for bad in (
            "",
            "{}",
            "[]",
            "}",
            "raise ValueError()",
            '{"a": 1, "a": 2}',
            json.dumps(dict(GRAPH, extra=float("nan"))),
            json.dumps(
                dict(GRAPH, components=[{"id": "r1", "terminals": ["r1.1", "r1.2"]}])
            ),
            json.dumps(dict(GRAPH, incidences=[["r1.1", "A"], ["r1.1", "A"]])),
            json.dumps(dict(GRAPH, incidences=[["missing", "B"]])),
            json.dumps(dict(GRAPH, incidences=[["r1.1", "A"], ["r1.1", "B"]])),
        ):
            self.no_answer("ecad", None, earlier + block(bad))
        self.no_answer("ecad", None, earlier + "Incomplete final reply")
