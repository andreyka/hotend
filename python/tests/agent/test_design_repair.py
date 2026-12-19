"""Design repair in a real agent loop through the offline core and canned provider SDKs."""

from __future__ import annotations

import asyncio
import json
from typing import Any

import pytest
from agent_canned import PROVIDERS, check_egress, reply
from agent_fake_core import (
    FakeCore,
    LlmReply,
    finish,
    in_process,
    refusal,
    run_params,
    text_outcome,
)

from hotend_agent.runner import Session

pytestmark = pytest.mark.timeout(60)

WRITE = ("write_model_code", {"code": "draft"})
EDIT = ("set_parameter", {"name": "wall", "value": 2})
DONE = "The part is ready."
CHECK = text_outcome("status: check_error\n- FAIL contract [case]: clearance is 0.7 mm too small")
PRINT_BLOCKED = text_outcome(
    "status: check_error\nversion: 3 created and now current\nfailures: print_only\n"
    "- FAIL fits_build_volume [case]: too large for this printer"
)
MODEL = text_outcome("status: model_error\nerror: ValueError at line 8: radius")
CONFLICT = refusal("design_conflict", "Keep requirement width. PRIVATE_SCRIPT_TEXT")
OK = text_outcome("status: ok\nversion: 2 created and now current")


def run(turns: list[Any], outcomes: list[dict[str, Any]], *, kind: str = "anthropic",
        request: str = "Please design the case.", budget: int = 16, seconds: int = 0,
        history: list[Any] | None = None, cancel_at: int = 0, look: bool = False,
        review_fix: bool = False, exhausted: bool = False,
        ) -> tuple[dict[str, Any], FakeCore]:
    case = PROVIDERS[kind]
    responses = [reply(case, item) if isinstance(item, str) else reply(case, None, item)
                 for item in turns]
    answers = list(outcomes)

    def llm(_params: dict[str, Any]) -> LlmReply:
        if not responses:
            return LlmReply(refuse=("denied", "no further calls expected"))
        return responses.pop(0)

    def tools(_name: str, _args: Any) -> dict[str, Any]:
        return answers.pop(0) if answers else refusal("unexpected", "unexpected gateway call")

    async def scenario() -> tuple[dict[str, Any], FakeCore]:
        async with in_process(llm=llm, tools=tools) as (core, channel):
            session = Session(channel, run_params(
                core, request, provider=case.provider, history=history or [],
                budget={"max_turns": budget, "wall_seconds": seconds}, look=look, review_fix=review_fix,
            ))
            if cancel_at:
                emit = session._emit

                def cancel(event: dict[str, Any]) -> None:
                    emit(event)
                    if event["type"] == "text_delta" and len(core.llm_requests) == cancel_at:
                        session.cancel()

                session._emit = cancel  # type: ignore[method-assign]
            result = await finish(core, channel, await session.run())
            assert not core.violations
            assert all(check_egress(case, r) is None for r in core.llm_requests)
            return result, core

    result, core = asyncio.run(scenario())
    expected = "cancelled" if cancel_at else "budget" if exhausted else "done"
    assert result["stop_reason"] == expected, result
    assert not responses and not answers
    assert len(core.llm_requests) == len(turns)
    if expected != "done":
        assert result.get("final_answer") is None
    if not cancel_at:
        assert result["usage"]["requests"] == len(turns)
        assert result["usage"]["tool_calls"] == len(outcomes)
    return result, core


@pytest.mark.parametrize("kind", PROVIDERS)
def test_interface_evidence_offers_one_local_repair_in_the_designer_turn(kind: str) -> None:
    issue = text_outcome("status: ok\nversion: 1 created and now current\n"
                         "repair: functional_interface\nInterface evidence: PRIVATE_DECOY")
    _, core = run([WRITE, DONE, EDIT, "Rechecked."], [issue, OK], kind=kind)
    assert core.tool_calls == [WRITE, EDIT]
    assert b"repair only the mating feature" in core.llm_requests[2]["body"]


@pytest.mark.parametrize("prefix", ["status: ok\nversion: 2 created and now current\nwarning\n",
                                    "status: ok\nno version was created\n"])
