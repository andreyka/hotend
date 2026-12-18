"""Offline invariants for the external comparison, including the recorded evidence."""

import unittest
from pathlib import Path
from types import SimpleNamespace

import numpy as np

from mesh_facts import plate_facts
from orient import LIMIT, place
from report import ARMS, aggregate, load

DATA = Path(__file__).parent / "results"


def box(x, y, z):
    vertices = np.array(
        [
            [0, 0, 0],
            [x, 0, 0],
            [x, y, 0],
            [0, y, 0],
            [0, 0, z],
            [x, 0, z],
            [x, y, z],
            [0, y, z],
        ],
        dtype=float,
    )
    triangles = np.array(
        [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ]
    )
    return SimpleNamespace(vertices=vertices, triangles=triangles)


class EvaluationTests(unittest.TestCase):
    def test_preserves_rigid_geometry_and_measures_contact(self):
        shape = box(10, 10, 10)
        v, info = place(shape)
        self.assertTrue(info["fits"])
        np.testing.assert_allclose(v.min(axis=0), [123, 123, 0])
        np.testing.assert_allclose(v.max(axis=0), [133, 133, 10])
        facts = plate_facts(v, shape.triangles, info["measures"], LIMIT)
        self.assertEqual(facts["total_contact_mm2"], 100)
        self.assertEqual(facts["pieces"][0]["contact_perimeter_mm"], 40)
        self.assertEqual(facts["pieces"][0]["overhang_mm2"], 0)
        self.assertIsNone(facts["pieces"][0]["min_wall_mm"])

    def test_large_part_is_never_resized(self):
        v, info = place(box(300, 300, 300))
        self.assertFalse(info["fits"])
        np.testing.assert_allclose(np.ptp(v, axis=0), [300] * 3)

    def test_refused_output_in_costs_and_unknown_is_not_zero(self):
        row = {
            arm: dict(
                generated=True, verdict="sliced", grams=1, time_s=60, support_moves=0
            )
            for arm in ARMS
        }
        row["planned"]["verdict"] = "refused"
        summary = aggregate([dict(arms=row)])["planned"]
        self.assertEqual(summary["generated"], 1)
        self.assertEqual(summary["accepted"], 0)
        self.assertEqual(summary["grams"], 1)
        self.assertEqual(summary["unsupported_assessed"], 0)
        self.assertIsNone(summary["size_flags"])

    def test_recheck_compares_identical_models_and_only_promotes_verified_slices(self):
        historical = load(DATA / "paired.json")
        fresh = load(DATA / "recheck" / "paired.json")
        self.assertEqual(aggregate(fresh["rows"]), fresh["summary"])
        self.assertEqual(
            [(r["model"], r["source_sha256"]) for r in historical["rows"]],
            [(r["model"], r["source_sha256"]) for r in fresh["rows"]],
        )
        for row in fresh["rows"]:
            if "selection" not in row:
                continue
            self.assertIn(row["selection"]["chosen"], {"planned", "original"})
            self.assertEqual(row["arms"]["planned"]["verdict"], "sliced")
            if row["selection"]["chosen"] == "original":
                self.assertEqual(row["original"]["verdict"], "sliced")
        self.assertGreater(fresh["summary"]["compared"], 0)

    def test_advisory_inspector_keeps_missing_width_unknown(self):
        files = load(DATA / "recheck" / "compat.json")
        original = load(DATA / "compat.json")
        self.assertEqual(len(original), len(files))
        for old, new in zip(original, files, strict=True):
            for key in ("model", "slicer", "sha256", "counts", "layer_markers"):
                self.assertEqual(old[key], new[key])
            scan = new["native"]
            self.assertFalse(scan["incomplete"])
            self.assertEqual(scan["layers"], new["layer_markers"])
            self.assertGreater(scan["part_moves"], 0)
            self.assertIsNotNone(scan["centerline_bounds_mm"])
            if new["slicer"] == "cura":
                self.assertIsNone(scan["spatial"])
                self.assertTrue(scan["notes"])
            else:
                self.assertIsNotNone(scan["spatial"]["model_size_mm"])
                self.assertGreater(scan["spatial"]["first_layer_contact_mm2"], 0)

    def test_same_cases_and_hashes_across_diagnostics(self):
        data = load(DATA / "paired.json")
        self.assertEqual(aggregate(data["rows"]), data["summary"])
        labels = {
            (r["model"], s) for r in data["rows"] for s in ("prusa", "orca", "cura")
        }
        self.assertEqual(len(labels), 60)
        original = load(DATA / "compat.json")
        ids = {(r["model"], r["slicer"]): r["sha256"] for r in original}
        self.assertEqual(set(ids), labels)
        self.assertEqual(len(original), 60)
        for name in ["compat_tags", "compat_arcs"]:
            probe = load(DATA / (name + ".json"))
            self.assertEqual(len(probe), 60)
            self.assertEqual(
                ids, {(r["model"], r["slicer"]): r["sha256"] for r in probe}
            )


if __name__ == "__main__":
    unittest.main()
