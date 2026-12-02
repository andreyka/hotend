"""The warm worker (`hotend_engine.warm`), outside the sandbox.

The sandbox's part (the sealed folder, the start signal) is tested in Rust; here the worker's
own part: what a job observes after the go is what a cold job observes, a warm build gives the
cold build's result, and a first line that is not the go starts nothing.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

from conftest import LANDLOCK_EXEC, MODELS, build_request, prepare_job
from result_contract import check_job_result

WARM = (sys.executable, "-I", "-m", "hotend_engine.warm")
WORKER = (sys.executable, "-I", "-m", "hotend_engine.worker")
TIMEOUT_S = 120

# What a process of the job observes: the working directory, the lookups and Python's
# temporary folder. Read twice: as the job starts (before the worker points HOME and the
# temporary folders at its scratch folder) and after.
REPORT = r'''
import json, os, sys, tempfile
from pathlib import Path
from hotend_engine import warm, worker
mode, job = sys.argv[1], Path(sys.argv[2])
NAMES = ("HOME", "TMPDIR", "TMP", "TEMP", "XDG_CONFIG_HOME", "XDG_CACHE_HOME")
def seen():
    return {"cwd": os.getcwd(), **{name: os.environ.get(name) for name in NAMES}}
if mode == "warm":
    given = warm._before_go()
    before_go = {"cwd": os.getcwd(), "tempdir": tempfile.gettempdir(),
                 **{name: os.environ.get(name) for name in NAMES}}
    warm._after_go(given, job)
else:
    os.chdir(job)
    before_go = None
start = seen()
worker._confine_to(job)
print(json.dumps({"before_go": before_go, "start": start,
                  "confined": {**seen(), "tempdir": tempfile.gettempdir()}}))
'''


def launcher_environment(job: Path) -> dict[str, str]:
    """The environment the sandbox launcher gives a job."""
    home, tmp = job / ".sandbox" / "home", job / ".sandbox" / "tmp"
    home.mkdir(parents=True, exist_ok=True)
    tmp.mkdir(parents=True, exist_ok=True)
    return {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": str(home), "TMPDIR": str(tmp),
            "TMP": str(tmp), "TEMP": str(tmp), "LANG": "C.UTF-8"}


def report(mode: str, job: Path) -> dict:
    done = subprocess.run([sys.executable, "-I", "-c", REPORT, mode, str(job)],
                          env=launcher_environment(job), capture_output=True, text=True,
                          timeout=TIMEOUT_S, check=True)
    return json.loads(done.stdout)


def test_after_the_go_a_job_observes_what_a_cold_job_observes(tmp_path):
    from hotend_engine import warm

    job = tmp_path / "job"
    job.mkdir()
    cold, hot = report("cold", job), report("warm", job)
    assert hot["start"] == cold["start"]
    assert hot["confined"] == cold["confined"]
    # Before the go: in `/`, the lookups at one missing path, the temporary folders as given.
    nowhere = hot["before_go"]["HOME"]
    assert nowhere == warm.nowhere()
    assert nowhere.startswith(os.path.join(sys.prefix, ""))
    assert hot["before_go"]["cwd"] == "/"
    assert hot["before_go"]["XDG_CONFIG_HOME"] == nowhere
    assert hot["before_go"]["XDG_CACHE_HOME"] == nowhere
    assert not os.path.lexists(nowhere)
    assert hot["before_go"]["TMPDIR"] == cold["start"]["TMPDIR"]
    # XDG folders unset at the start, as the launcher leaves them; HOME as it gave it.
    assert hot["start"]["XDG_CONFIG_HOME"] is None
    assert hot["start"]["HOME"] == str(job / ".sandbox" / "home")
    assert hot["confined"]["tempdir"].startswith(str(job))


def run(command: tuple[str, ...], job: Path, line: bytes | None) -> subprocess.CompletedProcess:
    """Runs a worker with writes confined to its job folder, as the sandbox does: the
    runtime stays read-only, so nothing can create the path the warm lookups name."""
    confined = [sys.executable, "-I", str(LANDLOCK_EXEC), str(job), "--", *command, str(job)]
    return subprocess.run(confined, env=launcher_environment(job), input=line,
                          capture_output=True, timeout=TIMEOUT_S, check=False,
                          cwd=job.parent)


def test_a_warm_build_gives_the_cold_build_result(tmp_path):
    results = {}
    for name, command, line in (("cold", WORKER, None), ("warm", WARM, b"go\n")):
        job = prepare_job(tmp_path / name, build_request(), model="text_plate.py")
        done = run(command, job, line)
        assert done.returncode == 0, done.stderr.decode()
        check_job_result(job)  # the core must be able to read what either wrote
        result = json.loads((job / "result.json").read_text())
        timings = result.pop("timings")
        results[name] = (result, timings, {
            file: (job / file).read_bytes() for file in ("model.brep", "mesh.json")
            if (job / file).exists()})
    cold, warm = results["cold"], results["warm"]
    assert warm[0] == cold[0]
    assert warm[2] == cold[2]
    assert "prestart_import_s" in warm[1] and "prestart_import_s" not in cold[1]
    from hotend_engine import warm as warm_module

    assert not os.path.lexists(warm_module.nowhere()), "the lookups' path was created"


def test_a_first_line_that_is_not_the_go_starts_nothing(tmp_path):
    job = prepare_job(tmp_path / "job", build_request(), model="plain_block.py")
    done = run(WARM, job, b"start now\n")
    assert done.returncode == 2, done.stderr.decode()
    assert not (job / "result.json").exists()
    assert not (job / ".engine-scratch").exists()
    assert sorted(path.name for path in job.iterdir()) == [".sandbox", "model.py",
                                                           "request.json"]


def test_the_text_sample_builds():
    assert (MODELS / "text_plate.py").is_file()