def test_a_late_interface_marker_is_not_a_request_for_repair(prefix: str) -> None:
    _, core = run([WRITE, DONE], [text_outcome(prefix + "repair: functional_interface\n")])
    assert core.tool_calls == [WRITE]


def test_inferred_interface_cannot_override_a_request_for_one_attempt() -> None:
    issue = text_outcome("status: ok\nversion: 2 created and now current\n"
                         "repair: functional_interface\n")
    _, core = run([WRITE, DONE], [issue], request="Design a coupling. One attempt only.")
    assert core.tool_calls == [WRITE]


def test_review_cycle_never_starts_another_automatic_repair() -> None:
    _, core = run([WRITE, DONE], [CHECK], review_fix=True)
    assert core.tool_calls == [WRITE]


@pytest.mark.parametrize("kind", PROVIDERS)
def test_failed_write_repaired_inside_one_message(kind: str) -> None:
    result, core = run([WRITE, DONE, EDIT, "Now checked."], [CHECK, OK], kind=kind, budget=4)
    assert core.tool_calls == [WRITE, EDIT]
    assert b"0.7 mm too small" in core.llm_requests[2]["body"]
    assert b"failed a required geometry check" in core.llm_requests[2]["body"]
    assert core.text().endswith("Now checked.")
    assert result["final_answer"] == "Now checked."
    assert "failed verification" in core.text()
    assert "failed a required geometry check" in json.dumps(result["history"])


@pytest.mark.parametrize(("failure", "cue"), [
    (CONFLICT, "Restore the protected requirement"),
    (MODEL, "error type and line"),
])
def test_repair_feedback_cannot_repeat_script_text_as_instructions(failure, cue) -> None:
    result, core = run([EDIT, DONE, WRITE, DONE], [failure, OK])
    retry = json.loads(core.llm_requests[2]["body"])["messages"][-1]
    assert cue in json.dumps(retry)
    assert "PRIVATE_SCRIPT_TEXT" not in json.dumps(retry)
    assert result["usage"]["requests"] == 4


@pytest.mark.parametrize("kind", PROVIDERS)
def test_resize_after_a_rejected_slider_keeps_the_prior_assembly_and_checks_linked_parts(
    kind: str,
) -> None:
    first, _ = run([WRITE, DONE], [OK], kind=kind, request="Make two rails and a separate stop.")
    move = ("set_parameter", {"name": "span", "value": 93.5})
    index = ("list_features", {})
    edit = ("edit_features", {
        "version": 2, "preserve_parts": ["stop"],
        "edits": [
            {"kind": "parameter", "name": "span",
             "replacement": json.dumps({"default": 93.5, "provenance": "measured", "unit": "mm"})},
            *[{"kind": "requirement", "name": part + "_span", "replacement": json.dumps({
                "id": part + "_span", "kind": "dimension", "name": "length", "axis": "x",
                "part": part, "value": 93.5, "tolerance": 0.1, "params": ["span"],
                "provenance": "measured",
            })} for part in ("inner_rail", "outer_rail")],
        ],
    })
    conflict = refusal("design_conflict", "No version was saved. Apply the maker's edit to "
                       "inner_rail_span. PRIVATE_SCRIPT_TEXT")
    features = text_outcome("Version 2. parameter span | may affect inner_rail, outer_rail")
    result, core = run(
        [move, "The slider failed.", index, edit, "Both rail lengths checked."],
        [conflict, features, text_outcome("status: ok\nversion: 3 created and now current")],
        kind=kind, request="Set span to 93.5 mm", history=first["history"],
    )
    assert core.tool_calls == [move, index, edit]
    history = result["history"]
    assert history[:len(first["history"])] == first["history"]
    current = json.dumps(history[len(first["history"]):])
    assert "set_parameter leaves numeric CONTRACT targets fixed" in current
    assert "Recheck each mating part" in current
    assert "Apply a maker correction only to the named inputs and linked targets" in current
    assert "Do not rely on that change" not in core.text()


@pytest.mark.parametrize(("tool", "outcome", "message"), [
    (EDIT, CONFLICT, "Set wall to 2 mm. Do not retry."),
    (EDIT, PRINT_BLOCKED, "Set wall to 2 mm."),
    (WRITE, CONFLICT, "Add a chamfer."),
    (EDIT, text_outcome("status: ok\nerror (design_conflict): simulated"), "Set wall to 2 mm."),
])
def test_resize_guidance_needs_a_failed_repairable_slider_call(tool, outcome, message) -> None:
    result, _ = run([tool, "What should I check?"], [outcome], request=message)
    assert "set_parameter leaves numeric CONTRACT targets fixed" not in json.dumps(result["history"])


