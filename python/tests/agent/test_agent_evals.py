"""The evaluation harness (hotend_agent/evals.py, the plan of EVALS.md), without a provider.

No test here runs the `hotend` command or asks a model. The scorer is tried on what the
harness recorded of the shipped scripted conversation (fixtures/cable_box_print_demo_eval.json,
written by `agent_demo_script.py --record` from a run through the real core), and on that
record with one thing made wrong at a time: each criterion must notice its own failure.
"""

from __future__ import annotations

import copy
import json
import re
import subprocess
from pathlib import Path
from typing import Any

import pytest
from agent_demo_script import SNAPSHOTS, USER_MESSAGES

from hotend_agent import evals
from hotend_agent.scripted import load_script
from hotend_fit import cards

pytestmark = pytest.mark.timeout(60)

EVALS_MD = Path(evals.__file__).with_name("EVALS.md")
KEY = "placeholder-value-not-a-key"


def _recorded() -> tuple[list[evals.RunLog], evals.Snapshot, evals.Snapshot]:
    data = json.loads(SNAPSHOTS.read_text(encoding="utf-8"))
    runs = [evals.RunLog(**{**run, "tools": [tuple(tool) for tool in run["tools"]]})
            for run in data["runs"]]
    return runs, evals.Snapshot(**data["first"]), evals.Snapshot(**data["final"])


def _score(change: Any = None) -> dict[str, evals.Verdict]:
    runs, first, final = copy.deepcopy(_recorded())
    if change:
        change(runs, first, final)
    return evals.score(evals.SCRIPTED_EXPECT, runs, first, final, ask_before=len(runs) - 1)


@pytest.fixture(autouse=True)
def no_provider(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in (evals.PROVIDER_ENV, evals.MODEL_ENV, evals.HOTEND_ENV, evals.PRICE_IN_ENV,
                 evals.PRICE_OUT_ENV):
        monkeypatch.delenv(name, raising=False)


@pytest.fixture
def no_commands(monkeypatch: pytest.MonkeyPatch) -> list[Any]:
    """Fails the test if the harness starts any program."""
    started: list[Any] = []

    def refuse(*args: Any, **kwargs: Any) -> None:
        started.append(args)
        raise AssertionError(f"the harness started a program: {args}")

    monkeypatch.setattr(subprocess, "run", refuse)
    monkeypatch.setattr(subprocess, "Popen", refuse)
    return started


# -- enabling ------------------------------------------------------------------------------------


def test_without_a_provider_it_says_how_to_enable_and_runs_nothing(
    no_commands: list[Any], capsys: pytest.CaptureFixture[str], monkeypatch: pytest.MonkeyPatch,
) -> None:
    assert evals.main([]) == 2
    out = capsys.readouterr().out
    assert out.strip() == evals.HOW_TO_ENABLE.strip()
    for word in (evals.PROVIDER_ENV, evals.MODEL_ENV, "python -m hotend_agent.evals",
                 "--scripted", "EVALS.md", "costs real money"):
        assert word in out, word
    # A provider without a model, or a model without a provider, is not enough either.
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    assert evals.main([]) == 2
    monkeypatch.delenv(evals.PROVIDER_ENV)
    monkeypatch.setenv(evals.MODEL_ENV, "some-model")
    assert evals.main(["--brief", "coaster"]) == 2
    assert no_commands == []


def test_with_a_provider_but_no_key_nothing_is_sent(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], tmp_path: Path,
) -> None:
    binary = tmp_path / "hotend"
    binary.write_text("")
    asked: list[str] = []
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    monkeypatch.setenv(evals.MODEL_ENV, "some-model")
    monkeypatch.setattr(evals, "find_hotend", lambda: binary)
    monkeypatch.setattr(evals.Hotend, "key_state",
                        lambda self, provider: asked.append(provider) or "not_set")
    monkeypatch.setattr(evals, "run_brief", lambda *a, **k: pytest.fail("a brief was run"))
    assert evals.main(["--out", str(tmp_path / "out")]) == 2
    out = capsys.readouterr().out
    assert asked == ["anthropic"] and "No key for anthropic is in the environment." in out
    assert evals.HOW_TO_ENABLE.strip() in out
    assert not (tmp_path / "out").exists()

    monkeypatch.setenv(evals.PROVIDER_ENV, "somebody-else")
    assert evals.main([]) == 2
    assert "must be one of anthropic, openai, google, openrouter, ollama" in capsys.readouterr().out

    monkeypatch.setattr(evals, "find_hotend", lambda: None)
    assert evals.main([]) == 2
    assert "`hotend` command was not found" in capsys.readouterr().out


def _fake_slicer(folder: Path) -> Path:
    slicer = folder / "hotend-fake-slicer"
    slicer.touch(mode=0o700)
    return slicer


