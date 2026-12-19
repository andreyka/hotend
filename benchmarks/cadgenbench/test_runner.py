"""Exercise the runner boundaries without a daemon, provider, or dataset."""

import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import run
from case import edited_version, held_for_checks


class RunnerTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.out = Path(root.name)
        (self.out / "run").mkdir()
        self.args = [
            "run.py",
            "--data",
            str(self.out / "data"),
            "--out",
            str(self.out / "new"),
        ]

    def test_parallelism_respects_host_and_requested_ceiling(self):
        self.assertEqual(run.parallelism(8, 32, 32 << 30), 3)
        self.assertEqual(run.parallelism(8, 5, 128 << 30), 2)
        self.assertEqual(run.parallelism(8, 1, 0), 1)
        self.assertEqual(run.parallelism(2, 32, 128 << 30), 2)
        with patch.object(subprocess, "check_output", side_effect=OSError) as info:
            self.assertEqual(run.worker_count(1), 1)
            info.assert_not_called()
            self.assertEqual(run.worker_count(8), 1)

    def test_no_implicit_inference_even_with_key(self):
        with (
            patch.dict(os.environ, OPENAI_API_KEY="test-only"),
            patch.object(sys, "argv", self.args + ["--model", "example"]),
            patch.object(run, "prepare", return_value=({"1": "editing"}, 4)),
            patch.object(run, "image") as image,
            patch.object(run, "dispatch") as dispatch,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            old = os.umask(0o077)
            self.addCleanup(os.umask, old)
            run.main()
        self.assertTrue((self.out / "new/inputs.json").is_file())
        image.assert_not_called()
        dispatch.assert_not_called()

    def test_explicit_paid_mode_needs_model_and_key_and_excludes_simulation(self):
        for extra in ([], ["--model", "example"], ["--smoke"], ["--simulate"]):
            with (
                patch.dict(os.environ, {}, clear=True),
                patch.object(sys, "argv", self.args + ["--execute-paid", *extra]),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit),
            ):
                run.main()
        self.assertFalse((self.out / "new").exists())

    def test_no_provider_network_or_credentials_for_simulation(self):
        with (
            patch.dict(os.environ, OPENAI_API_KEY="test-only"),
            patch.object(subprocess, "run") as docker,
        ):
            run.run_case("test-image", self.out, "1", False)
        args = docker.call_args.args[0]
        self.assertEqual(args[args.index("--network") + 1], "none")
        self.assertEqual(args[-1], "stub")
        self.assertEqual(docker.call_args.kwargs["input"], b"")
        self.assertNotIn("test-only", " ".join(args))
        self.assertEqual(
            json.loads((self.out / "run/1/completed.json").read_text()),
            {"mode": "stub", "step_sha256": None},
        )

    def test_receipt_binds_to_successful_output(self):
        folder = self.out / "run/2"

        def finish(*args, **kwargs):
            (folder / "output.step").write_bytes(b"fixture")

        with (
            patch.dict(os.environ, OPENAI_API_KEY="test-only"),
            patch.object(subprocess, "run", side_effect=finish) as docker,
        ):
            run.run_case("test-image", self.out, "2", True)
        self.assertEqual(docker.call_args.kwargs["input"], b"test-only")
        self.assertNotIn("test-only", " ".join(docker.call_args.args[0]))
        self.assertEqual(
            json.loads((folder / "completed.json").read_text()),
            {"mode": "live", "step_sha256": hashlib.sha256(b"fixture").hexdigest()},
        )

    def test_stop_dispatch_on_failure(self):
        with (
            patch.object(
                subprocess,
                "run",
                side_effect=subprocess.CalledProcessError(1, "docker"),
            ) as docker,
            self.assertRaises(subprocess.CalledProcessError),
        ):
            run.dispatch(["1", "2", "3"], 1, "test-image", self.out, False)
        docker.assert_called_once()
        self.assertFalse((self.out / "run/1/completed.json").exists())
        self.assertFalse((self.out / "run/2").exists())

    def test_delivery_is_checked_against_local_provider_and_meter(self):
        name = "5"
        case = self.out / "run" / name
        inputs = self.out / "inputs" / name
        inputs.mkdir(parents=True)
        (case / "meter").mkdir(parents=True)
        (case / "stub").mkdir()
        run.write(
            inputs / "request.json",
            {"images": ["one.png"], "prompt": "part", "effort": "high"},
        )
        run.write(
            case / "result.json",
            {"attachments": 1, "review": {"step": "waiting", "why": "off"}},
        )
        run.write(case / "completed.json", {"mode": "stub", "step_sha256": "hash"})
        run.write(
            case / "meter/usage.json",
            {
                "generation_requests": 2,
                "upstreams": {"openai": "http://127.0.0.1:8000"},
                "blocked": 0,
                "refused": 0,
                "usage_unread": 0,
                "output_tokens": 2000,
            },
        )
        report = {"mode": "stub", "samples": {name: {"sha256": "hash"}}}
        calls = [
            {"role": r, "effort": "high", "output_tokens": 1000, "images": 1}
            for r in ("designer", "designer")
        ]
        path = case / "stub/requests.jsonl"
        for field, value in (
            ("images", 0),
            ("role", "reviewer"),
            ("effort", "low"),
            ("output_tokens", 1),
        ):
            with self.subTest(field=field):
                altered = [dict(calls[0], **{field: value}), calls[1]]
                path.write_text("\n".join(map(json.dumps, altered)))
                with self.assertRaisesRegex(ValueError, "scripted requests"):
                    run.coverage(self.out, [name], report)
        path.write_text("\n".join(map(json.dumps, calls)))
        self.assertEqual(run.coverage(self.out, [name], report)["reviewed"], 0)
        (case / "result.json").write_text(
            json.dumps({"attachments": 1, "review": {"summary": {"reviews": 1}}})
        )
        with self.assertRaisesRegex(ValueError, "scripted requests"):
            run.coverage(self.out, [name], report)

    def test_native_input_cannot_count_as_a_completed_edit(self):
        self.assertIsNone(edited_version({"version": 1, "initial_version": 1}, True))
        self.assertIsNone(edited_version({"version": None, "initial_version": 1}, True))
        self.assertEqual(edited_version({"version": 2, "initial_version": 1}, True), 2)
        self.assertEqual(edited_version({"version": 1}, False), 1)
        with self.assertRaisesRegex(ValueError, "not imported"):
            edited_version({"version": 1}, True)

    def test_gemini_never_receives_an_openai_credential(self):
        with (
            patch.dict(os.environ, OPENAI_API_KEY="wrong", GEMINI_API_KEY="right"),
            patch.object(subprocess, "run") as docker,
        ):
            run.run_case("test-image", self.out, "5", True, "gemini")
        self.assertEqual(docker.call_args.kwargs["input"], b"right")
        self.assertNotIn("right", " ".join(docker.call_args.args[0]))

    def test_only_explicit_native_print_gate_can_explain_a_skipped_stub_review(self):
        record = {"review": {"step": "waiting", "why": "failed_checks"}}
        self.assertTrue(held_for_checks(record, True))
        self.assertFalse(held_for_checks(record, False))
        self.assertFalse(held_for_checks({}, True))
        for change in ({"why": "off"}, {"step": "failed"}, {"summary": {"reviews": 1}}):
            self.assertFalse(
                held_for_checks({"review": {**record["review"], **change}}, True)
            )

    def test_modified_data_rejected_before_processing(self):
        with self.assertRaisesRegex(ValueError, "unmodified"):
            run.prepare(self.out / "run", self.out / "inputs", "example", None)
        self.assertFalse((self.out / "inputs").exists())


if __name__ == "__main__":
    unittest.main()
