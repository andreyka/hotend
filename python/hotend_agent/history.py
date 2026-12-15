"""Provider conversation retention and replay. Pure transformations, no I/O."""

from __future__ import annotations

import dataclasses
import json
import re
from typing import Any

from pydantic_ai import BinaryContent
from pydantic_ai.messages import (
    ModelMessage,
    ModelMessagesTypeAdapter,
    ModelRequest,
    ModelResponse,
    NativeToolCallPart,
    NativeToolReturnPart,
    ThinkingPart,
    ToolReturnPart,
)

WEB_TOOLS = ("web_search", "web_fetch")


def without_thinking(messages: list[ModelMessage]) -> list[ModelMessage]:
    """The same messages without the model's thinking parts. A response that holds nothing
    else is kept as it is."""
    cleaned: list[ModelMessage] = []
    for message in messages:
        if isinstance(message, ModelResponse):
            parts = [part for part in message.parts if not isinstance(part, ThinkingPart)]
            if parts and len(parts) != len(message.parts):
                message = dataclasses.replace(message, parts=parts)
        cleaned.append(message)
    return cleaned


def _without_thinking_parts(message: ModelResponse) -> ModelResponse | None:
    """`message` without its thinking parts: the same object when that removes nothing, and
    `None` for a response that held only thinking, which then goes whole (the provider joins
    the requests on either side of it)."""
    parts = [part for part in message.parts if not isinstance(part, ThinkingPart)]
    if len(parts) == len(message.parts):
        return message
    return dataclasses.replace(message, parts=parts) if parts else None


def without_any_thinking(messages: list[ModelMessage]) -> list[ModelMessage]:
    """The messages without any thinking part; a response that held only thinking goes
    whole (`_without_thinking_parts`)."""
    cleaned: list[ModelMessage] = []
    for message in messages:
        if isinstance(message, ModelResponse):
            kept = _without_thinking_parts(message)
            if kept is None:
                continue
            message = kept
        cleaned.append(message)
    return cleaned


# How the functions below edit a conversation (docs/WEB_RESEARCH.md, section 6). A provider
# that binds its thinking (Anthropic: Fable 5.1 and 5.2, Opus 5.5, Sonnet 5.5, Haiku 5.5)
# records in each thinking block everything before it, and refuses a replayed block once any
# of that changed ("bound to a different conversation"; Fable 5.2 on every account). So the
# conversation is only ever appended to, and when a result has to be replaced (a picture
# cut, a web result that may not stay), every thinking part after the first replaced result
# goes: in earlier turns and in the tool loop in progress alike, the response that holds the
# result included. Removing a trailing run of thinking blocks is what the provider accepts;
# a block kept after a changed result makes it refuse the request (before, only the model
# library's single retry with `drop_block` rescued that). Thinking before the first replaced
# result stays as it was made, and a conversation that needs no change is returned as the
# same object, so what was sent before is sent again byte for byte.


# What stands in for a web result that is not kept: the provider's own error blocks, the way
# it reports a page it could not use.
_NOT_KEPT = {
    "web_fetch": ("web_fetch_tool_result_error", "unsupported_content_type", "unavailable"),
    "web_search": ("web_search_tool_result_error", "unavailable", "unavailable"),
}


def _is_pdf(content: Any) -> bool:
    try:
        return content["content"]["source"]["type"] == "base64"
    except (KeyError, TypeError):
        return False


def without_unkept_web_results(messages: list[ModelMessage], keep_pdf: bool,
                               max_bytes: int | None) -> list[ModelMessage]:
    """The messages with every web result the core does not let stay replaced by an error
    block: a fetched PDF (unless the project keeps them) and a result larger than
    `max_bytes`. The provider does not cap a PDF, and either would be paid for again with
    every later request.

    The call stays, so the model sees what it asked for. Every thinking part after the first
    replaced result is dropped, the tool loop in progress included: they were made over the
    result as it was, and the provider rejects them once it changed (see above). Messages
    that need no change are returned as they are.
    """
    cleaned: list[ModelMessage] = []
    changed = False
    for message in messages:
        if isinstance(message, ModelResponse):
            parts: list[Any] = []
            for part in message.parts:
                if isinstance(part, NativeToolReturnPart) and part.tool_name in _NOT_KEPT:
                    kind, pdf_code, size_code = _NOT_KEPT[part.tool_name]
                    code = None
                    if not keep_pdf and _is_pdf(part.content):
                        code = pdf_code
                    elif max_bytes is not None and len(
                            json.dumps(part.content, default=str)) > max_bytes:
                        code = size_code
                    if code is not None:
                        part = dataclasses.replace(
                            part, content={"type": kind, "error_code": code})
                        changed = True
                elif changed and isinstance(part, ThinkingPart):
                    continue
                parts.append(part)
            if changed and not parts:
                continue  # it held only thinking made after the change
            if changed and (len(parts) != len(message.parts) or any(
                    new is not old for new, old in zip(parts, message.parts, strict=False))):
                message = dataclasses.replace(message, parts=parts)
        cleaned.append(message)
    return cleaned if changed else messages


