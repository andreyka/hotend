"""The design review's one request (hotend_agent/review.py), in process and through the real
agent process, with canned Anthropic answers. No request leaves the process."""

from __future__ import annotations

import asyncio
import base64
import json
import threading
from pathlib import Path
from typing import Any

import pytest
from agent_canned import PROVIDERS, check_egress, error_reply, reply
from agent_fake_core import TOKEN, AgentProcess, LlmReply, in_process, run_params, sse

from hotend_agent.review import MAX_IMAGES, MAX_TEXT_CHARS, ReviewSession
from hotend_agent.runner import BadRunParams, Session

pytestmark = pytest.mark.timeout(120)

PNG = bytes.fromhex("89504e470d0a1a0a") + b"\x01" * 200
PNG_B64 = base64.b64encode(PNG).decode()
JPEG_B64 = base64.b64encode(b"\xff\xd8\xff" + b"a" * 100).decode()
VIEW = {"name": "iso", "png_b64": PNG_B64}
REFERENCE = {"name": "Maker reference A", "jpeg_b64": JPEG_B64}
INSTRUCTIONS = "You review a 3D-printable part for doubt only."
TEXT = "Kind: case.\nPictures: iso, top; section XZ and section YZ through the centre.\n"
ANSWER = '{"findings": [{"row": "general", "kind": "risk", "doubt": "It sags", "where": "iso"}]}'


GOOGLE = {"kind": "google", "model": "gemini-4-neon",
          "base_url": "https://generativelanguage.googleapis.com"}


def params(**overrides: Any) -> dict[str, Any]:
    value = {
        "run_id": "run-1",
        "provider": {"kind": "anthropic", "model": "claude-test",
                     "base_url": "https://api.anthropic.com"},
        "egress_token": TOKEN,
        "instructions": INSTRUCTIONS,
        "text": TEXT,
        "images": [{"name": "iso", "png_b64": PNG_B64},
                   {"name": "section XZ", "png_b64": PNG_B64}],
        "max_output_tokens": 8000,
    }
    value.update(overrides)
    return value


