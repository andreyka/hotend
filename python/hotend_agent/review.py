"""One design review: `review.run` params in, the reviewer's answer out as it came
(docs/PROTOCOL.md section 5.3).

Guarantees:
- One streamed model request through `CoreTransport`, with no tools and no history: the
  core's fixed instructions as the system prompt, and the core's text with its pictures as
  the one user message. Nothing else is added, and nothing of the answer is judged here: the
  core reads it.
- The result is `{"text", "finish_reason", "usage"}`, or `{"error", "usage"}` when the
  request was refused by the core or failed at the provider. It never raises for either.
- A `thinking_level` goes to a Google model as it is named; without one the model decides.
- `cancel()` ends it with `{"error": "cancelled", "cancelled": true, "usage": {}}`.
- Nothing here logs the instructions, the text, a picture or the answer.
"""

from __future__ import annotations

import asyncio
import base64
import binascii
import logging
import re
from typing import Any

from pydantic_ai import BinaryContent
from pydantic_ai.direct import model_request_stream
from pydantic_ai.exceptions import AgentRunError, ModelAPIError, UserError
from pydantic_ai.messages import (
    ModelRequest,
    SystemPromptPart,
    TextPart,
    UserPromptPart,
)
from pydantic_ai.models import ModelRequestParameters
from pydantic_ai.settings import ModelSettings

from .channel import Channel, ChannelClosed
from .providers import (
    PROVIDER_KINDS,
    UnknownProvider,
    build_model,
    http_client,
    model_settings,
)
from .runner import BadRunParams, model_error_text, refused_status
from .transport import CoreTransport

log = logging.getLogger("hotend_agent.review")

#: Bound user and design text separately. Core-owned instructions share the
#: transport and provider request limits without a second character cap.
MAX_TEXT_CHARS = 25_000
#: The most pictures, and the most bytes of one.
MAX_IMAGES = 8
MAX_IMAGE_BYTES = 2 * 1024 * 1024
_PNG = b"\x89PNG\r\n\x1a\n"
_JPEG = b"\xff\xd8\xff"
_REFERENCES = ("Maker reference A", "Maker reference B")
_NAME = re.compile(r"[A-Za-z][A-Za-z ]{0,23}\Z")


def _string(params: dict[str, Any], key: str, limit: int | None) -> str:
    value = params.get(key)
    if not isinstance(value, str) or not value.strip():
        raise BadRunParams(f"`{key}` must be a non-empty string")
    if limit is not None and len(value) > limit:
        raise BadRunParams(f"`{key}` is longer than {limit} characters")
    return value


def _images(value: Any) -> list[tuple[str, BinaryContent]]:
    if not isinstance(value, list) or not value:
        raise BadRunParams("`images` must be a non-empty array")
    if len(value) > MAX_IMAGES:
        raise BadRunParams(f"at most {MAX_IMAGES} images")
    out = []
    references = 0
    for image in value:
        if not isinstance(image, dict):
            raise BadRunParams("an image must be an object")
        name = image.get("name")
        if not isinstance(name, str) or not _NAME.match(name):
            raise BadRunParams("an image name must be a short plain name")
        if name in _REFERENCES:
            if not out or _REFERENCES.index(name) != references:
                raise BadRunParams("references must follow the views in order")
            references += 1
            key, magic, media = "jpeg_b64", _JPEG, "image/jpeg"
        elif references:
            raise BadRunParams("views must precede references")
        else:
            key, magic, media = "png_b64", _PNG, "image/png"
        if set(image) != {"name", key}:
            raise BadRunParams(f"image {name!r} must contain only name and {key}")
        data = image[key]
        try:
            raw = base64.b64decode(data, validate=True) if isinstance(data, str) else b""
        except (binascii.Error, ValueError):
            raw = b""
        if not raw.startswith(magic) or len(raw) > MAX_IMAGE_BYTES:
            raise BadRunParams(f"image {name!r} must be {media} of at most {MAX_IMAGE_BYTES} bytes")
        out.append((name, BinaryContent(data=raw, media_type=media)))
    return out


#: The thinking levels the core may ask of a Google model that takes one.
THINKING_LEVELS = ("low", "medium", "high")