# What stands in for a search service's web result that is larger than the conversation
# keeps (docs/WEB_RESEARCH.md, section 16).
SERVICE_RESULT_NOT_KEPT = ("[web result left out of the conversation: it is larger than this "
                           "project keeps; search or read the page again if it is needed]")


def _size(content: Any) -> int:
    if isinstance(content, str):
        return len(content.encode("utf-8"))
    return len(json.dumps(content, default=str).encode("utf-8"))


def without_oversized_service_results(messages: list[ModelMessage],
                                      max_bytes: int | None) -> list[ModelMessage]:
    """The messages with every search-service web result (the gateway's `web_search` and
    `web_fetch` tool results) larger than `max_bytes` replaced by a short note: the same
    rule `without_unkept_web_results` applies to the provider's own web results. The core
    frames and sizes a service result to fit, so in practice this replaces nothing; it holds
    when the project's limit was lowered since, or for a result from elsewhere.

    The call stays. Every thinking part after the first replaced result is dropped, the tool
    loop in progress included, as for the provider's results. Messages that need no change
    are returned as they are.
    """
    if max_bytes is None:
        return messages
    cleaned: list[ModelMessage] = []
    changed = False
    for message in messages:
        if isinstance(message, ModelRequest):
            parts = [
                dataclasses.replace(part, content=SERVICE_RESULT_NOT_KEPT)
                if isinstance(part, ToolReturnPart) and part.tool_name in WEB_TOOLS
                and _size(part.content) > max_bytes else part
                for part in message.parts
            ]
            if any(new is not old for new, old in zip(parts, message.parts, strict=True)):
                message = dataclasses.replace(message, parts=parts)
                changed = True
        elif changed and isinstance(message, ModelResponse):
            kept = _without_thinking_parts(message)
            if kept is None:
                continue
            message = kept
        cleaned.append(message)
    return cleaned if changed else messages


def without_unanswered_web_call(messages: list[ModelMessage]) -> list[ModelMessage]:
    """The messages without a last response whose web call has no result yet.

    The provider refuses a conversation that goes on after such a response, so a run that
    was stopped in the middle of a search must not hand it to the next one.
    """
    if not messages or not isinstance(messages[-1], ModelResponse):
        return messages
    parts = messages[-1].parts
    answered = {part.tool_call_id for part in parts if isinstance(part, NativeToolReturnPart)}
    waiting = any(isinstance(part, NativeToolCallPart) and part.tool_call_id not in answered
                  for part in parts)
    return messages[:-1] if waiting else messages


#: The answer of a tool call the run was stopped at, in Hotend's words. The tool may have
#: ended: its result is what got lost.
STOPPED_CALL = ("[Hotend note: the run was stopped before the result of this call came back. The "
                "call may or may not have been carried out.]")


def with_stopped_calls_answered(messages: list[ModelMessage]) -> list[ModelMessage]:
    """The messages, with an answer to each tool call of a last response that has none.

    The model library takes no new message after such a response. It closes the calls of a
    response it knows was interrupted by itself, but not when the stop came after it.
    """
    if not messages or not isinstance(messages[-1], ModelResponse):
        return messages
    calls = messages[-1].tool_calls
    if not calls:
        return messages
    return [*messages, ModelRequest(parts=[
        ToolReturnPart(tool_name=call.tool_name, content=STOPPED_CALL,
                       tool_call_id=call.tool_call_id) for call in calls])]


