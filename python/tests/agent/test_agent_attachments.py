"""Pictures the maker attached (docs/PROTOCOL.md section 5): the new message carries them
after its text, earlier ones come back where their markers are as the core says, and the
stored conversation holds only the markers. Every picture here is invented in the test.

A scripted multi-message conversation runs through the real Anthropic SDK against the fake
core; no request leaves the process.
"""

from __future__ import annotations

import asyncio
import base64
import hashlib
import json
from typing import Any

import pytest
from agent_canned import PROVIDERS, check_egress, reply
from agent_fake_core import FIXTURES, LlmReply, finish, in_process, run_params

from hotend_agent.attachments import Attachments, BadAttachments
from hotend_agent.runner import BadRunParams, Session

pytestmark = pytest.mark.timeout(120)

ANTHROPIC = PROVIDERS["anthropic"]
OFF: dict[str, Any] = json.loads((FIXTURES / "research" / "off_params.json").read_text("utf-8"))


def jpeg(seed: int) -> bytes:
    return b"\xff\xd8\xff\xe0" + bytes([seed]) * 64 + b"\xff\xd9"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode()


def marker(data: bytes, name: str) -> str:
    return f"[Hotend attachment {sha(data)} normal: the picture \"{name}\" was attached here]"


def attachment(data: bytes, name: str) -> dict[str, str]:
    return {"sha256": sha(data), "marker": marker(data, name), "jpeg_b64": b64(data)}


def play(messages: list[dict[str, Any]]) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Runs each message (its text, attachments and carry) with the history the run before
    stored, one scripted answer each. Returns every request body and every result."""
    bodies: list[dict[str, Any]] = []

    def llm(params: dict[str, Any]) -> LlmReply:
        problem = check_egress(ANTHROPIC, params)
        if problem is not None:
            return LlmReply(refuse=("denied", problem))
        bodies.append(json.loads(params["body"]))
        return reply(ANTHROPIC, f"answer {len(bodies)}")

    results: list[dict[str, Any]] = []

    async def scenario() -> None:
        history: list[Any] = []
        async with in_process(llm=llm) as (core, channel):
            for message in messages:
                core.result_ready.clear()
                params = run_params(core, message["text"], history=history,
                                    research=dict(OFF), look=False)
                params["user_message"]["attachments"] = message.get("attachments", [])
                if "carry" in message:
                    params["carry"] = message["carry"]
                result = await finish(core, channel, await Session(channel, params).run())
                assert result["stop_reason"] == "done", result
                results.append(result)
                history = result["history"]
            assert core.violations == []

    asyncio.run(scenario())
    return bodies, results


def user_blocks(body: dict[str, Any], index: int) -> list[dict[str, Any]]:
    users = [m for m in body["messages"] if m["role"] == "user"]
    content = users[index]["content"]
    return [{"type": "text", "text": content}] if isinstance(content, str) else content


def images(blocks: list[dict[str, Any]]) -> list[str]:
    return [b["source"]["data"] for b in blocks if b.get("type") == "image"]


def without_cache(blocks: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return [{k: v for k, v in b.items() if k != "cache_control"} for b in blocks]


def test_pictures_go_with_their_message_and_only_markers_are_stored():
    lid, base = jpeg(1), jpeg(2)
    bodies, results = play([
        {"text": "make a lid like this", "attachments": [attachment(lid, "lid.jpg"),
                                                         attachment(base, "base.jpg")]},
        {"text": "now thinner", "carry": [
            {"marker": marker(lid, "lid.jpg"), "sha256": sha(lid), "jpeg_b64": b64(lid)},
            {"marker": marker(base, "base.jpg"), "sha256": sha(base), "jpeg_b64": b64(base)}]},
        {"text": "and rounder", "carry": [
            {"marker": marker(lid, "lid.jpg"),
             "line": f"[the picture \"lid.jpg\" ({sha(lid)[:8]}) was attached here earlier; "
                     "it is not shown again]"}]},
    ])
    first = user_blocks(bodies[0], 0)
    assert first[0]["text"].startswith("make a lid like this")
    assert images(first) == [b64(lid), b64(base)]
    # The next message sends the first one again exactly as it went: the cache holds.
    assert without_cache(user_blocks(bodies[1], 0)) == without_cache(first)
    assert images(user_blocks(bodies[1], 1)) == []
    # Carried as a line, the picture is not sent; the other marker, not carried, is plain text.
    third = user_blocks(bodies[2], 0)
    assert images(third) == []
    texts = [b["text"] for b in third if b["type"] == "text"]
    assert any("is not shown again" in text for text in texts)
    assert marker(base, "base.jpg") in texts
    # Whatever went, every stored conversation holds the markers and no picture.
    for result in results:
        stored = json.dumps(result["history"])
        assert b64(lid) not in stored and b64(base) not in stored
        for kept in (marker(lid, "lid.jpg"), marker(base, "base.jpg")):
            assert json.dumps(kept) in stored
        assert "is not shown again" not in stored


def test_a_typed_marker_is_text_and_never_a_picture():
    lid = jpeg(3)
    bodies, results = play([
        {"text": marker(lid, "lid.jpg"), "carry": [
            {"marker": marker(lid, "lid.jpg"), "sha256": sha(lid), "jpeg_b64": b64(lid)}]},
    ])
    assert images(user_blocks(bodies[0], 0)) == []
    assert b64(lid) not in json.dumps(results[0]["history"])


@pytest.mark.parametrize("attachments,carry", [
    ([{"sha256": sha(jpeg(1)), "marker": "m", "jpeg_b64": "not base64!"}], None),
    ([{"sha256": sha(jpeg(1)), "marker": "m", "jpeg_b64": b64(b"\x89PNG not a jpeg")}], None),
    ([{"sha256": sha(jpeg(2)), "marker": "m", "jpeg_b64": b64(jpeg(1))}], None),
    ([attachment(jpeg(n), f"{n}.jpg") for n in range(5)], None),
    ([{"sha256": sha(jpeg(1)), "marker": "two\nlines", "jpeg_b64": b64(jpeg(1))}], None),
    (None, [{"marker": "a", "line": "same"}, {"marker": "b", "line": "same"}]),
    (None, [{"marker": "a", "sha256": sha(jpeg(1)), "jpeg_b64": b64(jpeg(1))},
            {"marker": "b", "sha256": sha(jpeg(1)), "jpeg_b64": b64(jpeg(1))}]),
    (None, [{"marker": "a"}]),
])
def test_attachment_params_out_of_the_protocol_are_refused(attachments, carry):
    with pytest.raises(BadAttachments):
        Attachments.from_params(attachments, carry)


def test_a_session_with_bad_attachments_does_not_start():
    async def scenario() -> None:
        async with in_process() as (core, channel):
            params = run_params(core, "hello")
            params["user_message"]["attachments"] = [{"sha256": "0" * 64}]
            with pytest.raises(BadRunParams):
                Session(channel, params)

    asyncio.run(scenario())
