#!/usr/bin/env python3
"""Times what a size edit costs, through the command line only (`hotend param set`).

For each model it builds one version, then sets one size `--edits` times, alternating two
values in its range. Each edit is split with the core's own timeline (`hotend timeline
--json`): the worker job, the phases the worker timed, and the print verdict. The rest of the
edit, measured from outside, is the core's own work around the job (staging the version)
once the command line's own start is taken off (`hotend versions`, timed the same way).

    engine start + imports   the job minus its top-level phases, plus `import`
    script                   `model` (the model process, from its go to its end; the
                             `build` phase is inside it and is not counted again)
    checks                   `checks`
    tessellation + export    `tessellation` and `export`
    preview picture          `render` (the picture a build renders of the new version)
    references + prepare     `references` and `prepare`
    orient + verdict         `orient` and the `verdict` plan step
    staging                  the edit, minus the command line's start, the job and the verdict
    unaccounted              what the parts above leave of the edit (the command line's
                             start taken off); 0 unless a part had to be clamped at 0

Every timed phase belongs to exactly one part, and a nested phase is never taken off twice,
so the parts add up to the edit; each edit is checked for that.

Peak RSS is the largest resident memory of the engine's process tree (the worker and its
model process, the descendants of the command the script started) seen while an edit runs,
sampled from /proc every 20 ms.

It also measures what handing a job to a waiting worker would cost: writing the job's input
files into a fresh folder, and one byte through a pipe to a waiting process.

With `--in-process` every model's edits run in one process of the development program
`edit_timing` (crates/hotend-cli/examples/edit_timing.rs, beside the hotend program in
`examples/`, or `--editor`), `--pause` seconds apart, so one core lives through them; each edit
is timed inside that process (no command line start to take off) and its timeline rows are
told apart by the last row each edit left. The first edit of each model is left out: it is the
one that starts a spare engine. With `--warm` as well, the spare engine is on and only the
edits that ran on a spare are kept. The import such an edit did not pay is shown apart, as
`import before start`: it was done while the spare waited, before the edit began, and is not
part of the edit.

Nothing here needs a key, a model request, a slicer or a printer. Every command runs under a
timeout; a command that fails or times out stops the run with its output. Linux only (for
/proc); the timeline split itself is plain arithmetic and runs anywhere.

    python3 scripts/edit-timing.py --hotend target/debug/hotend \\
        --data-dir ~/edit-timing/run-$(date +%s) \\
        --models python/tests/models --model plain_block --edits 5

The data folder should be one of the person's own folders that nothing else cleans (under
WSL a distribution that restarts empties /tmp); the script never removes it.
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

# The parts of an edit, in the order they are reported.
PARTS = (
    "engine start + imports",
    "script",
    "checks",
    "tessellation + export",
    "preview picture",
    "references + prepare",
    "orient + verdict",
    "staging",
    "unaccounted",
)
# Phases the worker times (crates/hotend-core/src/jobs.rs, PHASES), and the one of them that
# lies inside another: `build` is the model process's own time for `build()`, copied into
# the worker's timings (python/hotend_engine/worker.py, _clean_timings), within `model`.
PHASES = (
    "import",
    "model",
    "build",
    "checks",
    "tessellation",
    "render",
    "export",
    "prepare",
    "references",
    "orient",
)
NESTED = {"build": "model"}
# The phase a job on a spare engine records for the import it did not pay: done before the
# job began (crates/hotend-core/src/jobs.rs, PRESTART_PHASE), so not part of the edit.
PRESTART = "import before start"
# How far the parts may miss the edit before an edit is reported as not adding up.
TOLERANCE_S = 0.005
DEFAULT_MODELS = (
    "plain_block",
    "box",
    "bracket",
    "cable_box",
    "lidded_box",
    "vented_box",
)


class Failed(Exception):
    """A command failed or timed out; the message says which and what it printed."""


@dataclass
class Edit:
    model: str
    seconds: float
    parts: dict[str, float]
    peak_rss_mb: float | None
    # The timeline rows the edit added, as the core recorded them.
    rows: list[dict] = field(default_factory=list)


@dataclass
class Report:
    edits: list[Edit] = field(default_factory=list)
    cli_start_s: float = 0.0
    handover_s: dict[str, float] = field(default_factory=dict)


def split_edit(
    rows: list[dict], total_s: float, cli_start_s: float
) -> dict[str, float]:
    """The parts of one edit from the timeline rows it added (seconds).

    `rows` are the rows recorded during the edit: exactly one `job` row named `build`, its
    `phase` rows and the `plan` row named `verdict`. `total_s` is the edit measured from
    outside and `cli_start_s` the command line's own start.
    """
    jobs = [row for row in rows if row["kind"] == "job" and row["name"] == "build"]
    if len(jobs) != 1:
        raise ValueError(f"expected one build job in the edit, found {len(jobs)}")
    job = jobs[0]["duration_ms"] / 1000.0
    phase = {name: 0.0 for name in PHASES}
    for row in rows:
        if row["kind"] == "phase" and row["name"] in phase:
            phase[row["name"]] += row["duration_ms"] / 1000.0
    verdict = sum(
        row["duration_ms"] / 1000.0
        for row in rows
        if row["kind"] == "plan" and row["name"] == "verdict"
    )
    # Only the top-level phases are taken off the job: a nested one is inside its parent.
    timed = sum(value for name, value in phase.items() if name not in NESTED)
    parts = {
        "engine start + imports": max(0.0, job - timed) + phase["import"],
        "script": phase["model"],
        "checks": phase["checks"],
        "tessellation + export": phase["tessellation"] + phase["export"],
        "preview picture": phase["render"],
        "references + prepare": phase["references"] + phase["prepare"],
        "orient + verdict": phase["orient"] + verdict,
        "staging": max(0.0, total_s - cli_start_s - job - verdict),
    }
    parts["unaccounted"] = (total_s - cli_start_s) - sum(parts.values())
    return parts


def adds_up(parts: dict[str, float]) -> bool:
    """Whether the parts of an edit add up to it, within the tolerance."""
    return abs(parts["unaccounted"]) <= TOLERANCE_S


def summarise(edits: list[Edit]) -> dict[str, dict[str, float]]:
    """Median and maximum of each part, of the whole edit and of the peak RSS."""
    out: dict[str, dict[str, float]] = {}
    for part in PARTS:
        values = [edit.parts[part] for edit in edits]
        out[part] = {"median": statistics.median(values), "max": max(values)}
    totals = [edit.seconds for edit in edits]
    out["edit (outside)"] = {"median": statistics.median(totals), "max": max(totals)}
    before = [prestart_of(edit.rows) for edit in edits]
    if any(value is not None for value in before):
        values = [value or 0.0 for value in before]
        out[f"{PRESTART} (not in the edit)"] = {
            "median": statistics.median(values),
            "max": max(values),
        }
    rss = [edit.peak_rss_mb for edit in edits if edit.peak_rss_mb is not None]
    if rss:
        out["peak RSS (MB)"] = {"median": statistics.median(rss), "max": max(rss)}
    return out


def prestart_of(rows: list[dict]) -> float | None:
    """The import a job on a spare engine did before its start, or None for a cold job."""
    values = [
        row["duration_ms"] / 1000.0
        for row in rows
        if row["kind"] == "phase" and row["name"] == PRESTART
    ]
    return sum(values) if values else None


def warm_saving(edits: list[Edit], handover_s: float) -> dict[str, float]:
    """What a warm worker would save per edit: engine start + imports minus the handover."""
    values = [edit.parts["engine start + imports"] - handover_s for edit in edits]
    return {"median": statistics.median(values), "max": max(values)}


class Hotend:
    """The command line, run under a timeout with a scratch data folder and no key."""

    def __init__(self, program: Path, data_dir: Path, timeout_s: float) -> None:
        self.program = program
        self.data_dir = data_dir
        self.timeout_s = timeout_s
        self.env = {
            key: value
            for key, value in os.environ.items()
            if not key.endswith("_API_KEY") and not key.startswith("HOTEND_")
        }
        self.env["HOTEND_SECRETS"] = "env"

    def run(
        self, *args: str, sampler: RssSampler | None = None, program: Path | None = None
    ) -> tuple[str, float]:
        """Runs one command (`program`, the hotend program by default); with a sampler, its
        process tree is sampled while it runs."""
        command = [str(program or self.program), "--data-dir", str(self.data_dir), *args]
        env = dict(self.env)
        if program is not None:
            # A development program in `examples/` finds the sandbox launcher beside the
            # hotend program through the debug builds' override.
            env["HOTEND_SANDBOX_BIN"] = str(self.program.parent / "hotend-sandbox")
        started = time.perf_counter()
        process = subprocess.Popen(
            command,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        if sampler is not None:
            sampler.start(process.pid)
        try:
            stdout, stderr = process.communicate(timeout=self.timeout_s)
        except subprocess.TimeoutExpired as exc:
            process.kill()
            process.communicate()
            raise Failed(
                f"timed out after {self.timeout_s} s: {' '.join(args)}"
            ) from exc
        finally:
            if sampler is not None:
                sampler.stop()
        seconds = time.perf_counter() - started
        if process.returncode != 0:
            raise Failed(
                f"`hotend {' '.join(args)}` exited {process.returncode}:\n{stdout}{stderr}"
            )
        return stdout, seconds

    def timeline(self, project: str) -> list[dict]:
        out, _ = self.run("timeline", project, "--json")
        return json.loads(out)["rows"]


class RssSampler:
    """The largest resident memory of the engine's processes, the descendants of one
    command whose command line holds `marker`, while that command runs (Linux /proc)."""

    def __init__(self, marker: str = "hotend_engine") -> None:
        self.marker = marker.encode()
        self.peak_kb = 0
        self.root: int | None = None
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._loop, daemon=True)

    def start(self, root: int) -> None:
        self.root = root
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        if self._thread.is_alive():
            self._thread.join()

    def _loop(self) -> None:
        while not self._stop.is_set():
            self.peak_kb = max(self.peak_kb, self.sample())
            self._stop.wait(0.02)

    def sample(self) -> int:
        if self.root is None:
            return 0
        processes = read_processes()
        total = 0
        for pid in descendants(self.root, processes):
            cmdline, rss_kb = processes[pid][1], processes[pid][2]
            if self.marker in cmdline:
                total += rss_kb
        return total

    @property
    def peak_mb(self) -> float | None:
        return round(self.peak_kb / 1024.0, 1) if self.peak_kb else None


def read_processes() -> dict[int, tuple[int, bytes, int]]:
    """Every process now: pid to (parent pid, command line, resident memory in kB)."""
    out: dict[int, tuple[int, bytes, int]] = {}
    proc = Path("/proc")
    for entry in proc.iterdir() if proc.is_dir() else ():
        if not entry.name.isdigit():
            continue
        try:
            parent, rss = 0, 0
            for line in (entry / "status").read_text().splitlines():
                if line.startswith("PPid:"):
                    parent = int(line.split()[1])
                elif line.startswith("VmRSS:"):
                    rss = int(line.split()[1])
            out[int(entry.name)] = (parent, (entry / "cmdline").read_bytes(), rss)
        except (OSError, ValueError, IndexError):
            continue
    return out


def descendants(root: int, processes: dict[int, tuple[int, bytes, int]]) -> list[int]:
    """The processes below `root` (not `root` itself), from a snapshot of the table."""
    children: dict[int, list[int]] = {}
    for pid, (parent, _, _) in processes.items():
        children.setdefault(parent, []).append(pid)
    found, queue = [], list(children.get(root, []))
    while queue:
        pid = queue.pop()
        found.append(pid)
        queue.extend(children.get(pid, []))
    return found


def two_values(spec: dict) -> tuple[float, float]:
    """Two values of a size in its range, one step apart: its default and the next one."""
    default = float(spec["default"])
    step = 1.0
    low, high = spec.get("min"), spec.get("max")
    other = default + step if high is None or default + step <= high else default - step
    if low is not None and other < low:
        raise ValueError("the size has no second value one step away")
    return default, other


def first_size(result: dict) -> tuple[str, dict]:
    """The first size of a result in mm with a range."""
    for name, spec in result.get("param_specs", {}).items():
        if (
            spec.get("unit") == "mm"
            and spec.get("min") is not None
            and spec.get("max") is not None
        ):
            return name, spec
    raise ValueError("the model has no size in mm with a range")


def measure_handover(
    data_dir: Path, sample: bytes, rounds: int = 20
) -> dict[str, float]:
    """What handing a job to a waiting worker costs: the inputs written into a fresh folder,
    and one byte through a pipe to a waiting process (its reply, so the time is the round
    trip). The median of `rounds`, in seconds."""
    writes, pipes = [], []
    for _ in range(rounds):
        with tempfile.TemporaryDirectory(dir=data_dir) as folder:
            started = time.perf_counter()
            (Path(folder) / "model.py").write_bytes(sample)
            (Path(folder) / "request.json").write_text(
                json.dumps({"op": "build", "pad": "x" * 2048})
            )
            writes.append(time.perf_counter() - started)
        child = subprocess.Popen(
            [
                sys.executable,
                "-c",
                "import sys; sys.stdout.write(sys.stdin.read(1)); sys.stdout.flush()",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        time.sleep(0.05)  # it is waiting before the byte goes
        started = time.perf_counter()
        assert child.stdin is not None and child.stdout is not None
        child.stdin.write(b"g")
        child.stdin.flush()
        child.stdout.read(1)
        pipes.append(time.perf_counter() - started)
        child.wait(timeout=10)
    write, pipe = statistics.median(writes), statistics.median(pipes)
    return {"inputs": write, "go": pipe, "total": write + pipe}


def run(args: argparse.Namespace) -> Report:
    data_dir = Path(args.data_dir)
    data_dir.mkdir(parents=True, exist_ok=True)
    hotend = Hotend(Path(args.hotend), data_dir, args.timeout)
    report = Report()
    starts = []
    measured: list[tuple[str, float, list[dict], float | None]] = []
    for model in args.model:
        path = Path(args.models) / f"{model}.py"
        out, _ = hotend.run("build", str(path), "--project", model)
        folder = next(
            (
                line.split("folder: ", 1)[1]
                for line in out.splitlines()
                if line.startswith("folder: ")
            ),
            None,
        )
        if folder is None:
            raise Failed(f"the build of {model} named no folder:\n{out}")
        result = json.loads((Path(folder) / "result.json").read_text())
        name, spec = first_size(result)
        values = two_values(spec)
        if args.in_process:
            measured += timed_in_process(hotend, model, name, values, args)
            continue
        for _ in range(3):
            starts.append(hotend.run("versions", "--project", model)[1])
        for index in range(args.edits):
            value = values[(index + 1) % 2]
            before = {row["seq"] for row in hotend.timeline(model)}
            sampler = RssSampler()
            _, seconds = hotend.run(
                "param",
                "set",
                name,
                repr(value),
                "--project",
                model,
                "--json",
                sampler=sampler,
            )
            rows = [row for row in hotend.timeline(model) if row["seq"] not in before]
            measured.append((model, seconds, rows, sampler.peak_mb))
    report.cli_start_s = statistics.median(starts) if starts else 0.0
    for model, seconds, rows, peak in measured:
        parts = split_edit(rows, seconds, report.cli_start_s)
        report.edits.append(Edit(model, seconds, parts, peak, rows))
    sample = (Path(args.models) / f"{args.model[0]}.py").read_bytes()
    report.handover_s = measure_handover(data_dir, sample)
    return report


def editor_of(args) -> Path:
    """The development program that makes a model's edits in one process."""
    if getattr(args, "editor", None):
        return Path(args.editor)
    return Path(args.hotend).parent / "examples" / "edit_timing"