def test_repair_limits_later_writes_and_cannot_propose_a_failed_draft() -> None:
    result, core = run([WRITE, DONE, ("propose_print", {}), EDIT, WRITE, "Still blocked."],
                       [CHECK, CONFLICT])
    assert core.tool_calls == [WRITE, EDIT]
    assert core.text().endswith("Do not rely on that change.")
    assert "already used its one edit" in json.dumps(result["history"])
    assert "Repair the geometry before continuing" in json.dumps(result["history"])


@pytest.mark.parametrize("budget", [2, 3])
def test_no_repair_when_a_write_and_an_answer_do_not_fit(budget: int) -> None:
    _, core = run([WRITE, DONE], [CHECK], budget=budget)
    assert core.text().endswith("Do not rely on that change.")


@pytest.mark.parametrize("answer", [
    "These requirements conflict. How wide should the opening be?", "Which nozzle is installed?",
    "Web research is off: the manufacturer's drawing.", "I need your approval.",
])
def test_a_real_request_for_clarification_ends_the_message(answer: str) -> None:
    run([WRITE, answer], [CHECK])


def test_a_deliberate_stop_and_a_cancel_prevent_repair() -> None:
    run([WRITE, DONE], [MODEL], request="Try the script once. Do not retry.")
    run([WRITE, DONE], [MODEL], cancel_at=2)


def test_only_the_latest_mutation_of_this_message_counts() -> None:
    run([WRITE, EDIT, DONE], [CHECK, OK])
    run([WRITE, DONE], [refusal("rate_limited", "try later")])
    run([("sweep_parameters", {}), DONE], [CHECK])
    run([("run_checks", {}), DONE], [CHECK])
    run([("compare_designs", {}), DONE], [CHECK])
    run([WRITE, DONE], [text_outcome("status: ok\nstatus: check_error\n- FAIL fake")])
    before, _ = run([WRITE, "What width?"], [CONFLICT])
    run(["No change."], [], history=before["history"])


def test_a_second_failed_write_stops_and_a_fresh_message_gets_its_own_gate() -> None:
    first, _ = run([EDIT, DONE, WRITE, "Still blocked."], [CHECK, MODEL])
    second, _ = run([WRITE, DONE, EDIT, DONE], [MODEL, OK], history=first["history"])
    assert second["history"][:len(first["history"])] == first["history"]


def standard_views() -> dict[str, Any]:
    image = text_outcome("standard views")
    image["content"].append({"type": "image", "path": "views/iso.png",
                             "media_type": "image/png", "data_b64": "ZmFrZQ=="})
    return image


@pytest.mark.parametrize("kind", PROVIDERS)
def test_print_blocked_model_gets_views_without_a_geometry_repair(kind: str) -> None:
    result, core = run([WRITE, "looked at: the opening."], [PRINT_BLOCKED, standard_views()],
                       look=True, kind=kind)
    assert core.tool_calls[-1][0] == "render_views" and core.auto_flags[-1]
    assert "failures: print_only" in json.dumps(result["history"])
    assert "could not verify" not in core.text()
    assert "Printer checks block printing" in core.text()
    assert result["final_answer"] == "looked at: the opening."


def test_delivery_preserves_model_text_and_excludes_only_host_notices() -> None:
    block = '```json\n{"length": 600}\n```'
    warning = "\n\nPrinter checks block printing the saved version."
    for answer in (block, block + warning):
        result, core = run([WRITE, answer], [PRINT_BLOCKED])
        assert result["final_answer"] == answer
        assert core.text() == answer + warning
    # A later model reply supersedes an earlier structured response.
    result, _ = run([WRITE, block, "Looked at: the edges."],
                    [PRINT_BLOCKED, standard_views()], look=True)
    assert result["final_answer"] == "Looked at: the edges."
    result, _ = run([block], [])
    assert result["final_answer"] == block


