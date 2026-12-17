"""Input handling and independent meter checks, no provider or Core dataset."""

import http.client
import json
import os
import runpy
import subprocess
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from artifacts import export
from run_examples import example_status, example_stub
from sample_tasks import REVISION, check_checkout
from worker import contract, image_paths, pictures, submission_text


class ProtocolTests(unittest.TestCase):
    def test_legacy_circuit_stays_pending_and_other_failures_are_not_hidden(self):
        row = {
            "kind": "ecad",
            "status": "pending",
            "why": "T6 not in position mode (legacy)",
            "case": "fixture",
        }
        detail = {
            **row,
            "answer_rc": 0,
            "artifact": "pred_graph.json",
            "pins": {
                "data_repo": "BenchCAD-org/benchcad-2-main/examples",
                "data_commit": REVISION,
            },
            "score": {"status": "ok", "correspondence_mode": "legacy"},
        }
        self.assertEqual(example_status(row, detail), "pending_legacy")
        for changes in (
            {"pins": {}},
            {"answer_rc": 1},
            {"why": "scorer failed"},
            {"score": {"status": "invalid_prediction"}},
        ):
            with self.assertRaises(ValueError):
                example_status(row, {**detail, **changes})

    def test_output_requires_the_same_revision_even_when_no_step_is_needed(self):
        for version in (None, 2):
            record = {"version": version, "text": '{"instances":[]}'}
            self.assertEqual(submission_text(record), "")
            self.assertEqual(submission_text(dict(record, answer_version=1)), "")
            record["answer_version"] = version
            self.assertEqual(submission_text(record), record["text"])
            self.assertEqual(submission_text(dict(record, text=None)), "")

    def test_file_contract_only(self):
        for label, kind in (
            ("solid", "part"),
            ("graph dict", "ecad"),
            ("submit_assembly", "assembly"),
        ):
            self.assertEqual(contract("submit_assembly\nYour answer is " + label), kind)
        with self.assertRaises(ValueError):
            contract("Your answer is an unsupported file.")

    def test_no_path_traversal_or_links(self):
        with tempfile.TemporaryDirectory() as d:
            work = Path(d) / "work"
            work.mkdir()
            hidden = Path(d) / "hidden.png"
            hidden.write_bytes(b"")
            (work / "alias.png").symlink_to(hidden)
            for name in ("alias.png", "../hidden.png", str(hidden), "missing.png"):
                with self.assertRaises(ValueError):
                    image_paths(work, f"The input images: {name}.")

    @unittest.skipUnless(
        os.getenv("BENCHCAD_REPO"), "Set BENCHCAD_REPO to the pinned checkout"
    )
    def test_public_circuit_contracts_round_trip(self):
        root = Path(os.environ["BENCHCAD_REPO"])
        check_checkout(root)
        schema = runpy.run_path(str(root / "envs/common/ecad_graph/schema.py"))
        stub = runpy.run_path(str(Path(__file__).parent / "stub/stub_api.py"))
        schema["validate"](stub["ANSWER"])
        graph = {
            "schema": schema["POSITION_SCHEMA_VERSION"],
            "coordinate_reference": schema["COORDINATE_REFERENCE"],
            "components": [
                {
                    "id": "c",
                    "type": "capacitor",
                    "center": [0.32, 0.5],
                    "terminals": ["a", "b"],
                }
            ],
            "nets": [{"id": "x"}],
            "incidences": [["a", "x"]],
            "terminals": [
                {"id": name, "parent_component": "c", "relative_position": [x, 0.0]}
                for name, x in (("a", -0.4), ("b", 0.4))
            ],
        }
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            self.assertTrue(export(work, "ecad", None, json.dumps(graph)))
            saved = json.loads((work / "_hotend_output/graph.json").read_text())
            schema["validate"](saved)
            self.assertEqual(graph, saved)

    @unittest.skipUnless(os.getenv("BENCHCAD_REPO"), "Supply the v2.1 checkout")
    def test_bundled_graph_with_actual_legacy_scorer(self):
        root = Path(os.environ["BENCHCAD_REPO"])
        check_checkout(root)
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp)
            (out / "tmp").mkdir()
            folder = example_stub(out)
            self.assertIn(
                "ENV STUB_GRAPH_FORMAT=legacy", (folder / "Dockerfile").read_text()
            )
            with patch.dict(os.environ, STUB_GRAPH_FORMAT="legacy"):
                stub = runpy.run_path(str(folder / "stub_api.py"))
            candidate = out / "pred_graph.json"
            candidate.write_text(json.dumps(stub["ANSWER"]))
            subprocess.run(
                [
                    root / ".venv/bin/python",
                    "-B",
                    "-c",
                    """
import sys
from pathlib import Path
from envs.verifiers.ecad import score
cases = list(Path("examples/task6/cases").glob("case*"))
assert len(cases) == 2
for case in cases:
    result = score(case, Path(sys.argv[1]))
    assert result["status"] == "ok" and result["correspondence_mode"] == "legacy"
""",
                    candidate,
                ],
                cwd=root,
                check=True,
            )

    def test_every_view_survives_grouping(self):
        from PIL import Image

        with tempfile.TemporaryDirectory() as d:
            dest = Path(d)
            paths = [dest / f"{i}.png" for i in range(15)]
            for i, p in enumerate(paths):
                Image.new("RGB", (15, 15), (i, 0, 0)).save(p)
            self.assertEqual(pictures(paths[:4], dest), paths[:4])
            sheets = pictures(paths, dest)
            self.assertEqual(len(sheets), 4)
            colors = set()
            for path in sheets:
                with Image.open(path) as img:
                    colors.update(c for _, c in img.getcolors())
            self.assertTrue({(i, 0, 0) for i in range(15)} <= colors)


