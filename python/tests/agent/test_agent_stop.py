"""A conversation that was stopped goes on (hotend_agent/runner.py), wherever the stop came."""

from __future__ import annotations

import asyncio
import dataclasses
import json
from typing import Any

import pytest
from agent_canned import PROVIDERS, reply
from agent_fake_core import LlmReply, in_process, run_params, text_outcome
from pydantic_ai.messages import ModelMessagesTypeAdapter

from hotend_agent.history import STOPPED_CALL
from hotend_agent.runner import (
    Session,
    dump_history,
    with_stopped_calls_answered,
)

pytestmark = pytest.mark.timeout(120)

CASE = PROVIDERS["anthropic"]


def _builds() -> LlmReply:
    return reply(CASE, "Building.", ("write_model_code", {"code": "x", "note": "n"}))


def _run(text: str, replies: list[LlmReply], history: list[Any] | None = None,
         stop: tuple[str, int] | None = None) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """One run and the request bodies it sent. With `stop` it is cancelled that many turns of
    the event loop after its first event of that type."""
    bodies: list[dict[str, Any]] = []
    left = list(replies)

    def llm(params: dict[str, Any]) -> LlmReply:
        bodies.append(json.loads(params["body"]))
        return left.pop(0)

    async def scenario() -> dict[str, Any]:
        async with in_process(llm=llm, tools=lambda *_: text_outcome("status: ok")) as (
            core, channel,
        ):
            session = Session(channel, run_params(
                core, text, provider=CASE.provider, history=history or []))
            emit, loop = session._emit, asyncio.get_running_loop()
            waiting = [stop] if stop else []

            def later(turns: int) -> None:
                if turns == 0:
                    session.cancel()
                else:
                    loop.call_soon(later, turns - 1)

            def watched(event: dict[str, Any]) -> None:
                emit(event)
                if waiting and event["type"] == waiting[0][0]:
                    later(waiting.pop()[1])

            session._emit = session._proxy._emit = watched  # type: ignore[method-assign]
            return await session.run()

    return asyncio.run(scenario()), bodies


def _goes_on(history: list[Any]) -> list[Any]:
    """Sends the next message of a conversation: it is answered, and the provider gets every
    call with its result right after it. Returns the results."""
    result, bodies = _run("And now?", [reply(CASE, "Here it is.")], json.loads(json.dumps(history)))
    assert result["stop_reason"] == "done", result
    sent = bodies[0]["messages"]
    assert "And now?" in json.dumps(sent[-1])
    results = []
    for index, message in enumerate(sent):
        for part in message["content"]:
            if part["type"] == "tool_use":
                answers = {answer["tool_use_id"]: answer for answer in sent[index + 1]["content"]
                           if answer["type"] == "tool_result"}
                results.append(answers[part["id"]]["content"])
    return results


@pytest.mark.parametrize("event", ["text_delta", "tool_start", "tool_end", "usage"])
def test_the_next_message_goes_on_wherever_the_stop_came(event: str) -> None:
    lost = 0
    for turns in range(16):
        result, _ = _run("A plate.", [_builds(), reply(CASE, "Done.")], stop=(event, turns))
        assert result["stop_reason"] == "cancelled", (turns, result)
        lost += STOPPED_CALL in json.dumps(_goes_on(result["history"]))
    # Right after the tool's end the result is lost: the case this is about did happen.
    if event == "usage":
        assert lost > 0


def test_every_open_call_gets_hotends_answer_and_an_answered_one_keeps_its_own() -> None:
    result, _ = _run("A plate.", [_builds(), reply(CASE, "Done.")])
    asked, called, answered, *_ = ModelMessagesTypeAdapter.validate_python(result["history"])
    # The last call did get its result: nothing is added.
    whole = [asked, called, answered]
    assert with_stopped_calls_answered(whole) is whole
    assert all(STOPPED_CALL not in json.dumps(part) for part in _goes_on(dump_history(whole)))
    # Two calls at once, both open: an answer for each, with nothing of what they asked.
    first = called.parts[-1]
    second = dataclasses.replace(first, tool_name="run_checks", tool_call_id="toolu_other",
                                 args={"only": "SECRET-ARGUMENT"})
    both = [asked, dataclasses.replace(called, parts=[*called.parts, second])]
    results = _goes_on(dump_history(both))
    assert [STOPPED_CALL in json.dumps(part) for part in results] == [True, True]
    assert "SECRET-ARGUMENT" not in json.dumps(results)


def test_a_conversation_stored_without_the_result_goes_on() -> None:
    """As a Hotend before this one stored it."""
    result, _ = _run("A plate.", [_builds(), reply(CASE, "Done.")])
    stored = result["history"][:2]
    assert stored[-1]["parts"][-1]["part_kind"] == "tool-call"
    assert STOPPED_CALL in json.dumps(_goes_on(stored))