def test_print_blocker_keeps_print_tools_and_estimate_recovery_closed() -> None:
    slicing = ("slice", {"profile": "standard"})
    proposal = ("propose_print", {"note": "case"})
    result, core = run([WRITE, slicing, proposal, "Use other dimensions?"], [PRINT_BLOCKED],
                       request="Make a case and print it.")
    assert core.tool_calls == [WRITE]
    assert json.dumps(result["history"]).count("Printer checks block this version") == 2
    # A fresh successful edit restores the ordinary workflow.
    _, core = run([WRITE, EDIT, slicing, DONE], [PRINT_BLOCKED, OK, OK],
                  request="Make a case and slice it.")
    assert core.tool_calls == [WRITE, EDIT, slicing]
    assert "Printer checks block printing" not in core.text()


@pytest.mark.parametrize("rejected", [MODEL, CONFLICT, CHECK, refusal("timeout", "no response")])
def test_unsaved_edit_retains_saved_printer_hold(rejected: dict[str, Any]) -> None:
    slicing = ("slice", {"profile": "standard"})
    proposal = ("propose_print", {"note": "case"})
    result, core = run([WRITE, EDIT, slicing, proposal, DONE], [PRINT_BLOCKED, rejected],
                       request="Make a case. Do not retry.")
    assert core.tool_calls == [WRITE, EDIT]
    assert json.dumps(result["history"]).count("Printer checks block this version") == 2
    assert "Printer checks block printing the saved version" in core.text()
    assert result["final_answer"] is None
    if rejected in (MODEL, CONFLICT, CHECK):
        assert "Hotend could not verify the last attempted edit" in core.text()


def test_repair_can_clear_design_error_while_printer_remains_blocked() -> None:
    _, core = run([WRITE, DONE, EDIT, DONE], [CHECK, PRINT_BLOCKED])
    assert core.tool_calls == [WRITE, EDIT]
    assert "Printer checks block printing" in core.text()
    assert "Do not rely on that change" not in core.text()


@pytest.mark.parametrize("body", [
    "failures: print_only",  # no saved version
    "version: 3 created and now current\n- FAIL contract\nfailures: print_only",
    "version: 3 created and now current\nfailures: print_only and design",
    "version: 3 created and now current\nfailures: design\nfailures: print_only",
    "status: check_error\nversion: 3 created and now current\nfailures: print_only",
])
def test_only_the_exact_leading_header_exempts_a_failure_from_repair(body: str) -> None:
    _, core = run([WRITE, DONE, EDIT, DONE], [text_outcome("status: check_error\n" + body), OK])
    assert core.tool_calls == [WRITE, EDIT]
    assert "failed verification" in core.text()


def test_no_retries_keeps_the_views_but_skips_the_visual_follow_up() -> None:
    _, core = run([WRITE, DONE], [OK, standard_views()], look=True,
                  request="Make a case. No retries.")
    assert core.tool_calls[-1][0] == "render_views" and core.auto_flags[-1]
    assert len(core.llm_requests) == 2


def test_review_fix_returns_to_its_existing_reviewer_after_showing_views() -> None:
    _, core = run([WRITE, DONE], [OK, standard_views()], look=True, review_fix=True)
    assert core.tool_calls[-1][0] == "render_views" and core.auto_flags[-1]
    assert len(core.llm_requests) == 2


def test_a_successful_repair_is_shown_and_rechecked_just_like_any_other_edit() -> None:
    image = standard_views()
    _, core = run([WRITE, DONE, EDIT, DONE, "looked at: the camera opening."],
                  [CHECK, OK, image], request="Widen the case. Do not change the camera cutout.",
                  look=True, budget=5)
    assert core.tool_calls[-1][0] == "render_views" and core.auto_flags[-1]
    assert "looked at:" in core.text()
    assert "Do not rely" not in core.text()


def test_a_rejected_edit_does_not_prompt_for_stale_views() -> None:
    image = standard_views()
    run([WRITE, EDIT, "Which size should I use?"], [OK, image, CONFLICT], look=True)


def test_after_a_valid_repair_a_requested_proposal_can_continue() -> None:
    _, core = run([WRITE, DONE, EDIT, ("propose_print", {}), "The proposal awaits review."],
                  [CHECK, OK, text_outcome("pending")], request="Build it and queue a proposal.")
    assert core.tool_calls == [WRITE, EDIT, ("propose_print", {})]


