"""Warm start of the engine: `python -I -m hotend_engine.warm <job-dir>`.

The sandbox launcher starts this worker before its job exists, with the job folder sealed
(mode 000) until the core's start signal (`hotend_sandbox::warm`). In that time the worker
and its model process load their libraries and read nothing of a job. Then:

1. The worker waits for one line on stdin, `go`, which the core writes only after the
   launcher has answered that the folder is open. Nothing polls the folder. A line that
   comes while the folder is still sealed makes the job fail when it reads its first file;
   it never starts work.
2. Everything a job can observe is put back to what a cold start has: the working
   directory, HOME, XDG_CONFIG_HOME and XDG_CACHE_HOME as the launcher gave them, and
   Python's cached temporary folder. Then the job runs exactly as `hotend_engine.worker`
   runs it, and the model process, told by one byte `o` at the moment a cold worker would
   start it, goes the way a cold one goes (`hotend_engine.model_run`).

Before the go both processes sit in `/`, with HOME, XDG_CONFIG_HOME and XDG_CACHE_HOME at
one fixed path under the read-only runtime that does not exist and cannot be created
([`nowhere`]). Libraries that look up a configuration or cache folder at import (ezdxf,
through build123d) then find nothing, instead of a folder they may not enter, and keep
what they would have cached in memory. Nothing else in the environment changes, nothing is
written and nothing is opened for them.

Exit codes are those of `hotend_engine.worker`; a start that cannot be made warm, or a
first line that is not the go, exits 2 without touching the job folder.
"""

from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import os
import subprocess
import time
from pathlib import Path

from . import worker

GO_LINE = b"go\n"
OPEN_BYTE = b"o"
# What the lookups of a library see before the go.
PRE_GO_VARIABLES = ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME")
PRE_GO_DIRECTORY = "/"


def nowhere() -> str:
    """The one path HOME and the XDG folders name before the go: below the read-only
    runtime, where nothing can be created, and missing."""
    return os.path.join(sys.prefix, ".hotend-no-home")


def _before_go() -> dict[str, str | None]:
    """Points the lookups at [`nowhere`] and sits in `/`. Returns what the launcher gave."""
    given = {name: os.environ.get(name) for name in PRE_GO_VARIABLES}
    path = nowhere()
    if os.path.lexists(path):
        raise RuntimeError(f"{path} exists, so it cannot stand for a missing folder")
    for name in PRE_GO_VARIABLES:
        os.environ[name] = path
    os.chdir(PRE_GO_DIRECTORY)
    return given


def _after_go(given: dict[str, str | None], job_dir: Path) -> None:
    """Puts back what a cold start has, before any line of the job runs."""
    import tempfile

    for name, value in given.items():
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value
    os.chdir(job_dir)
    # Resolved, if at all, while the lookups pointed elsewhere.
    tempfile.tempdir = None


class PrestartedModel:
    """The model process of a warm start, waiting for its job."""

    def __init__(self, process: subprocess.Popen, import_s: float) -> None:
        self.process = process
        self.import_s = import_s

    def open(self) -> subprocess.Popen:
        """Tells the model process that its job is open; it then goes the cold way."""
        try:
            self.process.stdin.write(OPEN_BYTE)
            self.process.stdin.flush()
        except OSError:
            pass  # it is gone already; its exit code says how
        return self.process

    def discard(self) -> None:
        self.process.kill()
        self.process.wait()


def run_worker(job_dir: Path) -> int:
    given = _before_go()
    if sys.platform.startswith("linux") and not worker._become_subreaper():
        worker._log("this system cannot make the worker a child subreaper; no warm start")
        return worker.EXIT_BAD_REQUEST
    process = subprocess.Popen(
        [sys.executable, "-I", "-m", "hotend_engine.warm", "--model", str(job_dir)],
        stdin=subprocess.PIPE, stdout=sys.stderr, cwd=PRE_GO_DIRECTORY,
    )
    model = PrestartedModel(process, 0.0)
    try:
        started = time.perf_counter()
        worker._load_libraries()
        model.import_s = round(time.perf_counter() - started, 3)
        line = sys.stdin.buffer.readline()
        if line != GO_LINE:
            worker._log("the core went away before the job started")
            model.discard()
            return worker.EXIT_BAD_REQUEST
        _after_go(given, job_dir)
        worker._prestarted_model = model
        return worker.run_job(job_dir.resolve())
    finally:
        if worker._prestarted_model is model:
            # The job needed no model process.
            worker._prestarted_model = None
            model.discard()


def run_model(job_dir: Path) -> int:
    from . import model_run

    given = _before_go()
    model_run._die_with_parent()
    # What `model_run.run` imports for a build, loaded before the job exists.
    import build123d  # noqa: F401

    from . import context, model, parts  # noqa: F401

    if sys.stdin.buffer.read(1) != OPEN_BYTE:
        return model_run.EXIT_NO_GO
    _after_go(given, job_dir)
    try:
        return model_run.run(job_dir.resolve())
    except worker.BadRequest as exc:
        print(f"[hotend_engine.model_run] bad request: {exc}", file=sys.stderr, flush=True)
        return model_run.EXIT_BAD_REQUEST


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    as_model = args[:1] == ["--model"]
    if as_model:
        args = args[1:]
    if len(args) != 1:
        worker._log("usage: python -I -m hotend_engine.warm [--model] <job-dir>")
        return worker.EXIT_BAD_REQUEST
    # The sealed folder can be named but not entered: its path is the only thing given.
    job_dir = Path(os.path.abspath(args[0]))
    try:
        return run_model(job_dir) if as_model else run_worker(job_dir)
    except RuntimeError as exc:
        worker._log(f"no warm start: {exc}")
        return worker.EXIT_BAD_REQUEST


if __name__ == "__main__":
    sys.exit(main())
