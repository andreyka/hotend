"""Read-only usage meter for Hotend. No key or transcript text in the report."""

import json
import sqlite3
from collections import Counter


def tally(usage, b, calls=1):
    b["calls"] += int(calls)
    for name in (
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
        "cache_write_1h_tokens",
    ):
        b[name] += int(usage.get(name, 0))
    if usage.get("cost") is not None:
        b["with_cost"] += calls
        b["cost"] += float(usage["cost"])


def value(b):
    i, c, w, h, o = (
        b[k]
        for k in (
            "input_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cache_write_1h_tokens",
            "output_tokens",
        )
    )
    reg = i - c - w
    if reg < 0 or not 0 <= h <= w:
        raise ValueError("Inconsistent cache usage")
    rate = round((8 * reg + 0.2 * c + 10 * (w - h) + 16 * h + 40 * o) * 1e-6, 7)
    return {
        "calls": b["calls"],
        "input": i,
        "output": o,
        "read": c,
        "write_5m": w - h,
        "write_1h": h,
        "estimated_usd": rate,
        "logged_usd": round(b["cost"], 7) if b["calls"] == b["with_cost"] else None,
    }


def review_metadata(evals, stderr, rounds):
    """An omitted flag disables review. Zero explicitly requests a report."""
    if rounds is None:
        if any(line.startswith("HOTEND_REVIEW_JSON=") for line in stderr.splitlines()):
            raise ValueError("Unexpected review summary with review disabled")
        return {"rounds": None, "end": "off"}
    if type(rounds) is not int or rounds not in range(6):
        raise ValueError("Invalid review limit in run manifest")
    return evals._review_metadata(stderr, rounds)


def read_db(path, *, review_enabled=True):
    designer, review = Counter(), Counter()
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    try:
        db.execute("begin")
        if (
            not review_enabled
            and db.execute(
                "SELECT 1 FROM audit WHERE kind IN ('review_start', 'review', 'review_cycle')"
            ).fetchone()
        ):
            raise ValueError("Unexpected review activity with review disabled")
        for (history,) in db.execute("select history_json from chat_messages"):
            for message in json.loads(history):
                if message.get("usage"):
                    tally(message["usage"], designer)
        for (detail,) in db.execute(
            "select detail_json from audit where kind='review' order by id"
        ):
            usage = json.loads(detail).get("usage") or {}
            tally(usage, review, usage.get("llm_requests", 1))
        versions = list(
            db.execute("select number,status from versions order by number")
        )
        requests = db.execute(
            "select count(*) from audit where kind='egress' and name='anthropic'"
        ).fetchone()[0]
    finally:
        db.close()
    return designer, review, versions, requests