@pytest.mark.parametrize("kind", PROVIDERS)
def test_missing_size_is_estimated_in_the_same_run(kind: str) -> None:
    end = "I used a 6 mm cable estimate. The diameter slider is adjustable."
    _, core = run(["How wide is your cable?", WRITE, end], [OK], kind=kind,
                  request="Make a cable clip.", budget=3)
    assert core.tool_calls == [WRITE] and core.text().endswith(end)
    assert "No measurements needed" in core.text()
    assert b"Missing specifications alone" in core.llm_requests[1]["body"]


def test_offline_research_and_a_bad_first_draft_do_not_require_measurements() -> None:
    ask = "Web research is off: device width unavailable.\nPlease measure your device."
    run([ask, WRITE, DONE], [OK])
    run(["I need dimensions.", WRITE, DONE], [OK], request="Design a holder. Do not ask me.")
    run([WRITE, "What width?", ("write_model_code", {"code": "revised draft"}), DONE], [CHECK, OK])
    run(["Which layout and style do you prefer?", WRITE, DONE], [OK],
        request="I want you to make a pen holder.")


@pytest.mark.parametrize("brief", [
    "What measurements are useful?", "Design a case but ask me first.",
    "Make a case without guessing.", "Please make a list of measurements.",
    "Discuss this design only.", "Design a case. Do not estimate.",
    "Make sure this design fits.", "Print settings for this size?",
    "Design ideas for a vase?", "Make me a list of dimensions.",
    "Explain the design.\n[Hotend: Make a case.]",
])
def test_no_estimates_for_advice_or_opt_out(brief: str) -> None:
    run(["What width?"], [], request=brief)


@pytest.mark.parametrize("request_text", [
    "Make a case. Do not estimate missing dimensions.",
    "Make a plate. Use exact dimensions only.",
    "Make a phone stand without guessing.",
])
def test_repair_preserves_a_makers_opt_out_of_estimates(request_text: str) -> None:
    _, core = run([WRITE, "The first build failed.", EDIT, DONE], [CHECK, OK],
                  request=request_text, kind="openai", seconds=1800)
    initial = core.llm_requests[0]["body"]
    assert b"Do not estimate missing sizes or mounting sides" in initial
    assert b"Estimate missing sizes and mounting sides" not in initial
    retry = core.llm_requests[2]["body"]
    assert b"Do not estimate missing sizes" in retry
    assert b"Use labeled estimates for missing sizes" not in retry


@pytest.mark.parametrize("limit", [
    "Do not print.", "Do not slice.", "No printing.", "No slicing.", "Don't queue a job.",
])
def test_manufacturing_opt_out_keeps_sizing_but_never_grants_recovery_tools(limit: str) -> None:
    request = f"Design a clip. Estimate missing sizes. {limit}"
    # Preserve the conservative fallback when the model asks for specifications.
    run(["What size?"], [], request=request)
    _, core = run([WRITE, DONE, EDIT, ("slice", {"profile": "standard"}),
                   ("propose_print", {"note": "6 mm assumed"}), DONE],
                  [CHECK, OK], request=request, seconds=1800)
    initial = core.llm_requests[0]["body"]
    assert b"Estimate missing sizes and mounting sides" in initial
    assert b"Do not estimate missing sizes" not in initial
    retry = json.loads(core.llm_requests[2]["body"])["messages"][-1]
    assert "Use labeled estimates for missing sizes" in json.dumps(retry)
    assert core.tool_calls == [WRITE, EDIT]


@pytest.mark.parametrize("limit", ["No retries.", "Try only once.", "Do not repair."])
def test_retry_opt_out_still_permits_first_pass_sizing(limit: str) -> None:
    request = f"Design a clip. Estimate missing sizes. {limit}"
    _, core = run(["What size?"], [], request=request, seconds=1800)
    initial = core.llm_requests[0]["body"]
    assert b"Estimate missing sizes and mounting sides" in initial
    assert b"Do not estimate missing sizes" not in initial
    run([WRITE, DONE], [CHECK], request=request)


