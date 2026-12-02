"""scripts/edit-timing.py, against a stand-in for the hotend command line.

The stand-in answers `build`, `versions`, `param set` and `timeline` from files in the data
folder, with fixed timeline rows per edit, so the split of an edit into its parts is checked
to the millisecond and the script's handling of a failing command is checked too. The split
and the summary are also checked on their own.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "edit-timing.py"


def load():
    spec = importlib.util.spec_from_file_location("edit_timing", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules["edit_timing"] = module
    spec.loader.exec_module(module)
    return module


timing = load()


def row(kind: str, name: str, ms: int, seq: int = 1) -> dict:
    return {"seq": seq, "kind": kind, "name": name, "duration_ms": ms}


ROWS = [
    row("phase", "import", 900),
    row("phase", "model", 400),
    row("phase", "checks", 300),
    row("phase", "tessellation", 200),
    row("phase", "export", 100),
    row("phase", "orient", 250),
    row("job", "build", 3000),
    row("plan", "verdict", 50),
]


def test_an_edit_is_split_into_its_parts():
    parts = timing.split_edit(ROWS, total_s=4.0, cli_start_s=0.5)
    # The job less the phases it timed (3.0 - 2.15), plus the import phase.
    assert parts["engine start + imports"] == pytest.approx(0.85 + 0.9)
    assert parts["script"] == pytest.approx(0.4)
    assert parts["checks"] == pytest.approx(0.3)
    assert parts["tessellation + export"] == pytest.approx(0.3)
    assert parts["orient + verdict"] == pytest.approx(0.3)
    # The edit less the command line's start, the job and the verdict.
    assert parts["staging"] == pytest.approx(4.0 - 0.5 - 3.0 - 0.05)
    assert list(parts) == list(timing.PARTS)
    assert parts["unaccounted"] == pytest.approx(0.0)
    assert timing.adds_up(parts)


def test_the_build_phase_inside_the_model_process_is_not_taken_off_twice():
    # `build` (300 ms) lies inside `model` (400 ms): the engine start stays the same.
    nested = [*ROWS, row("phase", "build", 300)]
    parts = timing.split_edit(nested, total_s=4.0, cli_start_s=0.5)
    assert parts["engine start + imports"] == pytest.approx(0.85 + 0.9)
    assert parts["script"] == pytest.approx(0.4)
    assert parts["unaccounted"] == pytest.approx(0.0)
    assert sum(v for k, v in parts.items() if k != "unaccounted") == pytest.approx(3.5)


def test_every_timed_phase_lands_in_exactly_one_part():
    # The preview picture, references and prepare each have a part; the parts still add up.
    full = [
        *ROWS,
        row("phase", "render", 120),
        row("phase", "references", 30),
        row("phase", "prepare", 20),
        row("phase", "build", 300),
    ]
    parts = timing.split_edit(full, total_s=4.0, cli_start_s=0.5)
    assert parts["preview picture"] == pytest.approx(0.12)
    assert parts["references + prepare"] == pytest.approx(0.05)
    # The job less every top-level phase (2.15 + 0.17), plus the import phase.
    assert parts["engine start + imports"] == pytest.approx(0.68 + 0.9)
    assert parts["unaccounted"] == pytest.approx(0.0)
    assert sum(parts.values()) == pytest.approx(4.0 - 0.5)
    assert set(timing.PHASES) - set(timing.NESTED) <= {
        "import",
        "model",
        "checks",
        "tessellation",
        "export",
        "render",
        "references",
        "prepare",
        "orient",
    }


def test_a_part_clamped_at_zero_shows_as_unaccounted():
    # Phases longer than the job (a clock that disagrees) cannot make a part negative:
    # what is left over is reported, and the edit does not add up.
    parts = timing.split_edit(
        [row("job", "build", 100), row("phase", "model", 400)],
        total_s=1.0,
        cli_start_s=0.0,
    )
    assert parts["engine start + imports"] == 0.0
    assert parts["unaccounted"] == pytest.approx(1.0 - 0.4 - 0.9)
    assert not timing.adds_up(parts)


def test_only_the_launched_commands_descendants_are_counted():
    table = {
        10: (1, b"hotend\x00param", 1000),
        11: (10, b"python\x00-m\x00hotend_engine.worker", 200_000),
        12: (11, b"python\x00-m\x00hotend_engine.model_run", 300_000),
        20: (1, b"python\x00-m\x00hotend_engine.worker", 999_999),  # another run's
    }
    assert sorted(timing.descendants(10, table)) == [11, 12]
    assert timing.descendants(20, table) == []


def test_an_edit_without_exactly_one_build_job_is_refused():
    with pytest.raises(ValueError, match="one build job"):
        timing.split_edit([r for r in ROWS if r["kind"] != "job"], 4.0, 0.5)
    with pytest.raises(ValueError, match="one build job"):
        timing.split_edit([*ROWS, row("job", "build", 10)], 4.0, 0.5)


def test_the_summary_gives_median_and_max_and_the_warm_saving():
    edits = [
        timing.Edit("a", 4.0, timing.split_edit(ROWS, 4.0, 0.5), 300.0),
        timing.Edit("a", 5.0, timing.split_edit(ROWS, 5.0, 0.5), 500.0),
        timing.Edit("a", 6.0, timing.split_edit(ROWS, 6.0, 0.5), None),
    ]
    table = timing.summarise(edits)
    assert table["edit (outside)"] == {"median": 5.0, "max": 6.0}
    assert table["staging"]["median"] == pytest.approx(5.0 - 3.55)
    assert table["peak RSS (MB)"] == {"median": 400.0, "max": 500.0}
    saving = timing.warm_saving(edits, handover_s=0.25)
    assert saving["median"] == pytest.approx(1.75 - 0.25)


def test_two_values_stay_in_the_range():
    assert timing.two_values({"default": 80.0, "min": 20.0, "max": 140.0}) == (
        80.0,
        81.0,
    )
    assert timing.two_values({"default": 140.0, "min": 20.0, "max": 140.0}) == (
        140.0,
        139.0,
    )
    with pytest.raises(ValueError):
        timing.two_values({"default": 1.0, "min": 1.0, "max": 1.5})
    assert (
        timing.first_size(
            {
                "param_specs": {
                    "n": {"unit": "count", "min": 1, "max": 4},
                    "w": {"unit": "mm", "min": 1.0, "max": 9.0, "default": 2.0},
                }
            }
        )[0]
        == "w"
    )


STAND_IN = r'''#!{python}
"""A stand-in for `hotend`: state in the data folder, fixed timeline rows per edit."""
import json, sys
from pathlib import Path

args = sys.argv[1:]
data = Path(args[args.index("--data-dir") + 1])
args = args[args.index("--data-dir") + 2:]
data.mkdir(parents=True, exist_ok=True)
log = data / "calls.txt"
with log.open("a") as out:
    out.write(" ".join(args) + "\n")
rows_file = data / "rows.json"
rows = json.loads(rows_file.read_text()) if rows_file.exists() else []
if args[0] == "build":
    folder = data / "v1"
    folder.mkdir(exist_ok=True)
    (folder / "result.json").write_text(json.dumps({{"param_specs": {{
        "side": {{"default": 80.0, "min": 20.0, "max": 140.0, "unit": "mm"}}}}}}))
    print("status: ok")
    print(f"folder: {{folder}}")
elif args[0] == "versions":
    print("1 *")
elif args[0] == "param":
    if {fail}:
        print("refused: side is outside its range", file=sys.stderr)
        sys.exit(1)
    seq = len(rows)
    for kind, name, ms in {rows}:
        seq += 1
        rows.append({{"seq": seq, "kind": kind, "name": name, "duration_ms": ms}})
    rows_file.write_text(json.dumps(rows))
    print("{{}}")
elif args[0] == "timeline":
    print(json.dumps({{"rows": rows}}))
'''


def stand_in(tmp_path: Path, fail: bool = False) -> Path:
    program = tmp_path / "hotend"
    edit_rows = [(r["kind"], r["name"], r["duration_ms"]) for r in ROWS]
    program.write_text(
        STAND_IN.format(python=sys.executable, rows=repr(edit_rows), fail=repr(fail))
    )
    program.chmod(0o755)
    return program


def models(tmp_path: Path) -> Path:
    folder = tmp_path / "models"
    folder.mkdir()
    for name in ("a", "b"):
        (folder / f"{name}.py").write_text("PARAMS = {}\n")
    return folder


def test_a_run_builds_each_model_once_then_alternates_two_values(tmp_path, capsys):
    data = tmp_path / "data"
    code = timing.main(
        [
            "--hotend",
            str(stand_in(tmp_path)),
            "--data-dir",
            str(data),
            "--models",
            str(models(tmp_path)),
            "--model",
            "a",
            "--model",
            "b",
            "--edits",
            "3",
            "--timeout",
            "30",
            "--json",
        ]
    )
    assert code == 0
    report = json.loads(capsys.readouterr().out)
    assert len(report["edits"]) == 6
    calls = (data / "calls.txt").read_text().splitlines()
    builds = [c for c in calls if c.startswith("build")]
    assert len(builds) == 2
    sets = [c.split()[3] for c in calls if c.startswith("param set side")]
    assert sets == ["81.0", "80.0", "81.0"] * 2
    for edit in report["edits"]:
        assert edit["parts"]["script"] == pytest.approx(0.4)
        assert edit["parts"]["engine start + imports"] == pytest.approx(1.75)
    assert set(report["summary"]) >= {*timing.PARTS, "edit (outside)"}
    assert report["handover_s"]["total"] > 0


def test_a_failing_command_stops_the_run_with_its_output(tmp_path, capsys):
    code = timing.main(
        [
            "--hotend",
            str(stand_in(tmp_path, fail=True)),
            "--data-dir",
            str(tmp_path / "data"),
            "--models",
            str(models(tmp_path)),
            "--model",
            "a",
            "--edits",
            "2",
            "--timeout",
            "30",
        ]
    )
    assert code == 1
    error = capsys.readouterr().err
    assert "edit-timing: `hotend param set side" in error
    assert "outside its range" in error


def test_no_key_reaches_the_command_line(tmp_path, monkeypatch):
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-test")
    monkeypatch.setenv("HOTEND_SECRETS", "keyring")
    hotend = timing.Hotend(Path("hotend"), tmp_path, 1.0)
    assert "ANTHROPIC_API_KEY" not in hotend.env
    assert hotend.env["HOTEND_SECRETS"] == "env"


def test_the_import_before_a_warm_start_is_shown_apart_and_not_in_the_edit():
    rows = [
        {"kind": "phase", "name": "import before start", "duration_ms": 1300, "seq": 1},
        {"kind": "phase", "name": "import", "duration_ms": 0, "seq": 2},
        {"kind": "phase", "name": "model", "duration_ms": 400, "seq": 3},
        {"kind": "job", "name": "build", "duration_ms": 900, "seq": 4},
        {"kind": "plan", "name": "verdict", "duration_ms": 100, "seq": 5},
    ]
    parts = timing.split_edit(rows, 1.1, 0.0)
    # The import before the start is not taken off the job: it lies before it.
    assert parts["engine start + imports"] == pytest.approx(0.5)
    assert timing.adds_up(parts)
    assert timing.prestart_of(rows) == pytest.approx(1.3)
    assert timing.prestart_of(rows[1:]) is None
    edit = timing.Edit("m", 1.1, parts, None, rows)
    summary = timing.summarise([edit])
    assert summary["import before start (not in the edit)"]["median"] == pytest.approx(1.3)
    assert "import before start (not in the edit)" not in timing.summarise(
        [timing.Edit("m", 1.1, parts, None, rows[1:])])


class FakeHotend:
    """Answers the one call of the edit_timing program and the timeline of an in-process
    run; remembers the program and arguments it was called with."""

    def __init__(self, warm_from: int) -> None:
        self.rows: list[dict] = []
        self.warm_from = warm_from
        self.env: dict[str, str] = {}
        self.calls: list[tuple] = []

    def timeline(self, project):
        return list(self.rows)

    def run(self, *args, sampler=None, program=None):
        self.calls.append((program, args))
        values = args[args.index("--values") + 1].split(",")
        lines = []
        for index, value in enumerate(values):
            if index >= self.warm_from:
                self.rows.append({"kind": "phase", "name": "import before start",
                                  "duration_ms": 1000, "seq": len(self.rows) + 1})
            self.rows.append({"kind": "job", "name": "build", "duration_ms": 800,
                              "seq": len(self.rows) + 1})
            lines.append(json.dumps({"timing": {"value": float(value), "seconds": 1.0,
                                                "ok": True, "last_seq": len(self.rows)}}))
        return "\n".join(lines) + "\n", 0.0


def test_in_process_edits_are_told_apart_and_the_first_is_left_out():
    class Args:
        edits, pause, warm, editor = 4, 0.0, False, None
        hotend = "/build/debug/hotend"

    hotend = FakeHotend(warm_from=1)
    measured = timing.timed_in_process(hotend, "m", "side", (1.0, 2.0), Args)
    assert len(measured) == 4
    assert all(len([r for r in rows if r["kind"] == "job"]) == 1 for _, _, rows, _ in measured)
    # The development program beside the hotend program, never `hotend` itself.
    program, args = hotend.calls[0]
    assert program == Path("/build/debug/examples/edit_timing")
    assert "--warm" not in args and args[args.index("--name") + 1] == "side"
    # With --warm only the edits that ran on a spare are kept.
    Args.warm = True
    hotend = FakeHotend(warm_from=3)
    measured = timing.timed_in_process(hotend, "m", "side", (1.0, 2.0), Args)
    assert len(measured) == 2
    assert all(timing.prestart_of(rows) == pytest.approx(1.0) for _, _, rows, _ in measured)
    assert "--warm" in hotend.calls[0][1]
