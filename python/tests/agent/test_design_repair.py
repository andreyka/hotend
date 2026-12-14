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
MODEL = text_outcome("status: model_error\nerror: ValueError at line 8: radius")
CONFLICT = refusal("design_conflict", "Keep requirement width. PRIVATE_SCRIPT_TEXT")
OK = text_outcome("status: ok\nversion: 2 created and now current")


def run(turns: list[Any], outcomes: list[dict[str, Any]], *, kind: str = "anthropic",
        request: str = "Please design the case.", budget: int = 16,
        history: list[Any] | None = None, cancel_at: int = 0, look: bool = False,
        review_fix: bool = False,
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
                budget={"max_turns": budget}, look=look, review_fix=review_fix,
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
    assert result["stop_reason"] == ("cancelled" if cancel_at else "done"), result
    assert not responses and not answers
    assert len(core.llm_requests) == len(turns)
    if not cancel_at:
        assert result["usage"]["requests"] == len(turns)
        assert result["usage"]["tool_calls"] == len(outcomes)
    return result, core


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
    "How wide is the opening?", "Please measure the camera offset.",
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
    before, _ = run([WRITE, "What width?"], [CHECK])
    run(["No change."], [], history=before["history"])


def test_a_second_failed_write_stops_and_a_fresh_message_gets_its_own_gate() -> None:
    first, _ = run([EDIT, DONE, WRITE, "Still blocked."], [CHECK, MODEL])
    second, _ = run([WRITE, DONE, EDIT, DONE], [MODEL, OK], history=first["history"])
    assert second["history"][:len(first["history"])] == first["history"]


def test_a_successful_repair_is_shown_and_rechecked_just_like_any_other_edit() -> None:
    image = text_outcome("standard views")
    image["content"].append({"type": "image", "path": "views/iso.png",
                             "media_type": "image/png", "data_b64": "ZmFrZQ=="})
    _, core = run([WRITE, DONE, EDIT, DONE, "looked at: the camera opening."],
                  [CHECK, OK, image], request="Widen the case. Do not change the camera cutout.",
                  look=True, budget=5)
    assert core.tool_calls[-1][0] == "render_views" and core.auto_flags[-1]
    assert "looked at:" in core.text()
    assert "Do not rely" not in core.text()


def test_a_rejected_edit_does_not_prompt_for_stale_views() -> None:
    image = text_outcome("standard views")
    image["content"].append({"type": "image", "path": "views/iso.png",
                             "media_type": "image/png", "data_b64": "ZmFrZQ=="})
    run([WRITE, EDIT, "Which size should I use?"], [OK, image, CONFLICT], look=True)


def test_after_a_valid_repair_a_requested_proposal_can_continue() -> None:
    _, core = run([WRITE, DONE, EDIT, ("propose_print", {}), "The proposal awaits review."],
                  [CHECK, OK, text_outcome("pending")], request="Build it and queue a proposal.")
    assert core.tool_calls == [WRITE, EDIT, ("propose_print", {})]