@pytest.mark.parametrize("limit", ["Ask first.", "No guessing.", "Use exact measurements only."])
def test_sizing_opt_out_wins_even_with_other_limits(limit: str) -> None:
    request = f"Design a clip. Estimate missing sizes. {limit} No retries. Do not print."
    _, core = run(["What width?"], [], request=request, seconds=1800)
    initial = core.llm_requests[0]["body"]
    assert b"Do not estimate missing sizes or mounting sides" in initial
    assert b"Estimate missing sizes and mounting sides" not in initial


def test_a_requested_slice_remains_available_without_print_or_retry_consent() -> None:
    slicing = ("slice", {"profile": "standard"})
    _, core = run([slicing, "Should I queue the estimated size?"], [OK],
                  request="Slice it. Do not print.")
    assert core.tool_calls == [slicing]
    run([slicing, "Should I queue the estimated size?"], [OK], request="Print it. No retries.")


@pytest.mark.parametrize("request_text", [
    "Make a box and print out its dimensions.",
    "Design a box and print a list of materials.",
    "Create a desk organizer and print the measurements.",
])
def test_printing_information_never_requests_a_job(request_text: str) -> None:
    # The follow-up should end normally after a build. A missing size alone
    # still permits a design attempt, without scope for slicing or queueing.
    run([WRITE, "Would you like different dimensions?"], [OK],
        request=request_text, kind="openai")
    _, core = run(["What size?", WRITE, ("slice", {"profile": "standard"}),
                   ("propose_print", {"note": "6 mm assumed"}), DONE],
                  [OK], request=request_text, kind="openai")
    assert core.tool_calls == [WRITE]


def test_recovery_is_bounded_and_respects_completed_work() -> None:
    run(["What width?", "Which width?"], [])
    run(["What width?"], [], budget=2)
    run(["What width?"], [], review_fix=True)
    run(["What width?"], [], cancel_at=1)
    run([WRITE, "Would you like a different size?"], [OK])
    run(["This nozzle is incompatible. What size do you have?"], [])
    run([WRITE, "How wide is the opening?"], [CONFLICT])


def test_an_estimate_does_not_need_a_second_authorization_to_queue_a_requested_print() -> None:
    slicing = ("slice", {"profile": "standard"})
    proposal = ("propose_print", {"note": "6 mm cable assumed"})
    question = "The cable size is an estimate. Should I queue it?"
    pending = text_outcome("pending")
    _, core = run([WRITE, slicing, question, proposal, "Queued for review."],
                  [OK, OK, pending], request="Make a clip and print it.")
    assert core.tool_calls == [WRITE, slicing, proposal]
    run([slicing, question], [OK], request="Slice it.")
    run([WRITE, question], [OK], request="Design a clip and print settings for it.")
    run([slicing, proposal, question], [OK, pending], request="Print it.")


def test_no_print_or_rewrite_authority_added_by_the_retry() -> None:
    slicing = ("slice", {"profile": "standard"})
    proposal = ("propose_print", {"note": "6 mm assumed"})
    _, core = run(["What size?", WRITE, slicing, proposal, DONE], [OK])
    assert core.tool_calls == [WRITE]
    _, core = run(["Which profile?", WRITE, slicing, proposal, DONE], [OK], request="Slice it.")
    assert core.tool_calls == [slicing]


@pytest.mark.parametrize("kind", PROVIDERS)
def test_feature_edit_recovery_uses_the_same_budget_and_only_one_more_write(kind: str) -> None:
    index = ("list_features", {})
    patch = ("edit_features", {"version": 1, "edits": [
        {"kind": "function", "name": "lid", "replacement": "def lid(p): return p.height"},
    ]})
    _, core = run([patch, DONE, index, patch, WRITE, DONE],
                  [CHECK, text_outcome("Version 1. function lid(p)"), OK], kind=kind)
    assert core.tool_calls == [patch, index, patch]


@pytest.mark.parametrize("kind", PROVIDERS)
def test_duplicate_does_not_spend_the_one_corrective_edit(kind: str) -> None:
    repeat = ("write_model_code", {"note": "different description", "code": "draft"})
    result, core = run([WRITE, DONE, repeat, EDIT, "Fixed."], [CHECK, OK], kind=kind)
    assert core.tool_calls == [WRITE, EDIT]
    assert "exact edit already failed" in json.dumps(result["history"])
    assert "Do not rely" not in core.text()