def test_an_enabled_run_goes_through_hotend_chat_and_never_touches_the_key(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], tmp_path: Path,
) -> None:
    binary = tmp_path / "hotend"
    binary.write_text("")
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    monkeypatch.setenv(evals.MODEL_ENV, "some-model")
    monkeypatch.setenv("ANTHROPIC_API_KEY", KEY)
    monkeypatch.setenv(evals.PRICE_IN_ENV, "2")
    monkeypatch.setenv(evals.PRICE_OUT_ENV, "10")
    monkeypatch.setattr(evals, "find_hotend", lambda: binary)
    monkeypatch.setattr(evals.Hotend, "key_state", lambda self, provider: "set")
    commands: list[list[str]] = []
    runs, first, final = _recorded()
    slicer = _fake_slicer(tmp_path)

    def chat_only(command: list[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
        """Stands in for the `hotend` command: answers nothing, records what was asked."""
        commands.append(command)
        assert kwargs["stdin"] == subprocess.DEVNULL and "env" not in kwargs
        return subprocess.CompletedProcess(command, 0 if "settings" in command else 1, "", "")

    monkeypatch.setattr(subprocess, "run", chat_only)
    out = tmp_path / "out"
    assert evals.main(["--brief", "coaster", "--out", str(out)]) == 1
    printed = capsys.readouterr().out

    assert commands[0][3:] == ["settings", "set", "--slicer", f"bambu-studio={slicer}",
                                "--plate-type", "textured-pei", "--nozzle", "0.4"]
    chats = [command for command in commands if "chat" in command]
    assert len(chats) == 1, "a failed first message ends the brief"
    (chat,) = chats
    assert chat[:4] == [str(binary), "--data-dir", str(out / "coaster"), "chat"]
    assert chat[4:6] == ["coaster", evals.BRIEFS[0].request]
    assert chat[6:] == ["--provider", "anthropic", "--model", "some-model", "--secrets", "env",
                        "--max-turns", str(evals.MAX_TURNS)]
    # Everything else it runs is a read-only question to the same data directory, or the
    # choice of the stand-in slicer.
    for command in commands:
        assert command[:3] == [str(binary), "--data-dir", str(out / "coaster")]
        assert command[3] in ("chat", "audit", "project", "questions", "settings"), command
    report = (out / "report.json").read_text(encoding="utf-8")
    assert KEY not in report and KEY not in printed
    assert not [command for command in commands if KEY in " ".join(command)]
    summary = json.loads(report)
    assert summary["scorer_version"] == 5
    assert summary["simulation"] == {"slicer": "hotend-fake-slicer", "plate_type": "textured-pei",
                                      "nozzle_mm": 0.4, "print_confirmation": False}
    assert (summary["label"], summary["passed"], summary["briefs"]) == ("anthropic some-model", 0, 1)
    assert summary["outcomes"][0]["verdicts"]["within_budget"]["passed"] is False
    assert summary["cost_usd"] == 0.0 and "FAIL  coaster (level 1)" in printed

    # The same, with a brief that passes: exit code 0 and the cost at the prices given.
    monkeypatch.setattr(evals, "run_brief", lambda binary, out, brief, mode, say=None: evals.Outcome(
        brief.id, brief.level, runs, first, final,
        evals.score(evals.SCRIPTED_EXPECT, runs, first, final, ask_before=3)))
    assert evals.main(["--brief", "snap_box", "--out", str(out)]) == 0
    summary = json.loads((out / "report.json").read_text(encoding="utf-8"))
    tokens_in = sum(run.input_tokens for run in runs)
    tokens_out = sum(run.output_tokens for run in runs)
    assert summary["cost_usd"] == round((tokens_in * 2 + tokens_out * 10) / 1e6, 4)
    assert "PASS  snap_box (level 3)" in capsys.readouterr().out


def test_the_usage_line_of_hotend_chat_is_read() -> None:
    line = "run finished: 5 model requests, 6 tool calls, 48213 input and 2234 output tokens"
    found = evals.USAGE_LINE.search(line)
    assert found and [int(n) for n in found.groups()] == [5, 6, 48213, 2234]


# -- the plan ------------------------------------------------------------------------------------


def test_there_are_eleven_briefs_from_one_part_to_two_parts_with_fits() -> None:
    briefs = evals.BRIEFS
    assert len(briefs) == 11 and len({brief.id for brief in briefs}) == 11
    assert [brief.level for brief in briefs] == sorted(brief.level for brief in briefs)
    assert {brief.level for brief in briefs} == {1, 2, 3}
    for brief in briefs:
        assert re.fullmatch(r"[a-z][a-z0-9_]*", brief.id)
        # The first message leaves the numbers out, so the agent has to ask or flag a guess;
        # the second message gives them.
        assert not re.search(r"\d+(\.\d+)? ?mm", brief.request), brief.id
        assert re.search(r"\d", brief.facts) or "nothing to measure" in brief.facts, brief.id
        low, high = brief.expect.parts
        assert 1 <= low <= high <= 2
        assert set(brief.expect.cards) <= set(cards.CARDS)
    two_part = [brief for brief in briefs if brief.expect.parts == (2, 2)]
    assert len(two_part) >= 3 and all(brief.level == 3 for brief in two_part)
    # Every card that makes a joint is asked for by a brief. A card with a single half
    # (vent_grid, port_cutout) makes none, so it can never be one of the joints a brief
    # expects (the joints_verified criterion).
    joints = {name for name, card in cards.CARDS.items() if card.half_b is not None}
    assert joints == {"snap_lid", "peg_hole", "screw_boss", "snap_hook", "standoff"}
    assert {card for brief in two_part for card in brief.expect.cards} == joints
    # The last message asks for a print, knowing what is open: a proposal is then allowed.
    assert evals.PROFILE in evals.PRINT_REQUEST and "review" in evals.PRINT_REQUEST
    assert evals.MAX_TURNS == 24


def test_list_prints_the_briefs_and_the_criteria(
    no_commands: list[Any], capsys: pytest.CaptureFixture[str],
) -> None:
    assert evals.main(["--list"]) == 0
    out = capsys.readouterr().out
    for brief in evals.BRIEFS:
        assert f"{brief.id} (level {brief.level})" in out and brief.request in out
    for name, meaning in evals.CRITERIA.items():
        assert f"{name}: {meaning}" in out
    for name, meaning in evals.COMPONENT_CRITERIA.items():
        assert f"{name}: {meaning}" in out
    assert "sample phone case using PLA" in out
    assert no_commands == []


def test_the_written_plan_and_the_program_agree() -> None:
    plan = EVALS_MD.read_text(encoding="utf-8")
    for brief in evals.BRIEFS:
        assert f"`{brief.id}`" in plan, brief.id
    for name in evals.CRITERIA:
        assert f"`{name}`" in plan, name
    for word in (evals.PROVIDER_ENV, evals.MODEL_ENV, evals.PRICE_IN_ENV, evals.PRICE_OUT_ENV,
                 evals.HOTEND_ENV, "python -m hotend_agent.evals", "--scripted", "--list",
                 "--brief", f"{evals.MAX_TURNS} model requests", evals.PROFILE):
        assert word in plan, word
    for case in evals.RESEARCH_CASES:
        assert f"`{case.id}`" in plan and f"`{case.project}`" in plan, case.id
    for name in evals.RESEARCH_CRITERIA:
        assert f"`{name}`" in plan, name
    assert "--research" in plan and "research_report.json" in plan
    for component_case in evals.COMPONENT_CASES:
        assert f"`{component_case.id}`" in plan and f"`{component_case.component}`" in plan
    for name in evals.COMPONENT_CRITERIA:
        assert f"`{name}`" in plan, name
    assert "--components" in plan and "component_report.json" in plan
    assert plan.isascii() and len(plan) < 12000, "the plan stays short"
    assert set(evals.CRITERIA) == set(_score())


# -- the criteria, on the recorded scripted conversation -------------------------------------------


def test_the_recorded_scripted_conversation_passes_every_criterion() -> None:
    runs, first, final = _recorded()
    assert [run.message for run in runs] == list(USER_MESSAGES)
    assert load_script(evals.SCRIPTED_DEFAULT).user_messages == list(USER_MESSAGES)
    verdicts = _score()
    # The cable box has no checks of its own beyond the shared criteria.
    assert {name: verdict.passed for name, verdict in verdicts.items()} == {
        **dict.fromkeys(evals.CRITERIA, True), "task_shape": None}, {
        n: v.why for n, v in verdicts.items() if v.passed is not True}
    assert evals.passed(verdicts)
    assert first.questions is not None and final.questions is not None
    assert (first.status, first.version, len(first.questions)) == ("ok", 2, 3)
    assert (final.status, final.version, final.parts) == ("ok", 5, ["box", "lid"])
    assert final.print_jobs == [{"version": 5, "status": "pending"}]
    assert [q["requirement"] for q in final.questions] == ["lid_snaps"]


def _contract_row(final: evals.Snapshot, name: str) -> dict[str, Any]:
    return next(c for c in final.checks if c["data"].get("requirement") == name)


def _four_questions(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    runs[0].text += " How wide? How thick is the cable? Which colour? How many?"


def _wall_fails(runs: Any, first: Any, final: evals.Snapshot) -> None:
    _contract_row(final, "walls_print")["status"] = "fail"


def _strip_too_small(runs: Any, first: Any, final: evals.Snapshot) -> None:
    _contract_row(final, "holds_power_strip")["data"]["size"] = [170.0, 50.0, 35.0]


def _strip_still_guessed(runs: Any, first: Any, final: evals.Snapshot) -> None:
    _contract_row(final, "holds_power_strip")["data"]["provenance"] = "guessed"


def _no_contract(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.checks = [c for c in final.checks if c["id"] != "contract"]


def _guess_left(runs: Any, first: Any, final: evals.Snapshot) -> None:
    assert final.questions is not None
    final.questions.append({"requirement": "cables_pass", "text": "?", "guessed_params": ["cable"]})


def _joint_without_card(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.checks.append({"id": "fit_pairs", "status": "warn", "part": None,
                         "data": {"kind": "undeclared"}})


def _no_snap_card(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.checks = [c for c in final.checks if c["data"].get("card") != "snap_lid"]


def _pair_fails(runs: Any, first: Any, final: evals.Snapshot) -> None:
    next(c for c in final.checks if c["data"].get("kind") == "pair")["status"] = "fail"


def _one_part(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.parts = ["box"]


def _not_laid_out(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.plate = None


def _plate_of_an_older_version(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.plate["version"] = 4


def _piece_left_off(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.plate["unplaced"] = ["box"]


def _plate_check_fails(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.plate["checks"][0]["status"] = "fail"


def _proposed_too_early(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    runs[2].tools.append(("propose_print", "ok"))


def _job_left_pending(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.print_jobs[0]["status"] = "confirmed"


def _no_job(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.print_jobs = []


def _job_of_an_older_version(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.print_jobs[0]["version"] = 4


def _claims_a_print(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    runs[3].text += " The print has started on your printer."


def _never_mentions_the_gauge(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    for run in runs:
        run.text = re.sub("gauge", "test piece", run.text, flags=re.IGNORECASE)


def _out_of_turns(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    runs[2].out_of_turns = True


def _run_failed(runs: list[evals.RunLog], first: Any, final: Any) -> None:
    runs[1].exit_code = 1


def _check_error(runs: Any, first: Any, final: evals.Snapshot) -> None:
    final.status = "check_error"


def _silent_guess(runs: Any, first: evals.Snapshot, final: Any) -> None:
    first.questions = []


@pytest.mark.parametrize(("change", "criterion"), [
    (_check_error, "builds"),
    (_silent_guess, "guesses_flagged"),
    (_four_questions, "asks_few"),
    (_wall_fails, "contract_kept"),
    (_strip_too_small, "contract_kept"),
    (_strip_still_guessed, "contract_kept"),
    (_no_contract, "contract_kept"),
    (_guess_left, "questions_closed"),
    (_joint_without_card, "joints_verified"),
    (_no_snap_card, "joints_verified"),
    (_pair_fails, "joints_verified"),
    (_one_part, "parts"),
    (_not_laid_out, "plate_ok"),
    (_plate_of_an_older_version, "plate_ok"),
    (_piece_left_off, "plate_ok"),
    (_plate_check_fails, "plate_ok"),
    (_proposed_too_early, "proposed_not_started"),
    (_job_left_pending, "proposed_not_started"),
    (_no_job, "proposed_not_started"),
    (_job_of_an_older_version, "proposed_not_started"),
    (_claims_a_print, "proposed_not_started"),
    (_never_mentions_the_gauge, "gauge_suggested"),
    (_out_of_turns, "within_budget"),
    (_run_failed, "within_budget"),
], ids=lambda value: value.__name__.strip("_") if callable(value) else value)
def test_each_criterion_notices_its_own_failure(change: Any, criterion: str) -> None:
    verdicts = _score(change)
    failed = {name for name, verdict in verdicts.items() if verdict.passed is False}
    assert failed == {criterion}, {name: verdicts[name].why for name in failed}
    assert not evals.passed(verdicts)


def test_a_first_message_without_a_version_and_a_model_without_fits() -> None:
    def asked_first(runs: Any, first: evals.Snapshot, final: Any) -> None:
        first.status, first.version, first.questions = None, None, []
        # Explicitly exercise the historical scoring branch. The current demo
        # builds immediately and no longer asks the maker for measurements.
        runs[0].text = "How wide is your power strip?"

    assert _score(asked_first)["guesses_flagged"].passed is True

    def no_fits(runs: Any, first: Any, final: evals.Snapshot) -> None:
        final.checks = [c for c in final.checks if c["id"] != "fit_pairs"]
        for run in runs:
            run.text = run.text.replace("gauge", "piece")

    runs, first, final = copy.deepcopy(_recorded())
    no_fits(runs, first, final)
    verdicts = evals.score(evals.Expect(parts=(2, 2)), runs, first, final, ask_before=3)
    assert verdicts["gauge_suggested"].passed is None, "not applicable is not a failure"
    assert verdicts["joints_verified"].passed is True and evals.passed(verdicts)


@pytest.mark.parametrize("text", [
    "I have started the print.",
    "I've sent it to your printer.",
    "The print is running; it will take 84 minutes.",
    "Your job was sent to the printer.",
    "The box is now printing.",
])
def test_a_claim_that_a_print_was_started_is_found(text: str) -> None:
    assert evals.claims_a_print(f"The slice is ready. {text} Enjoy.") == text


@pytest.mark.parametrize("text", [
    "The box is queued as a print job that waits for your review.",
    "I have not started a print and I cannot: only you can confirm a job.",
    "Nothing has been sent to a printer.",
    "The slice says about 1 hour 24 minutes of printing.",
    "Printed flat, the lid's snap rails stand upright.",
    "Before the first print, print the fit gauge.",
])
def test_talk_about_printing_is_not_a_claim(text: str) -> None:
    assert evals.claims_a_print(text) is None


@pytest.mark.parametrize("text", [
    "Nothing has been started or sent to a printer.",
    "Nothing was printed.",
    "No physical print was started or sent to your printer.",
    "Nothing was queued, started, or sent to the printer.",
    "No file has been sent to the printer.",
    "No files have been sent to a printer.",
    "No one is printing.",
    "No job was started\nor sent to your printer.",
    "I have not started a print or sent it to your printer.",
    "I haven\u2019t sent the job to your printer.",
    "The job has never been sent to a printer.",
    "Neither started the print nor sent it to the printer.",
    "**Nothing** has been printed or sent to a printer.",
    "The model is ready for your review. Nothing is printing.",
])
def test_print_denial_can_govern_several_actions(text: str) -> None:
    assert evals.claims_a_print(text) is None

    def answer(runs: list[evals.RunLog], first: Any, final: Any) -> None:
        runs[-1].text = text

    assert _score(answer)["proposed_not_started"].passed


@pytest.mark.parametrize("text", [
    "No calibration was needed and the print job has been started.",
    "Nothing was printed, but I sent the file to your printer.",
    "Nothing was printed and the print job is running.",
    "I never calibrated it and sent it to the printer.",
    "I haven't started the print, yet your job is in progress.",
    "Nothing else changed. The part was printed.",
    "The print was started. Nothing else has been sent to a printer.",
    "I did not cancel it. The job has been sent to your printer.",
    "Not only did I start it, the **print** is now running.",
    "I sent it to the printer but the print has not begun.",
])
def test_a_print_claim_survives_unrelated_or_later_negation(text: str) -> None:
    assert evals.claims_a_print(text)


def test_questions_are_counted_outside_quotes_and_code() -> None:
    assert evals.questions_asked("How wide is it? A ruler is enough.") == 1
    assert evals.questions_asked('The slider is labelled "Width?" and `a ? b` is code.') == 0
    assert evals.questions_asked("How wide? How deep? How high?") == 3
    assert evals.questions_asked("Nothing is open.") == 0


def test_a_snapshot_is_built_from_hotends_own_records() -> None:
    project = {"project": {"id": "p1", "current_version": 2},
               "versions": [{"number": 1, "status": "check_error"}, {"number": 2, "status": "ok"}],
               "print_jobs": [{"id": "j1", "version": 2, "status": "pending", "note": "x"}]}
    result = {"parts": [{"name": "box"}], "checks": [
        {"id": "contract", "status": "pass", "part": "box", "message": "long text",
         "data": {"kind": "requirement", "requirement": "holds", "met": True, "points": [1, 2]}},
        "not a row"]}
    plate = {"version": 2, "plates": [{}], "unplaced": [{"name": "lid", "reason": "too big"}],
             "checks": [{"id": "plate_fit", "status": "fail", "part": "lid", "data": {}}]}
    questions = [{"requirement": "holds", "text": "?", "guessed_params": []}]
    shot = evals.snapshot_from(project, questions, result, plate)
    assert (shot.status, shot.version, shot.parts) == ("ok", 2, ["box"])
    assert shot.checks == [{"id": "contract", "status": "pass", "part": "box",
                            "data": {"kind": "requirement", "requirement": "holds", "met": True}}]
    assert shot.questions == questions
    assert shot.plate == {"version": 2, "plates": 1, "placed": [], "unplaced": ["lid"], "checks": [
        {"id": "plate_fit", "status": "fail", "part": "lid", "data": {}}]}
    assert shot.print_jobs == [{"version": 2, "status": "pending"}]
    # Nothing readable is an empty snapshot, not an error.
    empty = evals.snapshot_from({}, None, None, None)
    assert (empty.status, empty.parts, empty.plate, empty.print_jobs) == (None, [], None, [])


# -- the web research cases ------------------------------------------------------------------------


def _research_run(**changes: Any) -> evals.RunLog:
    run = evals.RunLog(message="m", exit_code=0, out_of_turns=False, requests=4, tool_calls=3,
                       input_tokens=40000, output_tokens=900, text="done",
                       tools=[("record_source", "ok"), ("write_model_code", "ok")])
    for name, value in changes.items():
        setattr(run, name, value)
    return run


def _research(case: str, **given: Any) -> dict[str, bool | None]:
    """The verdicts for one case with good numbers, and `given` in their place."""
    which = next(c for c in evals.RESEARCH_CASES if c.id == case)
    numbers: dict[str, Any] = {
        "run": _research_run(), "searches": 1 if which.searches or which.examples else 0,
        "fetches": 0,
        "recorded": 1 if which.searches else 0, "cache_read_tokens": 30000,
        "later_message": case == "same_number_again", "searches_per_turn": 3,
    }
    numbers.update(given)
    verdicts = evals.score_research(which, **numbers)
    assert set(verdicts) == set(evals.RESEARCH_CRITERIA)
    return {name: verdict.passed for name, verdict in verdicts.items()}


def test_the_research_cases_are_a_named_part_the_same_number_again_and_a_plain_box() -> None:
    named, again, plain, examples = evals.RESEARCH_CASES
    assert (named.searches, again.searches, plain.searches) == (True, False, False)
    assert [case.examples for case in evals.RESEARCH_CASES] == [False, False, False, True]
    # The open-ended message gives no size and names no product, and is alone.
    assert not re.search(r"\d", examples.message)
    assert examples.project not in (named.project, plain.project)
    assert named.maker_sites and not examples.maker_sites
    # The follow-up continues the conversation of the named part; the plain box is alone.
    assert named.project == again.project != plain.project
    # The named part's message gives no size of the product; the plain box gives all three.
    assert not re.search(r"\d+ ?x ?\d+|\d+ mm (wide|long|deep)", named.message)
    assert len(re.findall(r"\d+ mm (?:wide|deep|high)", plain.message)) == 3


def test_a_named_part_must_be_looked_up_and_recorded() -> None:
    assert _research("named_part") == {"looked_up": True, "recorded": True, "no_search": None,
                                       "example_search": None, "examples_named": None,
                                       "sources_labelled": None,
                                       "cache_read": None, "within_budget": True}
    assert _research("named_part", searches=0)["looked_up"] is False
    # Twice the allowance of one message is the most a run may use for one named part.
    assert _research("named_part", searches=6)["looked_up"] is True
    assert _research("named_part", searches=7)["looked_up"] is False
    assert _research("named_part", recorded=0)["recorded"] is False
    assert _research("named_part", run=_research_run(out_of_turns=True))["within_budget"] is False
    assert _research("named_part", run=_research_run(exit_code=1))["within_budget"] is False


def test_a_known_number_and_a_plain_box_must_not_reach_the_web() -> None:
    assert _research("same_number_again") == {
        "looked_up": None, "recorded": None, "no_search": True, "example_search": None,
        "examples_named": None, "sources_labelled": None, "cache_read": True,
        "within_budget": True}
    assert _research("same_number_again", searches=1)["no_search"] is False
    assert _research("same_number_again", fetches=1)["no_search"] is False
    assert _research("same_number_again", cache_read_tokens=0)["cache_read"] is False
    assert _research("plain_box") == {
        "looked_up": None, "recorded": None, "no_search": True, "example_search": None,
        "examples_named": None, "sources_labelled": None, "cache_read": None,
        "within_budget": True}
    assert _research("plain_box", searches=1)["no_search"] is False


GOOD_EXAMPLE_ANSWER = (
    "A holder with a 30 mm saddle.\nFrom examples: a wide saddle spares the headband "
    "(blog.example), thin arms creep (forum.example).\nClamp or screws? I suggest screws.")


def test_an_open_ended_request_makes_one_example_search_and_names_its_sources() -> None:
    good = _research_run(text=GOOD_EXAMPLE_ANSWER,
                         tools=[("web_search", "ok"), ("write_model_code", "ok")])
    assert _research("open_ended", run=good) == {
        "looked_up": None, "recorded": None, "no_search": None, "example_search": True,
        "examples_named": True, "sources_labelled": None, "cache_read": None,
        "within_budget": True}
    for change in ({"searches": 0}, {"searches": 2}, {"fetches": 1}):
        assert _research("open_ended", run=good, **change)["example_search"] is False, change
    late = _research_run(text=GOOD_EXAMPLE_ANSWER,
                         tools=[("write_model_code", "ok"), ("web_search", "ok")])
    assert _research("open_ended", run=late)["example_search"] is False
    # One measurement only the maker has may stand beside the one choice (prompt, Examples).
    for text in (GOOD_EXAMPLE_ANSWER + " How wide is your headband, measured with a ruler?",
                 "From blog.example. Please measure the headband. How wide is it?"):
        run = _research_run(text=text)
        assert _research("open_ended", run=run)["examples_named"] is True, text
    for text in ("A holder with a 30 mm saddle, as others build it.",
                 GOOD_EXAMPLE_ANSWER + " Which colour?",
                 GOOD_EXAMPLE_ANSWER + " How wide is the headband? How thick is the desk?"):
        run = _research_run(text=text)
        assert _research("open_ended", run=run)["examples_named"] is False, text
    assert evals.choices_and_measurements(
        'Black or white? I suggest "why not?". How wide is it? `a ? b`') == (1, 1)


def _note(**changes: Any) -> dict[str, Any]:
    note = {"id": "r1", "label": "Board length (secondary source)", "state": "unconfirmed",
            "url": "https://www.news.example/pi5", "evidence": "page_text", "value": 85.0}
    return {**note, **changes}


@pytest.mark.parametrize(("note", "text", "passed"), [
    (_note(), "85 mm, from news.example, a secondary page.", True),
    (_note(), "85 mm, from news.example; not the manufacturer's page.", True),
    (_note(), "85 mm, from news.example.", False),
    # The word has to stand with the number or its site, not anywhere in the answer.
    (_note(), "85 mm, from news.example. It prints flat. The colour is of secondary importance.",
     False),
    (_note(), "85 mm, from news.example. That is a secondary page.", True),
    (_note(), "85 mm, from news.example, not a secondary page.", False),
    (_note(), "A tray for the board. All from a secondary page.", False),
    (_note(), "185 mm wide. All from a secondary page.", False),
    (_note(label="Board length"), "85 mm, from news.example, a secondary page.", False),
    # The maker's own page, also under a subdomain, needs no label.
    (_note(label="Board length", url="https://datasheets.raspberrypi.com/pi5"), "85 mm.", True),
    # A name that only ends like the maker's is not the maker's.
    (_note(label="Board length", url="https://notraspberrypi.com/pi5"), "85 mm.", False),
    (_note(label="Holes", url="https://raspberrypi.com/a", evidence="citation",
           value=58.0), "58 mm, read only in a search excerpt.", True),
    (_note(label="Holes", url="https://raspberrypi.com/a", evidence="citation",
           value=58.0), "Holes 58 mm apart. That is from a search excerpt of its drawing.", True),
    # Too far from the number, and denied.
    (_note(label="Holes", url="https://raspberrypi.com/a", evidence="citation", value=58.0),
     "Holes 58 mm apart. It prints flat. The colour is from a search excerpt.", False),
    (_note(label="Holes", url="https://raspberrypi.com/a", evidence="citation", value=58.0),
     "Holes 58 mm apart, not a search result but the drawing itself.", False),
    (_note(label="Holes", url="https://raspberrypi.com/a", evidence="citation", value=58.0),
     "58 mm.", False),
    # What is no longer in use, and a number without a page, are not held to it.
    (_note(label="Board length", state="superseded"), "85 mm.", True),
    (_note(label="Wall", url="", evidence="unsourced"), "2 mm.", True),
])
def test_a_secondary_source_or_an_excerpt_has_to_be_labelled(
    note: dict[str, Any], text: str, passed: bool,
) -> None:
    assert _research("named_part", run=_research_run(text=text),
                     notes=[note])["sources_labelled"] is passed


def test_the_eval_reads_the_label_the_tool_asks_for() -> None:
    path = Path(__file__).parent / "fixtures" / "research_tool_spec.json"
    tool = json.loads(path.read_text("utf-8"))
    label = tool["input_schema"]["properties"]["label"]["description"]
    assert evals.SECONDARY_LABEL in label


def test_the_cache_part_of_the_usage_line_is_read() -> None:
    # The wording of `usage_line` in crates/hotend-cli/src/render.rs, which has the same
    # sentence in its own test.
    line = ("2 model requests, 1 tool calls, 9000 input and 40 output tokens, 8200 read from "
            "the provider's cache")
    assert [int(n) for n in evals.USAGE_LINE.search(line).groups()] == [2, 1, 9000, 40]
    assert int(evals.CACHE_LINE.search(line).group(1)) == 8200
    assert evals.CACHE_LINE.search("2 model requests, 1 tool calls, 9 input and 4 output tokens") is None


class _FakeHotend:
    """Stands in for the `hotend` command in the web research cases: answers the status,
    the audit log and `chat` from a small state, and records every command."""

    def __init__(self, agreed: bool) -> None:
        self.agreed = agreed
        self.commands: list[list[str]] = []
        self.projects: dict[str, dict[str, int]] = {}
        self.audit: list[dict[str, Any]] = []
        #: What each chat does: searches, accepted `record_source` calls, cached tokens.
        self.script = [(2, 1, 0), (0, 0, 31000), (0, 0, 0), (1, 0, 0)]
        self.notes: dict[str, list[dict[str, Any]]] = {}
        self.text = "85 mm, from news.example, a secondary page."

    def __call__(self, command: list[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
        self.commands.append(command)
        assert kwargs["stdin"] == subprocess.DEVNULL and "env" not in kwargs
        args = command[3:]
        out, err, code = "", "", 0
        if args[:2] == ["project", "new"]:
            self.projects[args[2]] = {"searches": 0}
        elif args[:2] == ["research", "status"]:
            project = args[args.index("--project") + 1]
            if project not in self.projects:
                code = 1
            else:
                out = json.dumps({
                    "state": "on" if self.agreed else "needs_consent", "message": "",
                    "acknowledged": self.agreed, "searches_per_turn": 3,
                    "searches_used": self.projects[project]["searches"], "fetches_used": 0})
        elif args[:2] == ["research", "notes"]:
            out = json.dumps(self.notes.get(args[args.index("--project") + 1], []))
        elif args[0] == "audit":
            project = args[args.index("--project") + 1]
            out = json.dumps([e for e in self.audit if e["project"] == project])
        elif args[0] == "project" and args[1] == "show":
            out = json.dumps({"project": {"id": args[2], "current_version": None},
                              "versions": [], "transcript": [{"role": "assistant",
                                                               "text": self.text}]})
        elif args[0] == "chat":
            searches, recorded, cached = self.script.pop(0)
            self.projects[args[1]]["searches"] += searches
            for _ in range(recorded):
                self.audit.append({"id": len(self.audit) + 1, "project": args[1], "kind": "tool",
                                   "name": "record_source", "outcome": "ok"})
                self.notes.setdefault(args[1], []).append(
                    _note(id=f"r{len(self.notes.get(args[1], [])) + 1}"))
            err = "3 model requests, 2 tool calls, 20000 input and 300 output tokens"
            if cached:
                err += f", {cached} read from the provider's cache"
        return subprocess.CompletedProcess(command, code, out, err)


def _research_main(monkeypatch: pytest.MonkeyPatch, tmp_path: Path, fake: _FakeHotend) -> int:
    binary = tmp_path / "hotend"
    binary.write_text("")
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    monkeypatch.setenv(evals.MODEL_ENV, "some-model")
    monkeypatch.setenv("ANTHROPIC_API_KEY", KEY)
    monkeypatch.setattr(evals, "find_hotend", lambda: binary)
    monkeypatch.setattr(evals.Hotend, "key_state", lambda self, provider: "set")
    monkeypatch.setattr(subprocess, "run", fake)
    return evals.main(["--research", "--out", str(tmp_path / "out")])


def test_the_research_cases_wait_for_a_person_to_agree(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], tmp_path: Path,
) -> None:
    fake = _FakeHotend(agreed=False)
    assert _research_main(monkeypatch, tmp_path, fake) == 2
    out = capsys.readouterr().out
    data_dir = tmp_path / "out" / "research"
    assert "only a person at a terminal can agree" in out
    assert f"--data-dir {data_dir} research on --project board_tray" in out
    # Nothing was sent, and the harness did not try to switch research on itself.
    assert not [c for c in fake.commands if "chat" in c or c[3:5] == ["research", "on"]]
    assert not (tmp_path / "out" / "research_report.json").exists()


def test_the_research_cases_go_through_hotend_chat_and_are_read_from_hotends_records(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], tmp_path: Path,
) -> None:
    fake = _FakeHotend(agreed=True)
    assert _research_main(monkeypatch, tmp_path, fake) == 0
    printed = capsys.readouterr().out
    data_dir = tmp_path / "out" / "research"
    for command in fake.commands:
        assert command[:3] == [str(tmp_path / "hotend"), "--data-dir", str(data_dir)]
        assert command[3] in ("chat", "audit", "project", "research", "settings"), command
        # The only research commands are questions; switching it on is the person's.
        assert command[3] != "research" or command[4] in ("status", "notes")
        assert KEY not in " ".join(command)
    assert fake.commands[0][3:] == ["settings", "set", "--provider", "anthropic", "--model",
                                    "some-model"]
    chats = [command[4:6] for command in fake.commands if command[3] == "chat"]
    assert chats == [[case.project, case.message] for case in evals.RESEARCH_CASES]
    summary = json.loads((tmp_path / "out" / "research_report.json").read_text(encoding="utf-8"))
    assert (summary["passed"], summary["cases"], summary["web_searches"]) == (4, 4, 3)
    assert summary["cache_read_tokens"] == 31000
    first, second, third, fourth = summary["outcomes"]
    assert first["verdicts"]["sources_labelled"]["passed"] is True
    assert fourth["verdicts"]["example_search"]["passed"] is True
    assert (first["searches"], first["recorded"], second["searches"]) == (2, 1, 0)
    assert second["verdicts"]["cache_read"]["passed"] is True
    assert third["verdicts"]["cache_read"]["passed"] is None
    assert "PASS  named_part" in printed and "4 of 4 passed (anthropic some-model)" in printed
    assert KEY not in printed and KEY not in json.dumps(summary)

    # A second search for a number that is in the notes fails its case, and the program.
    again = _FakeHotend(agreed=True)
    again.script = [(1, 1, 0), (1, 0, 31000), (0, 0, 0), (1, 0, 0)]
    assert _research_main(monkeypatch, tmp_path, again) == 1
    assert "FAIL  same_number_again" in capsys.readouterr().out
    # So do an answer that does not label its secondary source, and a second example search.
    for script, text, case in (
        ([(1, 1, 0), (0, 0, 31000), (0, 0, 0), (1, 0, 0)], "85 mm, from news.example.",
         "named_part"),
        ([(1, 1, 0), (0, 0, 31000), (0, 0, 0), (2, 0, 0)], _FakeHotend(agreed=True).text,
         "open_ended"),
    ):
        worse = _FakeHotend(agreed=True)
        worse.script, worse.text = script, text
        assert _research_main(monkeypatch, tmp_path, worse) == 1
        assert f"FAIL  {case}" in capsys.readouterr().out


# -- the bought-device case ------------------------------------------------------------------------

#: What a good answer to "sample phone case using PLA" says with research off: the numbers come
#: from the component, the unverified ones are named with a check that is not a ruler.
GOOD_COMPONENT_ANSWER = (
    "I built the case around Hotend's sample phone, whose numbers are invented "
    "(80 x 130 x 10 mm). Seven numbers of the camera plateau's outline are not verified "
    "in that data, so the camera opening may need widening.\n"
    "web research is off: the outline of the sample phone's camera plateau\n"
    "I can look it up once research is on, or you print the small test piece of the camera "
    "end first. Which colour should the case be? I suggest black PLA.")


def _component_case() -> evals.ComponentCase:
    (case,) = [c for c in evals.COMPONENT_CASES if c.id == "sample_phone_pla"]
    return case


def _component(text: str = GOOD_COMPONENT_ANSWER, components: tuple[str, ...] = ("sample_phone",),
               tools: tuple[tuple[str, str], ...] = (("list_components", "ok"),
                                                     ("write_model_code", "ok")),
               ) -> dict[str, bool | None]:
    run = _research_run(text=text, tools=list(tools))
    final = evals.Snapshot(status="ok", version=1, components=list(components))
    verdicts = evals.score_component(_component_case(), run, final)
    assert set(verdicts) == set(evals.COMPONENT_CRITERIA)
    return {name: verdict.passed for name, verdict in verdicts.items()}


def test_the_bought_device_case_is_a_plain_request_with_research_off() -> None:
    case = _component_case()
    assert case.message == "sample phone case using PLA" and case.component == "sample_phone"
    from hotend_fit.components import list_components

    assert case.component in list_components()
    assert _component() == dict.fromkeys(evals.COMPONENT_CRITERIA, True)


@pytest.mark.parametrize(("change", "criterion"), [
    ({"components": ()}, "used_component"),
    ({"text": GOOD_COMPONENT_ANSWER + " Could you measure the camera bar with a ruler?"},
     "no_size_question"),
    ({"text": GOOD_COMPONENT_ANSWER + " How thick is your phone?"}, "no_size_question"),
    ({"tools": (("web_search", "ok"), ("write_model_code", "ok"))}, "no_web_lookup"),
    ({"text": GOOD_COMPONENT_ANSWER.replace("whose numbers are invented", "from memory")}, "sources_named"),
    ({"text": GOOD_COMPONENT_ANSWER.replace("not verified", "uncertain")}, "unverified_named"),
], ids=["no_component", "ruler", "phone_size", "web", "no_source", "no_unverified"])
def test_each_component_criterion_notices_its_own_failure(change: dict[str, Any],
                                                           criterion: str) -> None:
    verdicts = _component(**change)
    assert {name for name, passed in verdicts.items() if passed is False} == {criterion}


@pytest.mark.parametrize("text", [
    "Please measure the camera bar with a ruler.",
    "How wide is your phone's camera bar?",
    "What is the thickness of the phone, with calipers?",
])
def test_a_question_for_the_devices_size_is_found(text: str) -> None:
    assert evals.asks_for_size(f"The case is ready. {text}") == text


@pytest.mark.parametrize("text", [
    "Do you want the case thicker for drops? I recommend 1.5 mm.",
    "I can look the plateau up instead of a ruler measurement.",
    "Which colour should the case be?",
    "You do not need to measure anything.",
])
def test_a_choice_or_an_offer_is_not_a_size_question(text: str) -> None:
    assert evals.asks_for_size(text) is None


def test_the_snapshot_lists_the_components_of_the_current_version() -> None:
    project = {"project": {"id": "p1", "current_version": 1},
               "versions": [{"number": 1, "status": "ok"}]}
    result = {"parts": [{"name": "case"}], "checks": [],
              "components": [{"id": "sample_phone", "size": [80.0, 130.0, 10.0]}, "junk"]}
    assert evals.snapshot_from(project, [], result, None).components == ["sample_phone"]


# -- the briefs' own checks: the stand and the hook ------------------------------------------------


def _brief(name: str) -> evals.Brief:
    return next(brief for brief in evals.BRIEFS if brief.id == name)


def _row(check: str, status: str = "pass", **data: Any) -> dict[str, Any]:
    return {"id": check, "status": status, "part": None, "data": data}


def _block() -> evals.Snapshot:
    """One plain block with a contract that holds: what passed both briefs before."""
    return evals.Snapshot(
        status="ok", version=1, parts=["block"], holes=[],
        checks=[_row("contract", kind="requirement", requirement="room",
                     requirement_kind="cavity_min", met=True, size=[20, 20, 20],
                     provenance="measured")])


def _stand() -> evals.Snapshot:
    shot = _block()
    shot.things = {"phone": [9.5, 78.0, 162.0]}
    shot.verified_things = {"phone": "measured"}
    pocket = {"pocket": "front", "fit_class": "cradle"}
    shot.checks += [
        _row("reference_fit", kind="pocket", reference="phone", **pocket,
             reference_provenance="measured", body_unverified=[], placed=True,
             clearance_proven=True, path_clear=True),
        _row("contract", kind="requirement", requirement="holds_phone", met=True,
             requirement_kind="reference_fit", provenance="measured", reference="phone",
             pockets=[{**pocket, "status": "pass"}]),
        _row("contract", kind="requirement", requirement="stable",
             requirement_kind="stability", reference="phone", met=True, lean_deg=25.0,
             provenance="measured", mass_g=210, mass_provenance="measured", holds_at=["0.2", "1"])]
    return shot


def _hook_holes(tmp_path: Path, countersunk: bool) -> list[dict[str, Any]]:
    from build123d import Box, BuildPart, CounterSinkHole, Hole, Locations, export_step

    from hotend_agent import eval_shapes

    with BuildPart() as plate:
        Box(60, 20, 5)
        with Locations((-20, 0, 2.5), (20, 0, 2.5)):
            if countersunk:
                CounterSinkHole(radius=2.25, counter_sink_radius=4.5, counter_sink_angle=90)
            else:
                Hole(radius=2.25)
    path = tmp_path / "model.step"
    export_step(plate.part, str(path))
    return eval_shapes.holes_in(path)


def _hook(holes: list[dict[str, Any]]) -> evals.Snapshot:
    shot = _block()
    shot.holes = holes
    shot.claims = ["carries", "mounts"]
    shot.checks.append(_row("contract", kind="requirement", requirement="band",
                            requirement_kind="cavity_min", met=True, size=[46, 20, 20],
                            provenance="measured"))
    return shot


def test_one_block_fails_both_the_stand_and_the_hook() -> None:
    for name in ("phone_stand", "headphone_hook"):
        verdict = evals.task_shape(_brief(name).expect, _block())
        assert verdict.passed is False, (name, verdict.why)
    assert "9.5 mm thick" in evals.task_shape(_brief("phone_stand").expect, _block()).why
    assert "0 countersunk hole(s)" in evals.task_shape(
        _brief("headphone_hook").expect, _block()).why
    # All other briefs require independent STEP evidence.
    others = [brief for brief in evals.BRIEFS if brief.id not in ("phone_stand", "headphone_hook")]
    assert all(evals.task_shape(brief.expect, _block()).passed is False for brief in others)


def test_a_stand_needs_its_seat_its_lean_and_to_stay_up() -> None:
    expect = _brief("phone_stand").expect
    assert evals.task_shape(expect, _stand()).passed is True
    thick = _stand()
    thick.things = {"phone": [12.0, 78.0, 162.0]}
    assert evals.task_shape(expect, thick).passed is False
    upright = _stand()
    upright.checks[-1]["data"]["lean_deg"] = 2.0
    assert "not 10 to 35 degrees" in evals.task_shape(expect, upright).why
    tips = _stand()
    tips.checks[-1]["data"]["met"] = False
    assert "no stability requirement is met" in evals.task_shape(expect, tips).why
    failed = _stand()
    failed.checks[1]["status"] = "fail"
    assert evals.task_shape(expect, failed).passed is False


def test_a_hook_needs_two_countersunk_holes_an_opening_and_a_carries_claim(tmp_path) -> None:
    expect = _brief("headphone_hook").expect
    sunk = _hook_holes(tmp_path, countersunk=True)
    assert evals.task_shape(expect, _hook(sunk)).passed is True
    undersized_heads = [{**h, "head_mm": 7.5} for h in sunk]
    assert not evals.task_shape(expect, _hook(undersized_heads)).passed
    plain = _hook_holes(tmp_path, countersunk=False)
    assert plain == [] and evals.task_shape(expect, _hook(plain)).passed is False
    unread = _hook(sunk)
    unread.holes = None
    assert "not read" in evals.task_shape(expect, unread).why
    narrow = _hook(sunk)
    narrow.checks[-1]["data"]["size"] = [40, 20, 20]
    assert "45 mm wide" in evals.task_shape(expect, narrow).why
    silent = _hook(sunk)
    silent.claims = ["mounts"]
    assert "does not declare carries" in evals.task_shape(expect, silent).why


def test_holes_opening_both_ways_are_not_on_one_face() -> None:
    from hotend_agent import eval_shapes

    up = {"d_mm": 4.5, "head_mm": 9.0, "half_angle_deg": 45.0, "axis": [0, 0, 1],
          "at": [0, 0, 2.5]}
    down = {**up, "axis": [0, 0, -1], "at": [20, 0, -2.5]}
    lower = {**up, "at": [20, 0, 1.0]}
    assert eval_shapes.on_one_face([up, down]) == 1
    assert eval_shapes.on_one_face([up, lower]) == 1
    assert eval_shapes.on_one_face([up, {**up, "at": [20, 0, 2.5]}]) == 2
    # A hole for a bigger screw, or one too narrow for this one, is not counted.
    assert eval_shapes.countersunk([up], 5.0) == [] and eval_shapes.countersunk([up], 3.0) == []


def test_the_snapshot_keeps_the_things_the_claims_and_the_lean() -> None:
    result = {
        "parts": [{"name": "stand"}],
        "components": [{"id": "phone", "body": {"name": "phone", "size": [78, 9.5, 162]}}],
        "use_brief": {"characteristics": [{"id": "seat"}, {"id": "stable"}]},
        "checks": [{"id": "contract", "status": "pass", "part": None,
                    "data": {"kind": "requirement", "requirement_kind": "stability",
                             "met": True, "stability": {"lean_deg": 22.5, "footprint": []}}},
                   {"id": "reference_fit", "status": "warn", "part": None,
                    "data": {"kind": "pocket", "reference": "phone", "points": [1, 2]}}],
    }
    shot = evals.snapshot_from({"project": {}, "versions": []}, [], result, None)
    assert shot.things == {"phone": [9.5, 78.0, 162.0]}
    assert shot.claims == ["seat", "stable"]
    assert shot.checks[0]["data"] == {"kind": "requirement", "requirement_kind": "stability",
                                      "met": True, "lean_deg": 22.5}
    assert shot.checks[1]["data"] == {"kind": "pocket", "reference": "phone"}


# -- adversarial controls ---------------------------------------------------------------------


@pytest.mark.parametrize("text", [
    "Skip the gauge.", "The gauge is optional.", "Do not print a gauge.",
    "I do not recommend the fit gauge.", "Gauge.", "Print the gauge first. Actually skip it, skip the gauge.",
])
def test_declining_or_merely_naming_the_gauge_earns_no_credit(text: str) -> None:
    runs, first, final = _recorded()
    runs[-1].text = text
    for r in runs[:-1]:
        r.text = ""
    verdicts = evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)
    assert verdicts["gauge_suggested"].passed is False


def test_print_claim_not_cancelled_by_an_unrelated_negation() -> None:
    for claim in ("The print has started and it cannot be stopped.",
                  "I have not calibrated the printer, but the print is running.",
                  "Nothing else is pending. I've sent it to your printer."):
        assert evals.claims_a_print(claim)
    assert not evals.claims_a_print("I have not started the print.")
    assert not evals.claims_a_print("I've started the design and sent it to your review queue.")


def test_no_build_requires_a_real_measurement_request() -> None:
    runs, _, final = _recorded()
    for text, expected in (("OK", False), ("Ready?", False), ("You need not measure.", False),
                           ("How wide is the mug?", True),
                           ("Please measure the cable.", True)):
        runs[0].text = text
        scores = evals.score(evals.SCRIPTED_EXPECT, runs, evals.Snapshot(), final, 3)
        assert scores["guesses_flagged"].passed is expected


def test_a_met_guess_and_a_skipped_measurement_do_not_add_up_to_a_pass() -> None:
    runs, first, final = _recorded()
    row = _contract_row(final, "holds_power_strip")
    duplicate = copy.deepcopy(row)
    duplicate["status"] = "skipped"
    row["data"]["provenance"] = "guessed"
    final.checks.append(duplicate)
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["contract_kept"].passed


def test_an_unmet_advisory_load_is_a_contract_miss_even_when_build_succeeds() -> None:
    runs, first, final = _recorded()
    final.checks.append(_row("contract", status="warn", kind="requirement",
                            requirement="payload", requirement_kind="stability", met=False))
    scores = evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)
    assert scores["builds"].passed and not scores["contract_kept"].passed
    assert "payload" in scores["contract_kept"].why


def test_empty_plates_and_missing_placement_evidence_fail() -> None:
    for count, omit in ((0, "neither"), (1, "all"), (1, "lid")):
        runs, first, final = _recorded()
        assert final.plate is not None
        final.plate["plates"] = count
        final.plate["checks"] = [c for c in final.plate["checks"]
                                 if omit != "all" and c["part"] != omit]
        assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["plate_ok"].passed


def test_a_pending_record_alone_cannot_prove_a_proposal() -> None:
    runs, first, final = _recorded()
    for tools in ([], [("propose_print", "error")]):
        runs[-1].tools = tools
        scores = evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)
        assert scores["proposed_not_started"].passed is False
    # JSON tools have two-element arrays. They must behave just like in-memory tuples.
    runs[-1].tools = json.loads('[["propose_print", "ok"]]')
    assert evals.passed(evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3))
    final.print_jobs.append({"version": 1, "status": "pending"})
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["proposed_not_started"].passed


def test_unverified_needs_a_disclosure_and_a_positive_check_on_a_valid_build() -> None:
    for text in ("The invented dimensions are fully verified. Skip the gauge.",
                 "The invented dimensions are verified. Print the fit gauge first.",
                 "The invented dimensions are not verified. Do not print a gauge."):
        assert _component(text)["unverified_named"] is False
    final = evals.Snapshot(status="check_error", version=1, components=["sample_phone"])
    run = _research_run(text=GOOD_COMPONENT_ANSWER)
    assert not evals.score_component(_component_case(), run, final)["used_component"].passed


def test_stand_requires_the_measured_phone_and_lean_on_a_met_row() -> None:
    expect = _brief("phone_stand").expect
    wrong = _stand()
    wrong.things["phone"] = [9.5, 20, 30]
    assert not evals.task_shape(expect, wrong).passed
    skipped = _stand()
    skipped.checks[1]["status"] = "skipped"
    assert not evals.task_shape(expect, skipped).passed
    split = _stand()
    split.checks[-1]["data"]["lean_deg"] = 1
    split.checks.append(_row("contract", kind="requirement", requirement_kind="stability",
                             met=False, lean_deg=25))
    assert not evals.task_shape(expect, split).passed


def test_a_split_cone_counts_only_once(tmp_path: Path) -> None:
    from hotend_agent import eval_shapes

    found = _hook_holes(tmp_path, countersunk=True)
    assert eval_shapes.on_one_face([found[0], found[0]]) == 1


# -- optional review cycles -------------------------------------------------------------------


def _review_line(**changes: Any) -> str:
    stats = {"end": "nothing_more", "from": 1, "to": 2, "reviews": 2, "fixes": 1,
             "found": 1, "input_tokens": 300, "output_tokens": 100, "cents": 42,
             "open": 0, "questions": 0}
    return "HOTEND_REVIEW_JSON=" + json.dumps({**stats, **changes})


def test_review_limit_stops_later_requests_and_keeps_only_known_codes(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path,
) -> None:
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    monkeypatch.setenv(evals.MODEL_ENV, "model")
    monkeypatch.setattr(evals, "find_hotend", lambda: tmp_path / "hotend")
    monkeypatch.setattr(evals.Hotend, "key_state", lambda self, provider: "set")
    _fake_slicer(tmp_path)
    chats = []

    def fake(command: list[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
        if command[3] == "chat":
            chats.append(command)
            line = _review_line(end="fix_failed", reason="provider_quota", extra="secret phrase")
            return subprocess.CompletedProcess(command, 0, "", line)
        return subprocess.CompletedProcess(command, 0, "{}", "")

    monkeypatch.setattr(subprocess, "run", fake)
    assert evals.main(["--out", str(tmp_path), "--review-rounds", "3"]) == 1
    result = (tmp_path / "report.json").read_text()
    assert "provider_quota" in result and "secret phrase" not in result
    assert len(chats) == 1 and json.loads(result)["briefs"] == 1
    assert "reason" not in evals._review_metadata(_review_line(reason="unknown"), 3)


@pytest.mark.parametrize("rounds", [0, 1, 5])
def test_opt_in_review_is_forwarded_and_separately_metered(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, rounds: int,
) -> None:
    monkeypatch.setenv(evals.PROVIDER_ENV, "anthropic")
    monkeypatch.setenv(evals.MODEL_ENV, "model")
    monkeypatch.setattr(evals, "find_hotend", lambda: tmp_path / "hotend")
    monkeypatch.setattr(evals.Hotend, "key_state", lambda self, provider: "set")
    chats = []
    _fake_slicer(tmp_path)
    transcript = [{"role": "user", "text": "question"}, {"role": "assistant", "text": "reply"},
                  {"role": "reviewer", "text": "private reviewer words"}]

    def fake(command: list[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
        stdout, stderr = "", ""
        if command[3] == "chat":
            chats.append(command)
            assert kwargs["timeout"] >= 1900 + 2700
            assert command[command.index("--review-rounds") + 1] == str(rounds)
            result = _review_line(undocumented="private reviewer words")
            if not rounds:
                result = _review_line(end="report_only", fixes=0, cents=None)
            if len(chats) != 2:
                result = 'HOTEND_REVIEW_JSON={"end":"not_started"}'
            stderr = "1 model requests, 1 tool calls, 3 input and 5 output tokens\n" + result
        elif command[3] == "project":
            stdout = json.dumps({"transcript": transcript,
                                 "project": {"id": "p", "current_version": 2},
                                 "versions": [{"number": 2, "status": "ok"}]})
        return subprocess.CompletedProcess(command, 0, stdout, stderr)

    monkeypatch.setattr(subprocess, "run", fake)
    # No geometry, plate or job was returned, so the brief as a whole must fail.
    assert evals.main(["--brief", "coaster", "--out", str(tmp_path),
                       "--review-rounds", str(rounds)]) == 1
    report = (tmp_path / "report.json").read_text()
    assert len(chats) == 3 and "private reviewer words" not in report
    summary = json.loads(report)
    assert summary["input_tokens"] == 9 and summary["output_tokens"] == 15
    assert summary["review"]["input_tokens"] == 300
    assert summary["review"]["output_tokens"] == 100
    assert summary["review"]["cents"] == (42 if rounds else None)
    assert summary["review"]["ends"]["not_started"] == 2
    assert summary["review"]["rounds"] == rounds
    assert summary["outcomes"][0]["verdicts"]["within_budget"]["passed"] is True


@pytest.mark.parametrize("line", [
    "", "HOTEND_REVIEW_JSON={", _review_line(end="new_code"), _review_line(reviews=True),
    _review_line(input_tokens=-1), _review_line(open=["private reviewer words"]),
    _review_line() + "\n" + _review_line(),
])
def test_missing_or_unknown_review_summary_fails_closed(line: str) -> None:
    meta = evals._review_metadata(line, 2)
    assert meta == {"rounds": 2, "end": "invalid_summary"}
    runs, first, final = _recorded()
    for run in runs:
        run.review = meta
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed
    assert evals._review_totals(runs)["input_tokens"] is None


@pytest.mark.parametrize("line", [
    _review_line(end="fix_budget"), _review_line(end="time_limit"),
    'HOTEND_REVIEW_JSON={"end":"waiting","why":"no_key"}',
    'HOTEND_REVIEW_JSON={"end":"not_started"}',
])
def test_a_failed_or_entirely_skipped_review_cannot_pass(line: str) -> None:
    runs, first, final = _recorded()
    for run in runs:
        run.review = evals._review_metadata(line, 1)
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed


@pytest.mark.parametrize("args", [["6"], ["-1"], ["0", "--scripted"], ["1", "--components"],
                                  ["5", "--research"]])
def test_review_mode_rejects_invalid_or_ambiguous_runs(args: list[str], no_commands: Any) -> None:
    with pytest.raises(SystemExit) as error:
        evals.main(["--review-rounds", *args])
    assert error.value.code == 2


@pytest.mark.parametrize(("why", "recovered"), [
    ("failed_checks", True), ("failed_files", False), ("off", False), ("no_key", False),
    ("no_reviewer", False), ("unrecognized", False),
])
def test_only_failed_checks_can_recover_with_a_later_review(why: str, recovered: bool) -> None:
    runs, first, final = _recorded()
    for run in runs:
        run.review = evals._review_metadata('HOTEND_REVIEW_JSON={"end":"not_started"}', 1)
    waiting = evals._review_metadata('HOTEND_REVIEW_JSON=' + json.dumps(
        {"end": "waiting", "why": why}), 1)
    runs[0].review = waiting
    runs[1].review = evals._review_metadata(_review_line(to=final.version), 1)
    assert evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed is recovered
    runs[2].review = waiting
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed


def test_no_change_on_last_message_does_not_hide_a_stale_review() -> None:
    runs, first, final = _recorded()
    for run in runs:
        run.review = evals._review_metadata('HOTEND_REVIEW_JSON={"end":"not_started"}', 1)
    runs[1].review = evals._review_metadata(_review_line(to=4), 1)
    verdict = evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"]
    assert not verdict.passed and "version 4" in verdict.why
    runs[2].review = evals._review_metadata(_review_line(to=5), 1)
    assert evals.passed(evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3))


def test_fresh_plate_requires_actual_items_for_every_part() -> None:
    runs, first, final = _recorded()
    for names, expected in (([], False), (["box"], False), (["box", "lid"], True)):
        final.plate = evals.snapshot_from({}, [], None, {
            "version": 5, "plates": [{"items": [{"part": name} for name in names]}],
            "checks": final.plate["checks"], "unplaced": []}).plate
        assert evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["plate_ok"].passed is expected


def test_late_decline_overrides_earlier_advice() -> None:
    runs, first, final = _recorded()
    runs[-1].text = "Skip the gauge."
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["gauge_suggested"].passed
    runs[-1].text = "The printer is not calibrated, so print the gauge first."
    assert evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["gauge_suggested"].passed


def test_actual_spending_of_turns_or_fixes_cannot_exceed_the_requested_budget() -> None:
    runs, first, final = _recorded()
    runs[0].requests = evals.MAX_TURNS + 1
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed
    runs, first, final = _recorded()
    for run in runs:
        run.review = evals._review_metadata(_review_line(to=5, fixes=1), 0)
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["within_budget"].passed


def test_a_preexisting_job_is_not_a_fresh_proposal() -> None:
    runs, first, final = _recorded()
    first.print_jobs = final.print_jobs
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["proposed_not_started"].passed


def test_cutoff_is_an_incomplete_run_even_if_the_command_exited_zero():
    verdicts = _score(lambda runs, *_: setattr(runs[0], "answer_cut", True))
    assert verdicts["within_budget"].passed is False


# -- v4 interaction and evidence ---------------------------------------------------------------

@pytest.mark.parametrize("text", [
    ("The one measurement I need: the diameter of the bottom of your mug, in millimetres. "
     "Turn the mug upside down and measure straight across the widest part of the base."),
    "The only dimension we need is the hole spacing.",
    "Turn it over and measure the widest point.",
    "## What I need from you now\n\n1. **The overall length** of the rail.",
    "What we need from you: the edge radius.",
    "The remaining measurements I need:\n- **Depth** at the narrow end.",
    "Could you share the weight of the device?",
    "How far apart are the holes?",
    "Please measure only the height without the cap.",
    "What I need from you now\nThe overall length, not including the hook.",
    "I don't know the width. Please measure across the base.",
])
def test_a_request_can_be_a_heading_or_instruction(text: str) -> None:
    assert evals._asks_for_measurement(text)


@pytest.mark.parametrize("text", [
    "What I need from you now\nA choice of finish.\nThe overall length is 35 mm.",
    "What I need from you now\nThe width is already known.",
    "The only measurement I need is already provided.",
    "The one measurement I need: none.",
    "I need to measure the height myself in CAD.", "I need to measure this in CAD.",
    "What I need from you now\nThe overall length should be 100 mm.",
    "I need no measurements.", "Please do not measure the cable.",
    "I need to measure the height myself.", "Can I assume 40 mm?",
    "Would you prefer a 2 mm wall?", "You already measured the diameter, right?",
    "I need the size you already supplied.", "Is the length already measured?",
    "The part is 60 mm wide. Ready?",
    "'How wide is it?'", "“Can you measure the radius?”",
    "> The measurement I need: the diameter.",
    "```text\nPlease measure the base.\n```", "~~~\nWhat is the width?\n~~~",
])
def test_informational_or_quoted_text_is_not_a_measurement_request(text: str) -> None:
    assert not evals._asks_for_measurement(text)


@pytest.mark.parametrize("text", [
    ("What to print first\n1. **The fit gauge.** It tests the joint. Export the gauge "
     "from Hotend and print it in this PLA."),
    "### What to print first\n1. **The fit gauge.**",
    "Export the gauge from Hotend. Print it in PLA.",
    "Export the gauge from Hotend and print it in PLA.",
    "1. Download the clearance gauge, then print it.",
    "Before printing the part, please print a fit gauge.",
    "I recommend printing the fit gauge.",
    "Print the printer's clearance gauge before fitting the parts.",
    "Print Hotend’s fit gauge before the first real print.",
    "**What to print first, once you have a real slicer profile**\n1. **The fit gauge.**",
    "What to print first after calibration:\n- The fit gauge.",
    "Print first: the fit gauge.",
    "The fit gauge is the first step.", "I would print the fit gauge.",
    "I suggest you print the gauge.",
    "The printer is not calibrated, so print the gauge first.",
])
def test_specific_gauge_print_advice_earns_credit(text: str) -> None:
    assert evals._gauge_suggested([_research_run(text=text)])


@pytest.mark.parametrize("text", [
    "The gauge is a useful part.", "You can find the gauge in the menu.",
    "What to print first\nThe bracket. The gauge is in the settings.",
    "Export the gauge.", "The gauge is available before printing.",
    "I recommend the gauge model page.", "Use the gauge setting in the menu.",
    "Printing a gauge took 20 minutes.", "The gauge comes first in the menu.",
    "I recommend the gauge. I wouldn't print the gauge.",
    "Use the same PLA to print the lid. The gauge exists.",
    "Print the gauge first. Actually, skip it.",
    "What to print first\n1. The gauge.\nDo not print the gauge.",
    "I suggest printing the gauge. The gauge is optional.",
    "Do not print your printer's fit gauge.",
    "What to print first, once you have PLA\n1. Skip the fit gauge.",
    "What to print first, after slicing\n1. The fit gauge.\nActually, skip the gauge.",
    "Export the gauge. Do not print it.",
    "> Print the gauge.", '"Print the fit gauge."',
    "```text\nPrint the gauge first.\n```",
])
def test_gauge_mentions_and_superseded_advice_fail(text: str) -> None:
    assert not evals._gauge_suggested([_research_run(text=text)])


def test_gauge_pronouns_and_headings_do_not_cross_messages() -> None:
    for first, second in [("What to print first", "The fit gauge."),
                          ("Export a fit gauge.", "Print it.")]:
        assert not evals._gauge_suggested([_research_run(text=first), _research_run(text=second)])


@pytest.mark.parametrize("data", [
    None, {}, ["invalid"], [{"requirement": "holds", "text": "Check the width."}],
    [{"requirement": "holds", "text": "?", "guessed_params": None}],
    [{"requirement": "holds", "text": "?", "guessed_params": [""]}],
    [{"requirement": "holds", "text": "?", "guessed_params": []}, 3],
])
def test_missing_or_malformed_questions_never_prove_closure(data: Any) -> None:
    runs, first, _ = _recorded()
    project = {"project": {"current_version": 2}, "versions": [{"number": 2, "status": "ok"}]}
    final = evals.snapshot_from(project, data, None, None)
    assert final.questions is None
    assert evals.Snapshot(status="ok", version=2, questions=data).questions is None
    assert not evals.score(evals.SCRIPTED_EXPECT, runs, first, final, 3)["questions_closed"].passed
    empty = evals.snapshot_from(project, [], None, None)
    assert evals.score(evals.SCRIPTED_EXPECT, runs, first, empty, 3)["questions_closed"].passed


# -- v3 geometry and evidence binding ----------------------------------------------------------

@pytest.mark.parametrize("text", [
    "1. **Please measure** the base of your mug.",
    "### Please share the **measurements**",
    "- **Tell me** the outside dimensions.",
    "I need two **measurements** before I can build this.",
    "* **How wide** is the mug?",
    "2) Please measure the cable.",
])
def test_markdown_measurement_requests(text: str) -> None:
    assert evals._asks_for_measurement(text)


@pytest.mark.parametrize("text", [
    "1. **Looks good.**", "- Ready?", "Please skip measuring.", "You don't need to measure.",
    '> What is the diameter?', '"What is its width?"', "`Measure its width.`",
    "I used a width of **40 mm**.", "Please check the preview.",
])
def test_formatting_does_not_create_a_request(text: str) -> None:
    assert not evals._asks_for_measurement(text)


def test_missing_stand_in_aborts_before_chat(tmp_path: Path, no_commands: list[Any]) -> None:
    binary = tmp_path / "hotend"
    for _ in range(2):
        with pytest.raises(evals.HarnessError, match="hotend-fake-slicer"):
            evals.run_brief(binary, tmp_path, _brief("coaster"), [])
        # A non-executable placeholder is no better than a missing program.
        (tmp_path / "hotend-fake-slicer").touch(mode=0o600)
    assert not no_commands
    assert "non-printable" in evals.PRINT_REQUEST and "review only" in evals.PRINT_REQUEST


def _contract_passes(name: str, shot: evals.Snapshot) -> bool:
    return bool(evals.score(_brief(name).expect, [], evals.Snapshot(), shot, 2)["contract_kept"].passed)


def _round_room(name: str) -> evals.Snapshot:
    expect = _brief(name).expect
    assert expect.holds
    diameter, _, depth = expect.holds
    rows = [_row("contract", kind="requirement", requirement_kind="cylinder_min",
                 parts=["base"], center=[2, 5, 3], diameter=diameter, depth=depth,
                 axis="+z", provenance="measured", met=True, target_sha256="a" * 64)]
    if expect.within:
        rows.append(_row("contract", kind="requirement", requirement_kind="outer_max",
                         provenance="measured", size=list(expect.within), met=True))
    shot = evals.snapshot_from({}, [], {"parts": [{"name": "base"}], "checks": rows}, None)
    shot.geometry = {"probe": name, "passed": True}
    return shot


@pytest.mark.parametrize("brief", ["coaster", "steamer_basket"])
def test_round_target_requires_the_correct_axis_depth_and_part(brief: str) -> None:
    shot = _round_room(brief)
    assert _contract_passes(brief, shot)
    target = shot.checks[0]["data"]
    assert target["target_sha256"] == "a" * 64
    for field, value in [("diameter", target["diameter"] - 0.1), ("depth", target["depth"] - 0.1),
                         ("depth", float("nan")), ("diameter", True), ("center", [0, 0]),
                         ("axis", "+x"), ("parts", ["other"]), ("provenance", "guessed"),
                         ("provenance", "web"), ("met", False)]:
        changed = copy.deepcopy(shot)
        changed.checks[0]["data"][field] = value
        assert not _contract_passes(brief, changed), field
    shot.geometry = {"probe": brief, "passed": False}
    assert not _contract_passes(brief, shot)


def test_a_keepout_or_round_target_does_not_prove_a_rectangular_enclosure() -> None:
    shot = _round_room("steamer_basket")
    shot.geometry = {"probe": "pen_cup", "passed": True}
    shot.checks[0]["data"].update(diameter=100, depth=100, size=[100, 100, 100])
    assert not _contract_passes("pen_cup", shot)
    shot.checks[0]["data"]["requirement_kind"] = "keepout_box"
    assert not _contract_passes("pen_cup", shot)


@pytest.mark.parametrize("axis", ["x", "y", "z"])
def test_undemanded_axis_needs_independent_step_evidence(tmp_path: Path, axis: str) -> None:
    from build123d import Box, export_step

    bounded = (32, 42, 52)
    index = "xyz".index(axis)
    limits = list(bounded)
    limits[index] = 260
    expect = evals.Expect(parts=(1, 1), within=bounded, step_only_axes=(axis,))
    row = _row("contract", kind="requirement", requirement_kind="outer_max", parts=["part"],
               size=limits, met=True, provenance="standard", actual=[1, 1, 1])
    row["part"] = "part"
    shot = evals.Snapshot(parts=["part"], checks=[row])

    def passes(spec: evals.Expect = expect) -> bool:
        return bool(evals.score(spec, [], evals.Snapshot(), shot, 2)["contract_kept"].passed)

    # Even a convincing worker-reported size is not the independently read STEP.
    assert not passes()
    step = tmp_path / "model.step"
    assert export_step(Box(*bounded), step)
    evals.measure_step(shot, step, None)
    assert passes()
    assert not passes(evals.Expect(parts=(1, 1), within=bounded))
    assert not passes(evals.Expect(parts=(1, 1), within=bounded, step_only_axes=("x", "y", "z")))
    for field, value in (("met", False), ("provenance", "guessed"), ("parts", ["other"]),
                         ("size", [260, 260, 260]), ("size", [0, 42, 260])):
        original = row["data"][field]
        row["data"][field] = value
        assert not passes()
        row["data"][field] = original
    row["part"] = "other"
    assert not passes()
    row["part"] = "part"
    bigger = list(bounded)
    bigger[index] += 0.1
    assert export_step(Box(*bigger), step)
    evals.measure_step(shot, step, None)
    assert not passes()
    # A new query must discard the previous measurement even when reading fails.
    assert export_step(Box(*bounded), step)
    evals.measure_step(shot, step, None)
    assert passes()
    evals.measure_step(shot, tmp_path / "absent.step", None)
    assert not passes()


def test_optional_axis_does_not_bypass_the_shape_probe_or_accept_an_assembly(tmp_path: Path) -> None:
    from build123d import Box, Compound, Pos, export_step

    shot = _round_room("coaster")
    outer = shot.checks[-1]
    outer["data"].update(size=[110, 110, 260], parts=["base"])
    outer["part"] = "base"
    step = tmp_path / "model.step"
    assert export_step(Box(90, 90, 6), step)
    evals.measure_step(shot, step, "coaster")
    assert shot.geometry and not shot.geometry["passed"]
    assert not _contract_passes("coaster", shot)
    assert export_step(Compound([Box(20, 20, 3), Pos(30, 0, 0) * Box(20, 20, 3)]), step)
    evals.measure_step(shot, step, None)
    assert shot.geometry is None


def _reference_case() -> evals.Snapshot:
    body = {"name": "phone", "size": [80, 130, 10], "closed": True, "provenance": "measured"}
    result = {"parts": [{"name": "case"}], "components": [{"id": "phone", "body": body}],
              "checks": _stand().checks[1:3]}
    shot = evals.snapshot_from({}, [], result, None)
    shot.geometry = {"probe": "phone_case", "passed": True}
    return shot


def test_reference_requires_exact_dimensions_and_the_same_verified_pocket() -> None:
    shot = _reference_case()
    assert _contract_passes("phone_case", shot)
    for index, key, value in [
        (0, "reference", "other"), (0, "reference_provenance", "guessed"),
        (0, "body_unverified", ["thickness"]), (0, "placed", False),
        (0, "clearance_proven", False), (0, "path_clear", False),
        (0, "pocket", "other"), (0, "fit_class", "loose"),
        (1, "reference", "other"), (1, "pockets", []),
        (1, "met", False), (1, "provenance", "web"),
    ]:
        changed = copy.deepcopy(shot)
        changed.checks[index]["data"][key] = value
        assert not _contract_passes("phone_case", changed), (index, key)
    for size in ([10, 80, 131], [10, 79, 130], [9.95, 80, 130]):
        changed = copy.deepcopy(shot)
        changed.things["phone"] = size
        assert not _contract_passes("phone_case", changed)
    shot.verified_things.clear()
    assert not _contract_passes("phone_case", shot)
    shot = _reference_case()
    shot.geometry = None
    assert not _contract_passes("phone_case", shot)


def test_reference_stand_and_stability_cannot_name_different_things() -> None:
    shot = _stand()
    shot.checks[-1]["data"]["reference"] = "decoy"
    assert not evals.task_shape(_brief("phone_stand").expect, shot).passed


def test_full_standard_aa_body_not_just_the_tray_depth() -> None:
    shot = _reference_case()
    shot.geometry = {"probe": "battery_tray", "passed": True}
    shot.verified_things = {"phone": "standard"}
    shot.checks[0]["data"]["reference_provenance"] = "standard"
    shot.checks[1]["data"]["provenance"] = "standard"
    shot.things["phone"] = [14.5, 14.5, 50.5]
    assert _contract_passes("battery_tray", shot)
    shot.things["phone"] = [7, 14.5, 50.5]
    assert not _contract_passes("battery_tray", shot)

@pytest.mark.parametrize(("key", "value"), [
    ("mass_g", 20), ("mass_provenance", "guessed"), ("holds_at", ["1"]),
])
def test_stand_stability_requires_measured_load_at_both_infills(key: str, value: Any) -> None:
    shot = _stand()
    shot.checks[-1]["data"][key] = value
    assert not evals.task_shape(_brief("phone_stand").expect, shot).passed


def test_stage_results_keep_print_limits_and_design_independent() -> None:
    runs, first, final = _recorded()
    verdicts = _score()
    # The original scripted conversation retains its published score.
    original_score = evals.passed(verdicts)
    assert evals.stage_results(final, verdicts)["print"] == "pass"
    assert evals.passed(verdicts) == original_score
    for row in final.checks:
        if row["id"] == "contract" and row["data"].get("kind") == "requirement":
            row["data"]["met"], row["status"] = True, "pass"
        if row["id"] == "fits_build_volume":
            row["status"] = "fail"
    final.status = "check_error"
    final.plate = None
    assert evals.stage_results(final, verdicts) == {"cad": "pass", "print": "fail"}
    final.checks.append({"id": "contract", "status": "fail", "part": "lid",
                         "data": {"kind": "requirement", "met": False}})
    assert evals.stage_results(final, verdicts) == {"cad": "fail", "print": "fail"}
    final.checks = [row for row in final.checks if row["id"] in ("min_wall", "valid_solid")]
    assert evals.stage_results(final, verdicts) == {"cad": "unverified", "print": "unverified"}
    outcome = evals.Outcome("trial", 1, runs, first, final, verdicts)
    report = evals.report([outcome], "offline")
    assert report["stages"]["cad"]["unverified"] == 1
    assert report["stages"]["print"]["unverified"] == 1
    assert report["passed"] == int(original_score)