def timed_in_process(
    hotend: Hotend, model: str, name: str, values: tuple[float, float], args
) -> list[tuple[str, float, list[dict], float | None]]:
    """`--edits` + 1 edits of `model` in one process; the first is left out, and with
    `--warm` so is any edit that did not run on a spare."""
    before = max((row["seq"] for row in hotend.timeline(model)), default=0)
    edits = [values[(index + 1) % 2] for index in range(args.edits + 1)]
    sampler = RssSampler()
    out, _ = hotend.run(
        "--project", model, "--name", name, "--values", ",".join(repr(v) for v in edits),
        "--pause", str(args.pause), *(["--warm"] if args.warm else []),
        sampler=sampler, program=editor_of(args),
    )
    timings = [
        json.loads(line)["timing"]
        for line in out.splitlines()
        if line.startswith('{"timing"')
    ]
    if len(timings) != len(edits) or not all(timing["ok"] for timing in timings):
        raise Failed(f"the edits of {model} did not all build:\n{out}")
    rows = hotend.timeline(model)
    measured = []
    previous = before
    for index, timing in enumerate(timings):
        mine = [row for row in rows if previous < row["seq"] <= timing["last_seq"]]
        previous = timing["last_seq"]
        if index == 0 or (args.warm and prestart_of(mine) is None):
            continue
        measured.append((model, timing["seconds"], mine, sampler.peak_mb))
    return measured