@pytest.mark.parametrize("failure", [MODEL, CHECK, CONFLICT])
def test_repeated_failure_gets_a_hint_instead_of_forcing_another_turn(failure) -> None:
    result, core = run([WRITE, EDIT, "Blocked."], [failure, failure])
    assert "same diagnostic remains" in json.dumps(result["history"])
    assert core.text().endswith("Do not rely on that change.")
    assert "PRIVATE_SCRIPT_TEXT" not in core.text()


def test_changed_diagnostic_can_still_trigger_repair() -> None:
    changed = text_outcome("status: check_error\n- FAIL min_wall [lip]: 0.3 mm too thin")
    other = ("write_model_code", {"code": "revised"})
    _, core = run([WRITE, EDIT, DONE, other, DONE], [CHECK, changed, OK])
    assert core.tool_calls == [WRITE, EDIT, other]


def test_no_stale_failure_after_success_new_version_or_transient_error() -> None:
    for change in [OK, text_outcome("status: check_error\nversion: 2 created and now current")]:
        run([WRITE, EDIT, WRITE, DONE], [MODEL, change, OK])
    run([WRITE, WRITE, DONE], [refusal("rate_limited", "try later"), OK])


def test_only_static_references_are_reused() -> None:
    docs = ("read_docs", {"topic": "extrude"})
    other = ("read_docs", {"topic": "chamfer"})
    checks = ("run_checks", {})
    found = text_outcome("installed signatures")
    report = text_outcome("status: ok (version 1)")
    result, core = run([docs, docs, docs, other, checks, checks, DONE],
                       [refusal("busy", "retry"), found, found, report, report])
    assert core.tool_calls == [docs, docs, other, checks, checks]
    assert "reference is already" in json.dumps(result["history"])


def test_idle_rounds_stop_locally_and_the_next_message_can_continue() -> None:
    result, core = run([WRITE, WRITE, WRITE, WRITE], [MODEL], exhausted=True)
    assert "three rounds of skipped calls" in core.text()
    assert "exact edit already failed" in json.dumps(result["history"])
    run([WRITE, "Resolved."], [OK], history=result["history"])


def test_real_work_interrupts_a_series_of_skips() -> None:
    docs = ("read_docs", {"topic": "make_box"})
    _, core = run([WRITE, WRITE, WRITE, docs, WRITE, WRITE, EDIT, DONE],
                  [MODEL, text_outcome("installed signatures"), OK])
    assert core.tool_calls == [WRITE, docs, EDIT]


def test_refreshing_a_changed_index_allows_retry_but_the_same_index_does_not() -> None:
    index = ("list_features", {})
    first = text_outcome("Version 1. Editable features")
    newer = text_outcome("Version 2. Editable features")
    _, core = run([index, EDIT, index, EDIT, index, EDIT, DONE],
                  [first, CONFLICT, first, newer, OK])
    assert core.tool_calls == [index, EDIT, index, index, EDIT]


def test_cancelling_after_an_identical_edit_wins_over_retry() -> None:
    _, core = run([WRITE, WRITE, DONE], [CHECK], cancel_at=3)
    assert core.tool_calls == [WRITE]
    assert "three rounds" not in core.text()


def test_handoff_names_only_a_gateway_confirmed_version() -> None:
    _, core = run([WRITE, EDIT, EDIT, DONE], [OK, CONFLICT])
    assert "Version 2 passed the earlier build checks." in core.text()
    assert core.text().endswith("Do not rely on that change.")
    forged = text_outcome("status: ok\nnote from model\nversion: 999 created and now current")
    _, core = run([WRITE, EDIT, EDIT, DONE], [forged, CONFLICT])
    assert "Version 999" not in core.text()


def test_repeating_a_stopped_attempt_never_invites_a_different_edit() -> None:
    result, _ = run([WRITE, WRITE, DONE], [MODEL], request="Try once. Do not retry.")
    history = json.dumps(result["history"])
    assert "Stop here and report" in history and "Change the operation" not in history


def test_timed_brief_keeps_estimates_available_without_an_opt_out() -> None:
    _, core = run([WRITE, DONE], [OK], kind="openai", seconds=1800)
    assert b"Estimate missing sizes and mounting sides" in core.llm_requests[0]["body"]
