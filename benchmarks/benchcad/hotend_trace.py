"""Write a private Harbor trajectory for audits. Keep it out of public results."""

import json
import tempfile
from collections import defaultdict, deque
from pathlib import Path


def _tools(events, audit):
    """Use live events for the initial turn and the audit for corrections."""
    calls, results = [], []
    pending = defaultdict(deque)
    for row in events:
        event = row.get("event") or {}
        name = event.get("name")
        key = (event.get("tool_call_id"), name)
        if event.get("type") == "tool_start":
            uid = f"event-{len(calls) + 1}"
            pending[key].append(uid)
            calls.append(
                {
                    "tool_call_id": uid,
                    "function_name": name,
                    "arguments": event.get("args") or {},
                    "extra": {
                        "provider_call_id": key[0],
                        "auto": bool(event.get("auto")),
                        "args_omitted": bool(event.get("args_omitted")),
                    },
                }
            )
        elif event.get("type") == "tool_end" and pending[key]:
            results.append(
                {
                    "source_call_id": pending[key].popleft(),
                    "content": event.get("summary", ""),
                    "extra": {"ok": event.get("ok"), "images": event.get("images")},
                }
            )
    # A correction has no raw events. Keep only the recorded name, argument
    # digest and outcome. Never duplicate the same tool via both sources.
    if not calls:
        for entry in audit:
            detail = entry.get("detail") or {}
            count = detail.get("count", 1) if entry["name"] == "(refused calls)" else 1
            for i in range(count):
                uid = f"audit-{entry['id']}-{i + 1}"
                calls.append(
                    {
                        "tool_call_id": uid,
                        "function_name": entry["name"],
                        "arguments": {},
                        "extra": {
                            "args_omitted": True,
                            "args_sha256": entry.get("args_sha256"),
                            "auto": bool(detail.get("auto")),
                        },
                    }
                )
                results.append({"source_call_id": uid, "content": entry["outcome"]})
    step = {}
    if calls:
        step["tool_calls"] = calls
    if results:
        step["observation"] = {"results": results}
    return step


def _trajectory(record, version, model):
    primary = record.get("run_id") or record["project"]
    tools, turns, timeline = defaultdict(list), {}, []
    for entry in record.get("audit", []):
        run = entry["run_id"]
        if entry["kind"] == "tool":
            tools[run].append(entry)
        elif entry["kind"] == "agent":
            turns[run] = entry
        elif entry["kind"] == "review":
            # Only the reviewer's returned findings, never the provider payload.
            detail = entry.get("detail") or {}
            report = {
                k: detail[k] for k in ("version", "verdict", "findings") if k in detail
            }
            timeline.append(
                (
                    entry["at_ms"],
                    {
                        "source": "agent",
                        "message": json.dumps(report),
                        "extra": {
                            "role": "review",
                            "run_id": run,
                            "outcome": entry["outcome"],
                        },
                    },
                )
            )

    replies = {}
    for line in record.get("transcript", []):
        role, run = line["role"], line["run_id"]
        if role == "assistant":
            replies[run] = line
        else:
            timeline.append(
                (
                    line["at_ms"],
                    {
                        "source": "user" if role == "user" else "system",
                        "message": line["text"],
                        "extra": {"role": role, "run_id": run},
                    },
                )
            )

    # A failed or budget-limited turn may have calls but no assistant text.
    for run in dict.fromkeys([primary, *turns, *tools, *replies]):
        original = run == primary
        reply = replies.get(run, {})
        turn = turns.get(run, {})
        last_call = tools[run][-1]["at_ms"] if tools[run] else 0
        at = reply.get("at_ms", turn.get("at_ms", last_call))
        text = reply.get("text") or (record.get("text") if original else "") or ""
        timeline.append(
            (
                at,
                dict(
                    source="agent",
                    message=text,
                    extra={
                        "role": "designer" if original else "correction",
                        "run_id": run,
                        "outcome": turn.get("outcome"),
                        "remembered": reply.get("remembered"),
                    },
                    **_tools(record["events"] if original else [], tools[run]),
                ),
            )
        )

    steps = [
        dict(step_id=i, **step)
        for i, (_, step) in enumerate(sorted(timeline, key=lambda item: item[0]), 1)
    ]
    usage = record.get("usage") or {}
    review = (record.get("review") or {}).get("summary", {})
    totals = {"total_steps": len(steps)}
    for source, target in (
        ("input_tokens", "total_prompt_tokens"),
        ("output_tokens", "total_completion_tokens"),
    ):
        if source in usage:
            totals[target] = usage[source] + review.get(source, 0)
    return {
        "schema_version": "ATIF-v1.7",
        "session_id": primary,
        "steps": steps,
        "agent": {"name": "hotend", "version": version, "model_name": model},
        "final_metrics": totals,
        "notes": "Private evaluation trace. One agent step per Hotend turn or review. "
        "Tool calls include automatic renders. Correction arguments are recorded "
        "as digests. Token totals are agent reports. The meter is authoritative.",
    }


def write_trace(logs_dir: Path, agent_version: str, model: str) -> None:
    record = json.loads((logs_dir / "result.json").read_text())
    trace = _trajectory(record, agent_version, model)
    with tempfile.NamedTemporaryFile(dir=logs_dir, mode="w", delete=False) as stream:
        json.dump(trace, stream, allow_nan=False)
    Path(stream.name).replace(logs_dir / "trajectory.json")
