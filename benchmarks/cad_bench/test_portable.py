"""Offline packaging checks. Never run candidate programs in this process."""

import ast
import unittest
from pathlib import Path

if __package__:
    from .portable import render
else:
    from portable import render


SAMPLE = """
from build123d import Box, Pos
PARAMS = {
    "length": {"default": 12.5, "unit": "mm", "provenance": "measured"},
    "count": {"default": 2, "unit": "count", "provenance": "measured"},
    "width": {"default": 3, "unit": "mm", "provenance": "measured"},
}

def body(dims):
    return Box(dims.length, dims["width"], 1)

def build(p, ctx):
    return {str(i): Pos(0, -i * 16, -20) * body(p) for i in range(p.count)}
"""


def packaged_values(script):
    [values] = [
        node.value
        for node in ast.parse(script).body
        if isinstance(node, ast.Assign)
        and ast.unparse(node.targets[0]) == "_hotend_params"
    ]
    return ast.literal_eval(values)


class PortableTests(unittest.TestCase):
    def test_version_values_and_types(self):
        settings = {"count": 3.0, "length": 14.75}
        script = render(SAMPLE, settings)
        values = packaged_values(script)
        self.assertEqual(
            list(values.items()), [("length", 14.75), ("count", 3), ("width", 3.0)]
        )
        self.assertIs(type(values["count"]), int)
        self.assertIs(type(values["width"]), float)
        self.assertEqual(script, render(SAMPLE, dict(reversed(settings.items()))))

    def test_parameter_aliases_and_mapping_access(self):
        script = render(SAMPLE, {})
        self.assertIn("v['length'] if v is _hotend_params else v.length", script)
        self.assertIn("dims['width']", script)
        self.assertIn("v['count'] if v is _hotend_params else v.count", script)
        self.assertIn("Pos(0, -i * 16, -20) * body(p)", script)
        self.assertEqual(script.count("body(p)"), 1)

    def test_invalid_settings(self):
        for params in (
            {"count": 2.5},
            {"width": True},
            {"length": float("inf")},
            {"width": "10"},
            {"extra": 5},
            {"width": {"value": 2}},
        ):
            with self.subTest(params=params), self.assertRaises(ValueError):
                render(SAMPLE, params)

    def test_invalid_source(self):
        for source in (
            "",
            "def build(x, y): pass",
            SAMPLE + "\nPARAMS = {}",
            SAMPLE + "\n_hotend_params = {}",
            "PARAMS = {}",
            SAMPLE + "\n(",
            SAMPLE.replace("12.5", "some_function()"),
        ):
            with self.subTest(source=source), self.assertRaises(ValueError):
                render(source, {})

    def test_never_evaluates_source(self):
        script = render("raise RuntimeError('never run on host')\n" + SAMPLE, {})
        self.assertIn("raise RuntimeError", script)

    def test_known_handwritten_models_package_offline(self):
        fixtures = (
            Path(__file__).resolve().parents[1]
            / "geometry"
            / "cad-trial"
            / "candidates"
        )
        files = sorted(fixtures.glob("*.py"))
        self.assertEqual(len(files), 4)
        for path in files:
            with self.subTest(path=path.name):
                script = render(path.read_text(encoding="utf-8"), {})
                # Parse and compile only. Verify geometry in the separate verifier.
                tree = ast.parse(script, feature_version=(3, 11))
                compile(tree, "final.py", "exec")
                self.assertTrue(packaged_values(script))
                self.assertEqual(ast.unparse(tree.body[-1].targets[0]), "part")
                self.assertEqual(
                    ast.unparse(tree.body[-1].value),
                    "_hotend_collect(build(_hotend_params, None))",
                )


if __name__ == "__main__":
    unittest.main()
