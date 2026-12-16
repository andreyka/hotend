"""ATIF tests are independent of Core data, Docker and API access."""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

if __package__:
    from .hotend_trace import write_trace
else:
    from hotend_trace import write_trace


class TraceTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.logs = Path(work.name)
        self.record = {
            "project": "project",
            "run_id": "design",
            "transcript": [
                {"role": "user", "run_id": "design", "at_ms": 1, "text": "A block"},
                {"role": "assistant", "run_id": "design", "at_ms": 4, "text": "Saved."},
                {
                    "role": "reviewer",
                    "run_id": "fix",
                    "at_ms": 6,
                    "text": "Check size.",
                },
                {
                    "role": "assistant",
                    "run_id": "fix",
                    "at_ms": 8,
                    "text": "Corrected.",
                },
                {
                    "role": "review_note",
                    "run_id": "cycle",
                    "at_ms": 10,
                    "text": "Reviewed.",
                },
            ],
            "events": [
                {"event": {"type": "thinking", "text": "exclude_hidden_text"}},
                {
                    "event": {
                        "type": "tool_start",
                        "name": "write_model_code",
                        "tool_call_id": "a",
                        "args": {"code": "model"},
                    }
                },
                {
                    "event": {
                        "type": "tool_start",
                        "name": "render_views",
                        "tool_call_id": "b",
                        "auto": True,
                        "args_omitted": True,
                    }
                },
                {
                    "event": {
                        "type": "tool_end",
                        "name": "render_views",
                        "tool_call_id": "b",
                        "summary": "views",
                    }
                },
                {
                    "event": {
                        "type": "tool_end",
                        "name": "write_model_code",
                        "tool_call_id": "a",
                        "summary": "saved",
                    }
                },
                {"kind": "finished", "stop_reason": "done"},
            ],
            "audit": [
                {
                    "kind": "tool",
                    "run_id": "design",
                    "id": 1,
                    "name": "write_model_code",
                    "detail": {},
                    "at_ms": 2,
                    "outcome": "ok",
                },
                {"kind": "agent", "run_id": "design", "at_ms": 4, "outcome": "done"},
                {
                    "kind": "review",
                    "run_id": "r",
                    "at_ms": 5,
                    "outcome": "ok",
                    "detail": {"verdict": "findings", "findings": []},
                },
                {
                    "kind": "tool",
                    "run_id": "fix",
                    "id": 4,
                    "at_ms": 7,
                    "outcome": "ok",
                    "name": "write_model_code",
                    "args_sha256": "hash",
                    "detail": {},
                },
                {"kind": "agent", "run_id": "fix", "at_ms": 8, "outcome": "done"},
                {
                    "kind": "egress",
                    "run_id": "fix",
                    "detail": {"headers": "exclude_headers"},
                },
            ],
            "usage": {"input_tokens": 100, "output_tokens": 50},
            "review": {"summary": {"input_tokens": 200, "output_tokens": 80}},
        }

    def render(self):
        (self.logs / "result.json").write_text(json.dumps(self.record))
        write_trace(self.logs, "0.1.3+test", "openai/test")
        trace = self.logs / "trajectory.json"
        self.assertEqual(trace.stat().st_mode & 0o077, 0)
        return json.loads(trace.read_text())

    def test_turns_corrections_and_totals(self):
        trace = self.render()
        self.assertNotIn("exclude_", json.dumps(trace))
        steps = trace["steps"]
        self.assertEqual(
            [s["extra"]["role"] for s in steps],
            ["user", "designer", "review", "reviewer", "correction", "review_note"],
        )
        self.assertEqual(
            trace["final_metrics"],
            {
                "total_steps": 6,
                "total_prompt_tokens": 300,
                "total_completion_tokens": 130,
            },
        )
        calls = [call for step in steps for call in step.get("tool_calls", [])]
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0]["arguments"], {"code": "model"})
        self.assertTrue(calls[1]["extra"]["auto"])
        self.assertEqual(calls[2]["extra"]["args_sha256"], "hash")
        observations = steps[1]["observation"]["results"]
        self.assertEqual(observations[0]["source_call_id"], calls[1]["tool_call_id"])

    def test_incomplete_turn_and_legacy_trace(self):
        self.record = {
            "project": "p",
            "events": self.record["events"][:2],
            "usage": None,
        }
        trace = self.render()
        self.assertEqual(trace["session_id"], "p")
        self.assertEqual(len(trace["steps"]), 1)
        self.assertEqual(len(trace["steps"][0]["tool_calls"]), 1)
        self.assertNotIn("observation", trace["steps"][0])
        self.assertEqual(trace["final_metrics"], {"total_steps": 1})

    def test_refusals_in_a_correction_without_a_reply(self):
        self.record["transcript"].pop(3)
        self.record["audit"].append(
            {
                "kind": "tool",
                "run_id": "fix",
                "id": 5,
                "at_ms": 8,
                "outcome": "refused",
                "name": "(refused calls)",
                "detail": {"count": 2},
            }
        )
        correction = self.render()["steps"][4]
        self.assertEqual(correction["message"], "")
        ids = [call["tool_call_id"] for call in correction["tool_calls"]]
        self.assertEqual(len(set(ids)), 3)
        self.assertEqual(
            ids,
            [
                result["source_call_id"]
                for result in correction["observation"]["results"]
            ],
        )

    @unittest.skipUnless(
        importlib.util.find_spec("harbor"), "Run in Harbor 0.20 environment"
    )
    def test_harbor_schema(self):
        from harbor.models.trajectories.trajectory import Trajectory

        trajectory = Trajectory.model_validate(self.render())
        self.assertEqual(trajectory.schema_version, "ATIF-v1.7")


if __name__ == "__main__":
    unittest.main()