def answer(text: str | None, stop_reason: str, thinking: str | None = None) -> LlmReply:
    """One streamed Anthropic answer that ends with `stop_reason`."""
    events: list[dict[str, Any]] = [{"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-test",
        "content": [], "stop_reason": None, "stop_sequence": None,
        "usage": {"input_tokens": 7900, "output_tokens": 1}}}]
    index = 0
    if thinking:
        events += [
            {"type": "content_block_start", "index": index,
             "content_block": {"type": "thinking", "thinking": "", "signature": ""}},
            {"type": "content_block_delta", "index": index,
             "delta": {"type": "thinking_delta", "thinking": thinking}},
            {"type": "content_block_delta", "index": index,
             "delta": {"type": "signature_delta", "signature": "sig"}},
            {"type": "content_block_stop", "index": index},
        ]
        index += 1
    if text:
        events += [
            {"type": "content_block_start", "index": index,
             "content_block": {"type": "text", "text": ""}},
            {"type": "content_block_delta", "index": index,
             "delta": {"type": "text_delta", "text": text}},
            {"type": "content_block_stop", "index": index},
        ]
    events += [{"type": "message_delta", "usage": {"output_tokens": 2100},
                "delta": {"stop_reason": stop_reason, "stop_sequence": None}},
               {"type": "message_stop"}]
    data = sse(*events, named=True)
    return LlmReply(chunks=[data[: len(data) // 2], data[len(data) // 2:]])


async def review(llm: Any, **overrides: Any) -> tuple[dict[str, Any], Any]:
    async with in_process(llm=llm) as (core, channel):
        result = await ReviewSession(channel, params(**overrides)).run()
        return result, core


@pytest.mark.parametrize("extended", [False, True])
def test_core_reviewer_prompt_reaches_the_provider_intact(extended: bool):
    """Exercise both the shipping prompt and a longer version through the real worker."""
    prompt = Path(__file__).resolve().parents[3] / "crates/hotend-core/src/review_prompt.txt"
    instructions = prompt.read_text(encoding="utf-8")
    if extended:
        instructions += "\n" + "Check the fit. " * 600 + "Check for 0.5 mm clearance."
        assert len(instructions) > 8_000
    requests = []

    def respond(request: dict[str, Any]) -> LlmReply:
        requests.append(request)
        return answer(ANSWER, "end_turn")

    result, _ = asyncio.run(review(respond, instructions=instructions))
    assert result["text"] == ANSWER and len(requests) == 1
    body = json.loads(requests[0]["body"])
    assert body["max_tokens"] == 8000
    system = body["system"]
    assert system in (instructions, [{"type": "text", "text": instructions}])


def test_one_request_carries_the_instructions_the_text_and_the_pictures_and_nothing_else():
    case = PROVIDERS["anthropic"]
    seen: list[dict[str, Any]] = []

    def llm(request: dict[str, Any]) -> LlmReply:
        seen.append(request)
        return answer(ANSWER, "end_turn", thinking="Looking at the lip.")

    result, core = asyncio.run(review(llm))
    assert result == {
        "text": ANSWER,
        "finish_reason": "stop",
        "usage": {"input_tokens": 7900, "output_tokens": 2100, "cache_read_tokens": 0,
                  "cache_write_tokens": 0},
    }
    assert len(seen) == 1
    assert check_egress(case, seen[0]) is None
    body = json.loads(seen[0]["body"])
    assert body["max_tokens"] == 8000
    assert body["system"] in (INSTRUCTIONS, [{"type": "text", "text": INSTRUCTIONS}])
    assert "tools" not in body and "tool_choice" not in body
    assert "output_format" not in body and "output_config" not in body
    assert body["stream"] is True
    (message,) = body["messages"]
    assert message["role"] == "user"
    kinds = [block["type"] for block in message["content"]]
    assert kinds == ["text", "text", "image", "text", "image"]
    texts = [block["text"] for block in message["content"] if block["type"] == "text"]
    assert texts == [TEXT, "Picture: iso", "Picture: section XZ"]
    images = [block["source"] for block in message["content"] if block["type"] == "image"]
    assert images == [{"type": "base64", "media_type": "image/png", "data": PNG_B64}] * 2
    assert core.events == [] and core.tool_calls == [] and core.violations == []


def test_maker_reference_is_a_jpeg_in_the_same_tool_free_request():
    images = [VIEW, REFERENCE, dict(REFERENCE, name="Maker reference B")]
    _, core = asyncio.run(review(lambda _: answer(ANSWER, "end_turn"), images=images))
    [request] = core.llm_requests
    body = json.loads(request["body"])
    [message] = body["messages"]
    assert "tools" not in body
    content = message["content"]
    assert [block["text"] for block in content if block["type"] == "text"] == [
        TEXT, "Picture: iso", "Picture: Maker reference A", "Picture: Maker reference B"]
    assert [block["source"] for block in content if block["type"] == "image"] == [
        {"type": "base64", "media_type": "image/png", "data": PNG_B64},
        {"type": "base64", "media_type": "image/jpeg", "data": JPEG_B64},
        {"type": "base64", "media_type": "image/jpeg", "data": JPEG_B64}]


@pytest.mark.parametrize(("stop", "finish"), [("refusal", "content_filter"),
                                              ("max_tokens", "length")])
def test_a_refusal_and_a_cut_answer_come_back_with_their_finish(stop: str, finish: str):
    text = None if stop == "refusal" else '{"findings": [{"row": "gen'
    result, _ = asyncio.run(review(lambda _: answer(text, stop)))
    assert result["finish_reason"] == finish
    assert result["text"] == (text or "")
    assert "error" not in result


def google_answer(text: str | None, finish: str | None, blocked: str | None = None) -> LlmReply:
    """One streamed Gemini answer; `blocked` is the reason the prompt itself was refused."""
    event: dict[str, Any] = {"modelVersion": "gemini-4-neon", "responseId": "resp-1",
                             "usageMetadata": {"promptTokenCount": 7900, "candidatesTokenCount": 40,
                                               "totalTokenCount": 7940}}
    if blocked:
        event["promptFeedback"] = {"blockReason": blocked}
    else:
        parts = [{"text": text}] if text else []
        event["candidates"] = [{"index": 0, "content": {"role": "model", "parts": parts},
                                "finishReason": finish}]
    return LlmReply(chunks=[sse(event)])


def test_gemini_gets_the_thinking_level_and_no_budget_or_sampling_values():
    result, channel = asyncio.run(review(
        lambda _: google_answer(ANSWER, "STOP"), provider=GOOGLE, thinking_level="medium",
        max_output_tokens=16_000))
    assert result["text"] == ANSWER and result["finish_reason"] == "stop", result
    assert result["usage"]["input_tokens"] == 7900
    [request] = channel.llm_requests
    assert "gemini-4-neon:streamGenerateContent" in request["path"]
    body = json.loads(request["body"])
    config = body["generationConfig"]
    assert config["maxOutputTokens"] == 16_000
    # Google's own client library writes the fields inside this one with underscores.
    assert config["thinkingConfig"] == {"thinking_level": "MEDIUM"}
    for name in ("thinkingBudget", "thinking_budget", "temperature", "topP", "topK", "seed"):
        assert name not in json.dumps(body), name
    assert config.get("candidateCount", 1) == 1
    assert "tools" not in body
    # Without a level nothing is said of thinking.
    _, channel = asyncio.run(review(lambda _: google_answer(ANSWER, "STOP"), provider=GOOGLE))
    assert "thinking" not in json.dumps(json.loads(channel.llm_requests[0]["body"])).lower()


@pytest.mark.parametrize(("finish", "blocked"), [
    ("SAFETY", None), ("PROHIBITED_CONTENT", None), ("RECITATION", None),
    (None, "PROHIBITED_CONTENT")])
def test_a_refusal_of_gemini_comes_back_as_one(finish: str | None, blocked: str | None):
    result, _ = asyncio.run(review(lambda _: google_answer(None, finish, blocked),
                                   provider=GOOGLE, thinking_level="medium"))
    assert result.get("finish_reason") == "content_filter", result
    assert result["text"] == "" and "error" not in result


def test_a_provider_error_and_a_refusal_by_the_core_are_errors_sent_once():
    case = PROVIDERS["anthropic"]
    calls: list[int] = []

    def failing(_: dict[str, Any]) -> LlmReply:
        calls.append(1)
        return error_reply(case, 400, "image too large")

    result, _ = asyncio.run(review(failing))
    assert result["error"].startswith("The AI provider answered with an error (HTTP 400)")
    assert "image too large" in result["error"] and len(calls) == 1

    result, _ = asyncio.run(review(lambda _: LlmReply(refuse=("denied", "not allowed now"))))
    assert result == {"error": "Hotend did not send the request to the AI provider: "
                               "not allowed now", "usage": {}}


@pytest.mark.parametrize("status", [401, 402, 403, 404, 429])
@pytest.mark.parametrize("kind", ["anthropic", "google"])
def test_a_refusal_of_the_provider_comes_back_with_its_status(
        kind: str, status: int):
    case = PROVIDERS[kind]
    overrides = {"provider": GOOGLE, "thinking_level": "medium"} if kind == "google" else {}
    result, core = asyncio.run(review(lambda _: error_reply(case, status, "no"), **overrides))
    assert result["status"] == status and "error" in result and "text" not in result
    # Anthropic's library asks again twice after a 429, a limit that may pass.
    assert len(core.llm_requests) == (3 if (kind, status) == ("anthropic", 429) else 1)


@pytest.mark.parametrize(("stop", "told"), [("max_tokens", True), ("end_turn", False)])
def test_a_run_says_when_its_last_answer_was_cut_at_its_length(stop: str, told: bool):
    async def scenario() -> tuple[dict[str, Any], Any]:
        async with in_process(llm=lambda _: answer("The rim is", stop)) as (core, channel):
            return await Session(channel, run_params(core, "thicker")).run(), core

    result, core = asyncio.run(scenario())
    assert result["stop_reason"] == "done"
    cut = [event for event in core.events if event.get("type") == "answer_cut"]
    assert cut == ([{"type": "answer_cut"}] if told else [])
    assert result["final_answer"] == (None if told else "The rim is")
    assert core.violations == []


@pytest.mark.parametrize(("thinking", "limit"), [(None, 32000), ("private thought", 8000)])
def test_no_answer_at_the_output_limit_gives_a_next_step_without_retrying(
        thinking: str | None, limit: int):
    async def scenario() -> tuple[dict[str, Any], Any]:
        async with in_process(llm=lambda _: answer(None, "max_tokens", thinking)) as (core, channel):
            request = run_params(core, "continue", budget={"max_output_tokens": limit})
            return await Session(channel, request).run(), core

    result, core = asyncio.run(scenario())
    assert result["stop_reason"] == "error" and result["history"] == []
    assert result["error"] == (
        "The AI model ran out of space before it could return an answer "
        f"({limit:,}-token limit). Ask for one component or a small first step, "
        "then continue in this project.")
    assert len(core.llm_requests) == result["usage"]["requests"] == 1
    assert result["usage"]["input_tokens"] == 7900
    assert result["usage"]["output_tokens"] == 2100
    assert core.events_of("usage") == [{"type": "usage", **result["usage"]}]
    assert core.events_of("answer_cut") == [{"type": "answer_cut"}]
    assert core.violations == []


def test_no_answer_after_a_tool_keeps_the_prior_history_and_reports_both_requests():
    async def scenario() -> tuple[dict[str, Any], Any]:
        async with in_process(llm=lambda _: answer("A rim.", "end_turn")) as (core, channel):
            previous = await Session(channel, run_params(core, "suggest a feature")).run()
        replies = iter([reply(PROVIDERS["anthropic"], "Checking.", ("list_cards", {})),
                        answer(None, "max_tokens")])
        async with in_process(llm=lambda _: next(replies)) as (core, channel):
            request = run_params(core, "continue", history=previous["history"])
            result = await Session(channel, request).run()
            assert result["history"] == previous["history"]
            return result, core

    result, core = asyncio.run(scenario())
    assert result["stop_reason"] == "error" and "continue in this project" in result["error"]
    assert core.tool_calls == [("list_cards", {})]
    assert len(core.llm_requests) == result["usage"]["requests"] == 2
    assert result["usage"]["input_tokens"] == 8000
    assert result["usage"]["output_tokens"] == 2140
    assert core.events_of("usage")[-1] == {"type": "usage", **result["usage"]}
    assert core.events_of("answer_cut") == [{"type": "answer_cut"}]
    assert core.violations == []


def test_cancel_ends_the_review():
    started, release = threading.Event(), threading.Event()

    def llm(_: dict[str, Any]) -> LlmReply:
        reply = answer(ANSWER, "end_turn")
        return LlmReply(chunks=reply.chunks, started=started, release=release)

    async def scenario() -> dict[str, Any]:
        async with in_process(llm=llm) as (_, channel):
            session = ReviewSession(channel, params())
            task = asyncio.create_task(session.run())
            assert await asyncio.to_thread(started.wait, 20)
            session.cancel()
            result = await asyncio.wait_for(task, 5)
            release.set()
            return result

    assert asyncio.run(scenario()) == {"error": "cancelled", "cancelled": True, "usage": {}}


@pytest.mark.parametrize("change", [
    {"instructions": ""},
    {"instructions": "  "},
    {"instructions": None},
    {"instructions": 42},
    {"instructions": ["a string in a list"]},
    {"text": None},
    {"text": "x" * (MAX_TEXT_CHARS + 1)},
    {"images": []},
    {"images": [REFERENCE]},
    {"images": [VIEW, REFERENCE, REFERENCE]},
    {"images": [VIEW, REFERENCE, VIEW]},
    {"images": [VIEW, dict(REFERENCE, name="front")]},
    {"images": [VIEW, dict(REFERENCE, jpeg_b64=PNG_B64)]},
    {"images": [VIEW, dict(REFERENCE, path="/tmp/photo.jpg")]},
    {"images": [VIEW, dict(REFERENCE, name="Maker reference B")]},
    {"images": [{"name": "iso", "png_b64": PNG_B64}] * (MAX_IMAGES + 1)},
    {"images": [{"name": "iso", "png_b64": base64.b64encode(b"GIF89a").decode()}]},
    {"images": [{"name": "iso", "png_b64": "not base64!"}]},
    {"images": [{"name": "../iso", "png_b64": PNG_B64}]},
    {"images": [{"name": "iso", "png_b64": PNG_B64, "path": "/etc/passwd"}]},
    {"provider": {"kind": "elsewhere", "model": "m", "base_url": "https://x"}},
    {"egress_token": ""},
    {"thinking_level": "medium"},
    {"provider": GOOGLE, "thinking_level": "endless"},
    {"provider": GOOGLE, "thinking_level": 4},
])
def test_unusable_review_params_are_refused_before_anything_is_sent(change: dict[str, Any]):
    async def scenario() -> None:
        async with in_process() as (core, channel):
            with pytest.raises(BadRunParams):
                ReviewSession(channel, params(**change))
            assert core.llm_requests == []

    asyncio.run(scenario())


def test_a_review_text_at_its_limit_is_taken():
    assert MAX_TEXT_CHARS == 25_000

    async def scenario() -> None:
        async with in_process() as (core, channel):
            ReviewSession(channel, params(text="x" * MAX_TEXT_CHARS))
            assert core.llm_requests == []

    asyncio.run(scenario())


def test_the_agent_process_answers_review_run():
    with AgentProcess(llm=lambda _: answer(ANSWER, "end_turn")) as agent:
        agent.core.send({"jsonrpc": "2.0", "id": 1, "method": "review.run",
                         "params": params()})
        message = agent.core.result(60)
        assert agent.wait() == 0
    assert message["result"]["text"] == ANSWER
    assert message["result"]["finish_reason"] == "stop"
    assert agent.core.violations == []
    assert ANSWER not in agent.stderr and INSTRUCTIONS not in agent.stderr


def test_the_agent_process_refuses_a_review_in_scripted_mode(tmp_path):
    with AgentProcess(script="builtin:cable_box_demo") as agent:
        agent.core.send({"jsonrpc": "2.0", "id": 1, "method": "review.run",
                         "params": params()})
        message = agent.core.result(60)
        assert agent.wait() == 2
    assert message["error"]["code"] == -32602
    assert agent.core.llm_requests == []


def test_empty_first_answer_gets_one_smaller_attempt_under_the_same_limits():
    async def scenario():
        replies = iter([answer(None, "max_tokens", "private thought"),
                        answer("First draft", "end_turn")])
        async with in_process(llm=lambda _: next(replies)) as (core, channel):
            request = run_params(core, "make a vase", budget={"wall_seconds": 900, "max_turns": 2})
            return await Session(channel, request).run(), core

    result, core = asyncio.run(scenario())
    assert result["stop_reason"] == "done"
    assert result["usage"]["requests"] == len(core.llm_requests) == 2
    assert result["usage"]["input_tokens"] == 15800
    assert result["usage"]["output_tokens"] == 4200
    saved = json.dumps(result["history"])
    assert saved.count("make a vase") == 1 and "private thought" not in saved
    assert not core.events_of("answer_cut") and not core.violations
    body = json.loads(base64.b64decode(core.llm_requests[1]["body_b64"]))
    assert "work in small steps" in json.dumps(body).lower()
    assert "mechanical designer" in json.dumps(body)
    first = json.loads(base64.b64decode(core.llm_requests[0]["body_b64"]))
    assert first["system"] == body["system"]
    assert "private thought" not in json.dumps(body)


@pytest.mark.parametrize(("turns", "seconds", "message", "fix", "expected"), [
    (1, 1800, "make a vase", False, 1),
    (3, 60, "make a vase", False, 1),
    (3, 1800, "make a vase. No retries.", False, 1),
    (3, 1800, "make a vase. No automatic retries.", False, 1),
    (3, 1800, "make a vase. Try only once.", False, 1),
    (3, 1800, "make a vase. One attempt only.", False, 1),
    (3, 1800, "make a vase", True, 1),
    (8, 1800, "make a vase", False, 2),
])
def test_continuation_never_loops_or_ignores_a_limit(turns, seconds, message, fix, expected):
    async def scenario():
        async with in_process(llm=lambda _: answer(None, "max_tokens")) as (core, channel):
            request = run_params(core, message, review_fix=fix,
                                 budget={"wall_seconds": seconds, "max_turns": turns})
            return await Session(channel, request).run(), core

    result, core = asyncio.run(scenario())
    assert result["stop_reason"] == "error" and result["history"] == []
    assert len(core.llm_requests) == result["usage"]["requests"] == expected
    assert len(core.events_of("answer_cut")) == 1 and not core.violations


def test_sweep_deadline_uses_observed_build_time_and_leaves_the_saved_design_alone():
    from hotend_agent.tools import RunClock, ToolProxy

    async def scenario():
        async with in_process() as (core, channel):
            clock = RunClock(180)
            clock.build_seconds = 45
            proxy = ToolProxy(channel, core.run_id, lambda _: None, clock=clock)
            large = await proxy.call("sweep_parameters", {"params": [{"name": "height"}]}, "a")
            small = await proxy.call("sweep_parameters", {
                "params": [{"name": "height", "values": [42]}]}, "b")
            return large, small, core

    large, small, core = asyncio.run(scenario())
    assert "skipped" in large and "Nothing was tested or changed" in large
    assert "status: ok" in small and "left" in small
    assert core.tool_calls == [("sweep_parameters", {"params": [{"name": "height", "values": [42]}]})]


def test_sweep_timing_distinguishes_explicit_steps_from_shared_endpoint_checks():
    from hotend_agent.tools import RunClock

    assert RunClock.settings({"params": [{"values": [1]}, {"values": [2]}]}) == 2
    assert RunClock.settings({"params": [{"from": 0, "to": 3}, {"values": [2]}]}) == 6
    names = [{"name": "x"}, {"name": "y"}]
    assert RunClock.settings({"params": names}) == 5
    assert RunClock.settings({"params": names, "combine": True}) == 4
    assert RunClock.settings({"params": names * 3, "combine": True}) == 16


def test_blocked_continuation_preserves_the_first_requests_usage():
    async def scenario():
        replies = iter([answer(None, "max_tokens"), LlmReply(refuse=("denied", "Message budget"))])
        async with in_process(llm=lambda _: next(replies)) as (core, channel):
            request = run_params(core, "make a vase", budget={"wall_seconds": 900})
            return await Session(channel, request).run()

    result = asyncio.run(scenario())
    assert result["stop_reason"] == "error" and "Message budget" in result["error"]
    assert result["usage"]["output_tokens"] == 2100
    assert result["usage"]["input_tokens"] == 7900


@pytest.mark.parametrize("tool,expected", [("list_kinds", 3), ("write_model_code", 2)])
def test_cutoff_recovery_preserves_only_completed_lookups(tool, expected):
    async def scenario():
        args = {} if tool == "list_kinds" else {"code": "PARAMS = {}"}
        replies = iter([reply(PROVIDERS["anthropic"], None, (tool, args)),
                        answer(None, "max_tokens"), answer("Done", "end_turn")])
        async with in_process(llm=lambda _: next(replies)) as (core, channel):
            req = run_params(core, "describe this vase", budget={"wall_seconds": 900,
                                                                 "max_turns": 4}, look=False)
            return await Session(channel, req).run(), core

    result, core = asyncio.run(scenario())
    assert len(core.llm_requests) == expected == result["usage"]["requests"]
    assert len(core.tool_calls) == 1 and not core.violations
    assert result["stop_reason"] == ("done" if expected == 3 else "error")
    if expected == 3:
        saved = json.dumps(result["history"])
        assert saved.count("describe this vase") == 1
        assert "list_kinds" in saved
        assert "work in small steps" in saved.lower()