def render(report: Report) -> str:
    table = summarise(report.edits)
    lines = [
        f"{len(report.edits)} edits; command line start {report.cli_start_s:.3f} s",
        "",
    ]
    lines.append(f"{'part':<26}{'median s':>10}{'max s':>10}")
    for part, values in table.items():
        lines.append(f"{part:<26}{values['median']:>10.3f}{values['max']:>10.3f}")
    off = [edit for edit in report.edits if not adds_up(edit.parts)]
    lines.append(
        f"edits whose parts miss the edit by more than {TOLERANCE_S * 1000:.0f} ms: {len(off)}"
    )
    handover = report.handover_s
    saving = warm_saving(report.edits, handover["total"])
    lines += [
        "",
        f"handover: inputs {handover['inputs'] * 1000:.2f} ms, go {handover['go'] * 1000:.2f} ms",
        f"warm saving per edit: median {saving['median']:.3f} s, max {saving['max']:.3f} s",
    ]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--hotend", required=True, help="the hotend program")
    parser.add_argument("--data-dir", required=True, help="a scratch data folder")
    parser.add_argument(
        "--models", required=True, help="the folder of the model scripts"
    )
    parser.add_argument(
        "--model", action="append", help="a model, by file name without .py"
    )
    parser.add_argument("--edits", type=int, default=5, help="size edits per model")
    parser.add_argument(
        "--timeout", type=float, default=600.0, help="seconds per command"
    )
    parser.add_argument("--json", action="store_true", help="the report as JSON")
    parser.add_argument(
        "--in-process", action="store_true",
        help="run each model's edits in one process (see above)",
    )
    parser.add_argument(
        "--pause", type=float, default=3.0,
        help="seconds between edits with --in-process",
    )
    parser.add_argument(
        "--warm", action="store_true",
        help="with --in-process: the spare engine on; keep the edits that used it",
    )
    parser.add_argument(
        "--editor",
        help="the edit_timing program (default: examples/edit_timing beside --hotend)",
    )
    args = parser.parse_args(argv)
    if args.warm and not args.in_process:
        parser.error("--warm needs --in-process: a spare lives as long as its core")
    args.model = args.model or list(DEFAULT_MODELS)
    try:
        report = run(args)
    except Failed as exc:
        print(f"edit-timing: {exc}", file=sys.stderr)
        return 1
    if args.json:
        print(
            json.dumps(
                {
                    "edits": [edit.__dict__ for edit in report.edits],
                    "cli_start_s": report.cli_start_s,
                    "handover_s": report.handover_s,
                    "summary": summarise(report.edits),
                    "edits_not_adding_up": sum(
                        not adds_up(edit.parts) for edit in report.edits
                    ),
                    "warm_saving_s": warm_saving(
                        report.edits, report.handover_s["total"]
                    ),
                },
                indent=2,
            )
        )
    else:
        print(render(report), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
