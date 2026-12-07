"""Pictures the maker attached to a message (docs/PROTOCOL.md section 5).

The core decides everything about them; this module only puts bytes where the core says and
takes them out again before the conversation is stored:

- `user_message.attachments` are the pictures of the new message: each a `marker` (the text
  that stands for it in the stored conversation) and its JPEG as base64. The maker's message
  goes to the model as its text followed by the pictures.
- `carry` lists markers of earlier messages of the chat with what each becomes for this run:
  its JPEG again (`jpeg_b64`) or a plain `line`. A marker the core does not list stays as it
  is, a plain line.
- Before the conversation is returned, every picture and line put in for a marker is turned
  back into that marker, so the stored conversation never holds an attachment's bytes, and an
  older Hotend reading it sees a plain line.

A marker is only ever its own item of a maker's message, after the text: the maker's typed
text is the first item and is never read as a marker, whatever it says.
"""

from __future__ import annotations

import base64
import binascii
import dataclasses
import hashlib
import re
from typing import Any

from pydantic_ai import BinaryContent
from pydantic_ai.messages import ModelMessage, ModelRequest, UserPromptPart

MAX_ATTACHMENTS = 4
MAX_CARRY = 12
MAX_MARKER_CHARS = 300
MAX_PICTURE_BYTES = 4 * 1024 * 1024
_IDENTIFIER = "hotend-attachment-{}"
_SHA256 = re.compile(r"[0-9a-f]{64}\Z")


class BadAttachments(ValueError):
    """The core's attachment params are not as the protocol says."""


def _jpeg(value: Any) -> bytes:
    if not isinstance(value, str):
        raise BadAttachments("a picture must be base64 text")
    try:
        data = base64.b64decode(value, validate=True)
    except (binascii.Error, ValueError) as error:
        raise BadAttachments("a picture is not base64") from error
    if not data.startswith(b"\xff\xd8\xff") or len(data) > MAX_PICTURE_BYTES:
        raise BadAttachments(f"a picture must be a JPEG of at most {MAX_PICTURE_BYTES} bytes")
    return data


def _marker(value: Any) -> str:
    if (not isinstance(value, str) or not value or len(value) > MAX_MARKER_CHARS
            or "\n" in value):
        raise BadAttachments("a marker must be one line of text")
    return value


@dataclasses.dataclass
class Attachments:
    """The pictures of one run and how to take them out again."""

    new: list[tuple[str, BinaryContent]] = dataclasses.field(default_factory=list)
    carry: dict[str, BinaryContent | str] = dataclasses.field(default_factory=dict)
    # What was put in, back to the marker it stands for.
    _back: dict[str, str] = dataclasses.field(default_factory=dict)

    @classmethod
    def from_params(cls, attachments: Any, carry: Any) -> Attachments:
        out = cls()
        if attachments is None:
            attachments = []
        if not isinstance(attachments, list) or len(attachments) > MAX_ATTACHMENTS:
            raise BadAttachments(f"`attachments` must be a list of at most {MAX_ATTACHMENTS}")
        for item in attachments:
            if not isinstance(item, dict) or set(item) != {"sha256", "marker", "jpeg_b64"}:
                raise BadAttachments("an attachment must be {sha256, marker, jpeg_b64}")
            sha256 = item["sha256"]
            if not isinstance(sha256, str) or not _SHA256.match(sha256):
                raise BadAttachments("an attachment's sha256 must be 64 hex characters")
            marker = _marker(item["marker"])
            picture = out._picture(sha256, _jpeg(item["jpeg_b64"]), marker)
            out.new.append((marker, picture))
        if carry is None:
            carry = []
        if not isinstance(carry, list) or len(carry) > 4 * MAX_CARRY:
            raise BadAttachments("`carry` must be a short list")
        for item in carry:
            if not isinstance(item, dict) or "marker" not in item:
                raise BadAttachments("a carried marker must be {marker, ...}")
            marker = _marker(item["marker"])
            if set(item) == {"marker", "sha256", "jpeg_b64"}:
                sha256 = item["sha256"]
                if not isinstance(sha256, str) or not _SHA256.match(sha256):
                    raise BadAttachments("a carried sha256 must be 64 hex characters")
                out.carry[marker] = out._picture(sha256, _jpeg(item["jpeg_b64"]), marker)
            elif set(item) == {"marker", "line"}:
                line = _marker(item["line"])
                if out._back.setdefault(f"line:{line}", marker) != marker:
                    raise BadAttachments("one line stands for two markers")
                out.carry[marker] = line
            else:
                raise BadAttachments("a carried marker has a picture or a line")
        if sum(isinstance(v, BinaryContent) for v in out.carry.values()) > MAX_CARRY:
            raise BadAttachments(f"at most {MAX_CARRY} pictures are carried")
        return out

    def _picture(self, sha256: str, data: bytes, marker: str) -> BinaryContent:
        if hashlib.sha256(data).hexdigest() != sha256:
            raise BadAttachments("a picture is not the bytes its sha256 names")
        identifier = _IDENTIFIER.format(sha256)
        if self._back.setdefault(f"id:{identifier}", marker) != marker:
            raise BadAttachments("one picture stands for two markers")
        return BinaryContent(data=data, media_type="image/jpeg", identifier=identifier)

    def prompt(self, text: str) -> str | list[Any]:
        """The maker's new message: the text, then the pictures."""
        if not self.new:
            return text
        return [text, *(picture for _, picture in self.new)]

    def _rewrite(self, messages: list[ModelMessage], item_of: Any) -> list[ModelMessage]:
        changed = False
        out: list[ModelMessage] = []
        for message in messages:
            if isinstance(message, ModelRequest):
                touched = False
                parts = list(message.parts)
                for p, part in enumerate(parts):
                    if not (isinstance(part, UserPromptPart)
                            and isinstance(part.content, list | tuple) and len(part.content) > 1):
                        continue
                    items = list(part.content)
                    new_items = [items[0], *(item_of(item) for item in items[1:])]
                    if any(a is not b for a, b in zip(items, new_items, strict=True)):
                        parts[p] = dataclasses.replace(part, content=new_items)
                        touched = changed = True
                if touched:
                    message = dataclasses.replace(message, parts=parts)
            out.append(message)
        return out if changed else messages

    def expand(self, history: list[ModelMessage]) -> list[ModelMessage]:
        """The stored conversation with each marker the core listed replaced by its picture
        or line."""
        if not self.carry:
            return history

        def item_of(item: Any) -> Any:
            return self.carry.get(item, item) if isinstance(item, str) else item
        return self._rewrite(history, item_of)

    def collapse(self, messages: list[ModelMessage]) -> list[ModelMessage]:
        """The conversation with every picture and line put in for a marker turned back into
        the marker."""
        if not self._back:
            return messages

        def item_of(item: Any) -> Any:
            if isinstance(item, BinaryContent) and item.identifier:
                return self._back.get(f"id:{item.identifier}", item)
            if isinstance(item, str):
                return self._back.get(f"line:{item}", item)
            return item
        return self._rewrite(messages, item_of)