@unittest.skipUnless(
    os.getenv("BENCHCAD_REPO"), "Set BENCHCAD_REPO to the pinned checkout"
)
class MeterTests(unittest.TestCase):
    def serve(self, handler):
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        return server.server_port

    def test_gemini_stream_and_reviewer_include_thought_tokens(self):
        root = Path(os.environ["BENCHCAD_REPO"])
        check_checkout(root)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        directory = Path(tmp.name)
        with patch.dict(
            os.environ, {"STUB_DIR": tmp.name, "STUB_OUTPUT_TOKENS": "1000"}, clear=True
        ):
            stub = runpy.run_path(str(Path(__file__).parent / "stub/stub_api.py"))
            port = self.serve(stub["Handler"])
            os.environ.update(
                METER_DIR=str(directory / "meter"),
                METER_BUDGET="2000",
                METER_UPSTREAM_GEMINI=f"http://127.0.0.1:{port}",
            )
            (directory / "meter").mkdir()
            module = runpy.run_path(
                str(root / "own_agent/template/environment/meter/meter.py")
            )
            meter = self.serve(module["Handler"])
            for designer, expected in ((True, 200), (False, 200), (True, 400)):
                body = {"contents": [], "generationConfig": {"maxOutputTokens": 1000}}
                if designer:
                    body["tools"] = [
                        {"functionDeclarations": [{"name": "write_model_code"}]}
                    ]
                method = (
                    "streamGenerateContent?alt=sse" if designer else "generateContent"
                )
                conn = http.client.HTTPConnection("127.0.0.1", meter, timeout=10)
                try:
                    conn.request(
                        "POST",
                        "/gemini/v1beta/models/gemini-4-neon:" + method,
                        json.dumps(body),
                        {
                            "x-goog-api-key": "hotend-offline",
                            "Content-Type": "application/json",
                        },
                    )
                    with conn.getresponse() as response:
                        response.read()
                        self.assertEqual(response.status, expected)
                finally:
                    conn.close()
            usage = json.loads((directory / "meter/usage.json").read_text())
            self.assertEqual(usage["output_tokens"], 2000)
            self.assertEqual(usage["usage_unread"], 0)
            self.assertEqual(usage["refused"], 1)
            calls = (directory / "requests.jsonl").read_text().splitlines()
            self.assertEqual(
                [json.loads(row)["role"] for row in calls], ["designer", "reviewer"]
            )

    def test_reviewer_spends_same_budget_as_designer(self):
        root = Path(os.environ["BENCHCAD_REPO"])
        check_checkout(root)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        directory = Path(tmp.name)
        with patch.dict(
            os.environ, {"STUB_DIR": tmp.name, "STUB_OUTPUT_TOKENS": "1000"}, clear=True
        ):
            stub = runpy.run_path(str(Path(__file__).parent / "stub/stub_api.py"))
            port = self.serve(stub["Handler"])
            os.environ.update(
                METER_DIR=str(directory / "meter"),
                METER_BUDGET="2000",
                METER_UPSTREAM_OPENAI=f"http://127.0.0.1:{port}",
            )
            (directory / "meter").mkdir()
            module = runpy.run_path(
                str(root / "own_agent/template/environment/meter/meter.py")
            )
            meter = self.serve(module["Handler"])
            for designer, expected in ((True, 200), (False, 200), (True, 400)):
                request = {
                    "model": "offline",
                    "input": [],
                    "stream": True,
                    "max_output_tokens": 1000,
                }
                if designer:
                    request["tools"] = [{"name": "write_model_code"}]
                conn = http.client.HTTPConnection("127.0.0.1", meter, timeout=10)
                try:
                    conn.request(
                        "POST",
                        "/openai/v1/responses",
                        json.dumps(request),
                        {
                            "Authorization": "Bearer hotend-offline",
                            "Content-Type": "application/json",
                        },
                    )
                    with conn.getresponse() as response:
                        response.read()
                        self.assertEqual(response.status, expected)
                finally:
                    conn.close()
            usage = json.loads((directory / "meter/usage.json").read_text())
            self.assertEqual(usage["output_tokens"], 2000)
            self.assertEqual(usage["usage_unread"], 0)
            self.assertEqual(usage["refused"], 1)
            rows = (directory / "requests.jsonl").read_text().splitlines()
            self.assertEqual(
                [json.loads(row)["role"] for row in rows], ["designer", "reviewer"]
            )


if __name__ == "__main__":
    unittest.main()
