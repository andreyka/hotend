"""One fresh Hotend process inside a CADGenBench container."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path
from time import sleep
from urllib.request import urlopen


def service(stack, script, **params):
    process = subprocess.Popen(
        ["python", "-IB", script],
        env={**os.environ, **params},
        stdin=subprocess.DEVNULL,
    )
    stack.callback(process.wait)
    stack.callback(process.terminate)
    return process


def edited_version(record, native):
    version = record["version"]
    if native:
        if record.get("initial_version") != 1:
            raise ValueError("The native starting version was not imported")
        if version is None or version <= 1:
            return None
    return version


def held_for_checks(record, native):
    """A saved native body can be valid CAD and still fail the printer checks."""
    state = record.get("review") or {}
    return bool(
        native
        and state.get("step") == "waiting"
        and state.get("why") == "failed_checks"
        and not state.get("summary")
    )


def main():
    os.umask(0o077)
    out = Path("/result")
    stub = sys.argv[1] == "stub"
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        os.chdir(tmp)
        request = json.loads(Path("/input/request.json").read_text())
        upstream = {}
        if stub:
            service(
                stack,
                "/stub_api.py",
                STUB_DIR=str(out / "stub"),
                STUB_TRANSLATE_SOURCE="1" if request.get("source_step") else "0",
            )
            upstream = {
                f"METER_UPSTREAM_{p}": "http://127.0.0.1:8000"
                for p in ("OPENAI", "GEMINI")
            }
        meter = service(
            stack,
            "/meter.py",
            METER_DIR=str(out / "meter"),
            METER_HOST="127.0.0.1",
            **upstream,
        )
        for _ in range(100):
            if meter.poll() is not None:
                raise RuntimeError("Meter failed to start")
            try:
                with urlopen(
                    "http://127.0.0.1:8080/_meter/status", timeout=1
                ) as status:
                    if status.status == 200:
                        break
            except OSError:
                sleep(0.1)
        else:
            raise RuntimeError("No local meter")
        Path("request.json").write_text(json.dumps(request))
        # Never set the key on the command line or in any container environment.
        key = b"hotend-offline" if stub else sys.stdin.buffer.read().strip()
        if not key:
            raise ValueError("Missing credential")
        Path("credential").write_bytes(key)
        del key
        subprocess.run(
            ["/opt/hotend/benchcad"],
            check=True,
            env={
                "PATH": "/usr/local/bin:/usr/bin:/bin",
                "HOME": tmp,
                "HOTEND_PYTHON": "/opt/hotend/python/bin/python",
                "HOTEND_SANDBOX_BIN": "/opt/hotend/hotend-sandbox",
                "OPENBLAS_NUM_THREADS": "1",
                "OMP_NUM_THREADS": "1",
            },
        )
        record = json.loads(Path("result.json").read_text())
        shutil.copyfile("result.json", out / "result.json")
        if edited_version(record, request.get("source_step", False)) is not None:
            step = (
                Path("data/projects")
                / record["project"]
                / "versions"
                / str(record["version"])
                / "model.step"
            )
            if step.is_file():
                shutil.copyfile(step, out / "output.step")
        if not record["events"] or record["events"][-1].get("stop_reason") not in (
            "done",
            "budget",
        ):
            sys.exit("Hotend ended with an error. See private trace.")
        meter_usage = json.loads((out / "meter/usage.json").read_text())
        if meter_usage["usage_unread"] or not meter_usage["generation_requests"]:
            sys.exit("Missing usage evidence")
        if stub:
            review = (record["review"] or {}).get("summary", {})
            held = held_for_checks(record, request.get("source_step"))
            if (
                (
                    not held
                    and (
                        review.get("reviews") != 1
                        or review.get("end") != "nothing_more"
                    )
                )
                or record["attachments"] != len(request["images"])
                or meter_usage["output_tokens"]
                != record["usage"]["output_tokens"] + review.get("output_tokens", 0)
                or not (out / "output.step").is_file()
            ):
                sys.exit("Offline handoff failed")


if __name__ == "__main__":
    main()
