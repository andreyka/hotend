"""Offline Responses API fixture behind BenchCAD's meter. No provider clients.

Every example gets the same fixed events. A real Hotend write, then a generic
answer, exercise the designer. A tool-free call exercises the review parser.
Only counts and fixed labels leave memory. Never use this to measure quality.
"""

import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from uuid import uuid4

OUTPUT_TOKENS = int(os.getenv("STUB_OUTPUT_TOKENS", "1000"))
BLOCK = """from build123d import Box
PARAMS = {}
USE = {"kind": "other", "purpose": "Check a calibration block", "characteristics": [
    {"id": "height", "part": "block", "what": "The printed block is 10 mm high",
     "feature": "Flat parallel faces 10 mm apart",
     "proof": {"cannot_check": "Measure the physical print using calipers."}}
]}

def build(p, ctx):
    return {"block": Box(20, 20, 10)}
"""
ANSWER = {
    "instances": [
        {
            "part_id": "plate",
            "transform": [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]],
        }
    ],
    "parts": {"plate": "block"},
    "schema": "pcb2schematic/2.0-position",
    "coordinate_reference": "view_top/full-image",
    "components": [
        {
            "id": "r1",
            "type": "resistor",
            "center": [0.5, 0.5],
            "terminals": ["r1.1", "r1.2"],
        }
    ],
    "terminals": [
        {"id": "r1.1", "parent_component": "r1", "relative_position": [-0.4, 0.0]},
        {"id": "r1.2", "parent_component": "r1", "relative_position": [0.4, 0.0]},
    ],
    "nets": [{"id": "n"}],
    "incidences": [["r1.1", "n"]],
}
# This switch is set once for the whole developer suite by the example runner.
# Never inspect the prompt, task files or any expected output to select a graph.
if os.getenv("STUB_GRAPH_FORMAT") == "legacy":
    del ANSWER["schema"], ANSWER["coordinate_reference"], ANSWER["terminals"]
    del ANSWER["components"][0]["center"]

REVIEW = {"verdict": "nothing_more", "findings": []}


def image_count(item):
    if isinstance(item, list):
        return sum(map(image_count, item))
    if isinstance(item, dict):
        return int(item.get("type") == "input_image") + sum(
            map(image_count, item.values())
        )
    return 0


def action_for(body):
    if not body.get("tools"):
        return "review"
    if any(item.get("type") == "function_call_output" for item in body["input"]):
        return "answer"
    if any(tool.get("name") == "write_model_code" for tool in body["tools"]):
        return "save"
    raise ValueError("missing write_model_code")


def events(action):
    serial = uuid4().hex
    response = {
        "id": f"resp_{serial}",
        "object": "response",
        "created_at": 1,
        "model": "offline",
        "status": "in_progress",
        "output": [],
        "parallel_tool_calls": True,
        "tool_choice": "auto",
        "tools": [],
    }
    yield {"type": "response.created", "response": response}
    if action == "save":
        args = json.dumps({"code": BLOCK, "note": "Offline block fixture"})
        item = {
            "id": f"fc_{serial}",
            "type": "function_call",
            "name": "write_model_code",
            "call_id": f"call_{serial}",
            "arguments": "",
            "status": "in_progress",
        }
        yield {"type": "response.output_item.added", "output_index": 0, "item": item}
        pos = {"item_id": item["id"], "output_index": 0}
        yield {"type": "response.function_call_arguments.delta", **pos, "delta": args}
        yield {
            "type": "response.function_call_arguments.done",
            **pos,
            "arguments": args,
            "name": item["name"],
        }
        done = dict(item, arguments=args, status="completed")
    else:
        text = (
            json.dumps(REVIEW)
            if action == "review"
            else "```json\n" + json.dumps(ANSWER) + "\n```"
        )
        item = {
            "id": f"msg_{serial}",
            "type": "message",
            "role": "assistant",
            "content": [],
            "status": "in_progress",
        }
        yield {"type": "response.output_item.added", "output_index": 0, "item": item}
        pos = {"item_id": item["id"], "output_index": 0, "content_index": 0}
        part = {"type": "output_text", "text": "", "annotations": []}
        yield {"type": "response.content_part.added", **pos, "part": part}
        yield {
            "type": "response.output_text.delta",
            **pos,
            "delta": text,
            "logprobs": [],
        }
        yield {"type": "response.output_text.done", **pos, "text": text, "logprobs": []}
        part = dict(part, text=text)
        yield {"type": "response.content_part.done", **pos, "part": part}
        done = dict(item, status="completed", content=[part])
    yield {"type": "response.output_item.done", "output_index": 0, "item": done}
    usage = {
        "input_tokens": 100,
        "output_tokens": OUTPUT_TOKENS,
        "total_tokens": 100 + OUTPUT_TOKENS,
        "input_tokens_details": {"cached_tokens": 0},
        "output_tokens_details": {"reasoning_tokens": 0},
    }
    yield {
        "type": "response.completed",
        "response": dict(response, status="completed", output=[done], usage=usage),
    }


def reply(body):
    if body.get("stream") is not True or not isinstance(body.get("input"), list):
        raise ValueError("expected a streamed Responses request")
    action = action_for(body)
    effort = (body.get("reasoning") or {}).get("effort")
    if effort not in (None, "minimal", "none", "low", "medium", "high", "xhigh", "max"):
        effort = "other"
    record = {
        "role": "reviewer" if action == "review" else "designer",
        "action": action,
        "effort": effort,
        "images": image_count(body["input"]),
        "output_tokens": OUTPUT_TOKENS,
    }
    # One O_APPEND write per request, even with many trial containers sharing the mount.
    path = Path(os.getenv("STUB_DIR", "/stub")) / "requests.jsonl"
    with path.open("ab", buffering=0) as log:
        log.write((json.dumps(record) + "\n").encode())
    return "".join(
        f"event: {ev['type']}\ndata: {json.dumps(dict(ev, sequence_number=i))}\n\n"
        for i, ev in enumerate(events(action))
    ).encode()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != "/v1/responses":
            return self.send_error(404)
        if self.headers.get("Authorization") != "Bearer hotend-offline":
            return self.send_error(401)
        try:
            size = int(self.headers["Content-Length"])
            if not 0 < size <= 32 << 20:
                return self.send_error(413)
            data = reply(json.loads(self.rfile.read(size)))
        except (ValueError, TypeError, AttributeError, KeyError, RecursionError):
            return self.send_error(400)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    Path(os.getenv("STUB_DIR", "/stub")).mkdir(parents=True, exist_ok=True)
    ThreadingHTTPServer(("", 8000), Handler).serve_forever()