# Pictures in the conversation (docs/WEB_RESEARCH.md, section 15). A picture a tool showed the model stays
# in the conversation exactly as it was sent, also in what is stored, so the conversation is
# only ever appended to and the provider's prompt cache holds from one message to the next.
# Only when a conversation holds more than `MAX_KEPT_PICTURES` (the provider takes at most 100
# per request, and every one is sent again with every request) are the oldest replaced by a
# note, all of a block of `MAX_KEPT_PICTURES - KEPT_AFTER_DROP` at once: the conversation is
# then written to the cache again from the first replaced picture on, once per block and not
# once per message. Which pictures go depends only on their place in the conversation, so the
# same conversation is always cut in the same place.
MAX_KEPT_PICTURES = 60
KEPT_AFTER_DROP = 24
_PICTURE_NOTE = "[image {}: shown to the model when it was made]"
_PICTURE_NOTE_RE = re.compile(r"\[image [^\n]*: shown to the model when it was made\]\Z")


def _is_picture_slot(item: Any) -> bool:
    """A picture, or the note that stands for one that was taken out."""
    return isinstance(item, BinaryContent) and item.is_image or (
        isinstance(item, str) and _PICTURE_NOTE_RE.match(item) is not None)


def pictures_to_drop(total: int, cap: int | None = None, keep: int | None = None) -> int:
    """How many of the oldest of `total` pictures a conversation no longer keeps: none up to
    `cap`, then whole blocks of `cap - keep`."""
    cap = MAX_KEPT_PICTURES if cap is None else cap
    keep = KEPT_AFTER_DROP if keep is None else keep
    step = max(cap - keep, 1)
    return 0 if total <= cap else ((total - cap - 1) // step + 1) * step


def picture_count(messages: list[ModelMessage]) -> int:
    """The pictures a conversation still holds."""
    return sum(isinstance(item, BinaryContent)
               for message in messages if isinstance(message, ModelRequest)
               for part in message.parts if isinstance(part, ToolReturnPart)
               for item in (part.content if isinstance(part.content, list | tuple)
                            else [part.content]))


def with_pictures_capped(messages: list[ModelMessage], cap: int | None = None,
                         keep: int | None = None) -> list[ModelMessage]:
    """The messages with the oldest pictures replaced by a note naming them, as far as
    `pictures_to_drop` says; messages that need no change are returned as they are.

    Notes left by an earlier cut (or by an older Hotend, which replaced every picture) count
    as the pictures they stand for, so a cut once made is never moved. Every thinking part
    after the first picture replaced now is dropped, the tool loop in progress included:
    they were made over the picture, and a provider that binds its thinking to the
    conversation rejects them once it changed (see the note above `_NOT_KEPT`).
    """
    slots: list[tuple[int, int, int | None]] = []
    for m, message in enumerate(messages):
        if not isinstance(message, ModelRequest):
            continue
        for p, part in enumerate(message.parts):
            if not isinstance(part, ToolReturnPart):
                continue
            if isinstance(part.content, list | tuple):
                slots.extend((m, p, i) for i, item in enumerate(part.content)
                             if _is_picture_slot(item))
            elif _is_picture_slot(part.content):
                slots.append((m, p, None))
    drop = pictures_to_drop(len(slots), cap, keep)
    targets: dict[tuple[int, int], set[int | None]] = {}
    for m, p, i in slots[:drop]:
        content = messages[m].parts[p].content  # type: ignore[union-attr]
        item = content if i is None else content[i]
        if isinstance(item, BinaryContent):
            targets.setdefault((m, p), set()).add(i)
    if not targets:
        return messages
    first = min(m for m, _ in targets)

    def note(item: Any) -> Any:
        return _PICTURE_NOTE.format(item.identifier) if isinstance(item, BinaryContent) else item

    cleaned: list[ModelMessage] = []
    for m, message in enumerate(messages):
        if isinstance(message, ModelRequest) and any(key[0] == m for key in targets):
            parts = list(message.parts)
            for (tm, p), items in targets.items():
                if tm != m:
                    continue
                part = parts[p]
                assert isinstance(part, ToolReturnPart)
                if None in items:
                    content: Any = note(part.content)
                else:
                    content = [note(item) if i in items else item
                               for i, item in enumerate(part.content)]
                parts[p] = dataclasses.replace(part, content=content)
            message = dataclasses.replace(message, parts=parts)
        elif first < m and isinstance(message, ModelResponse):
            kept = _without_thinking_parts(message)
            if kept is None:
                continue
            message = kept
        cleaned.append(message)
    return cleaned


def dump_history(messages: list[ModelMessage]) -> list[Any]:
    """The conversation as it is stored: as it was sent, pictures included, cut as
    `with_pictures_capped` says."""
    return ModelMessagesTypeAdapter.dump_python(with_pictures_capped(messages), mode="json")