class ReviewSession:
    """One review. Build it from the `review.run` params, then await `run()`."""

    def __init__(self, channel: Channel, params: Any) -> None:
        if not isinstance(params, dict):
            raise BadRunParams("params must be an object")
        run_id = params.get("run_id")
        if not isinstance(run_id, str) or not run_id:
            raise BadRunParams("`run_id` must be a non-empty string")
        self.run_id = run_id
        self._instructions = _string(params, "instructions", limit=None)
        self._text = _string(params, "text", MAX_TEXT_CHARS)
        self._images = _images(params.get("images"))
        self._settings = model_settings(params.get("max_output_tokens"))
        provider = params.get("provider")
        level = params.get("thinking_level")
        if level is not None:
            google = isinstance(provider, dict) and provider.get("kind") == "google"
            if level not in THINKING_LEVELS or not google:
                raise BadRunParams("`thinking_level` must be one of "
                                   f"{THINKING_LEVELS}, for a Google model")
            # The level alone: these models take no thinking budget, and their thinking is
            # not asked for.
            self._settings = ModelSettings(**{  # type: ignore[typeddict-item]
                **self._settings, "google_thinking_config": {"thinking_level": level.upper()}})
        if not isinstance(provider, dict):
            raise BadRunParams("`provider` must be an object")
        kind = provider.get("kind")
        if kind not in PROVIDER_KINDS:
            raise BadRunParams(f"unknown provider kind; expected one of {PROVIDER_KINDS}")
        model, base_url, token = (provider.get("model"), provider.get("base_url"),
                                  params.get("egress_token"))
        if not all(isinstance(v, str) and v for v in (model, base_url, token)):
            raise BadRunParams("`provider.model`, `provider.base_url` and `egress_token` "
                               "must be non-empty strings")
        self._transport = CoreTransport(channel, self.run_id, token)
        try:
            self._model = build_model(kind, model, base_url, http_client(self._transport))
        except (UnknownProvider, UserError, ValueError, ImportError) as error:
            raise BadRunParams(f"cannot set up the {kind} provider: {error}") from error
        self._task: asyncio.Task[Any] | None = None
        self._cancelled = False

    def cancel(self) -> None:
        """Stops the review; `run()` then returns the cancelled result."""
        self._cancelled = True
        if self._task is not None:
            self._task.cancel()

    def cancelled_result(self) -> dict[str, Any]:
        return {"error": "cancelled", "cancelled": True, "usage": {}}

    def _content(self) -> list[Any]:
        content: list[Any] = [self._text]
        for name, image in self._images:
            content.append(f"Picture: {name}")
            content.append(image)
        return content

    async def run(self) -> dict[str, Any]:
        """Makes the one request and returns its answer as it came."""
        self._task = asyncio.current_task()
        if self._cancelled:
            return self.cancelled_result()
        request = ModelRequest(parts=[SystemPromptPart(content=self._instructions),
                                      UserPromptPart(content=self._content())])
        try:
            async with model_request_stream(
                self._model, [request], model_settings=self._settings,
                model_request_parameters=ModelRequestParameters(), instrument=False,
            ) as stream:
                async for _ in stream:
                    pass
                response = stream.get()
        except asyncio.CancelledError:
            return self.cancelled_result()
        except ChannelClosed:
            raise
        except ModelAPIError as error:
            result: dict[str, Any] = {"error": model_error_text(error, self._transport),
                                      "usage": {}}
            status = refused_status(error, self._transport)
            if status is not None:
                result["status"] = status
            return result
        except (AgentRunError, UserError) as error:
            log.warning("review %s: the answer could not be read (%s)", self.run_id,
                        type(error).__name__)
            return {"error": "The AI model's answer could not be read.", "usage": {}}
        usage = response.usage
        text = "".join(part.content for part in response.parts if isinstance(part, TextPart))
        log.info("review %s finished: %s", self.run_id, response.finish_reason)
        return {
            "text": text,
            "finish_reason": response.finish_reason,
            "usage": {
                "input_tokens": usage.input_tokens,
                "output_tokens": usage.output_tokens,
                "cache_read_tokens": usage.cache_read_tokens,
                "cache_write_tokens": usage.cache_write_tokens,
            },
        }
