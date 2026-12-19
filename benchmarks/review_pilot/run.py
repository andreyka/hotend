"""Replay identical drafts under three review policies without a model, network or printer."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from designs import drafts
from measure import measure
from prepare import HERE, ROOT, fixture_hashes, sha, stage

MODES = ("off", "always", "selective")
ANSWER = ("Looked at: I checked the current assembly views. The measurements describe "
          "only this revision. Any open concerns remain unverified.")


class Replay:
    """Replies depend only on the scripted conversation phase, never the grade or policy."""

    def __init__(self, draft):
        self.draft = draft
        self.calls = []
        self.reviews = 0
        self.proposed = False
        self.error = None

    def answer(self, request):
        from agent_canned import _responses

        if request.get("store") is not False or not request["stream"] or request["model"] != "gpt-6":
            raise ValueError("unexpected provider request")
        tools = {spec["name"] for spec in request.get("tools", [])}
        if len(self.calls) > 12:
            raise RuntimeError("request ceiling")
        reply, tool = None, None
        if not tools:
            if not self.calls or self.reviews > 1:
                raise ValueError("unexpected review order")
            finding = self.draft.review(followup=bool(self.reviews))
            self.reviews += 1
            self.calls.append("review/" + finding["verdict"])
            reply = json.dumps(finding)
        elif "write_model_code" in tools:
            if not self.calls:
                self.calls.append("draft")
                tool = ("write_model_code", {"code": self.draft.first})
            elif self.reviews and not self.proposed and self.draft.proposed is not None:
                self.proposed = True
                self.calls.append("proposal")
                tool = ("write_model_code", {"code": self.draft.proposed})
            else:
                # The normal designer can independently request a retry. Decline
                # to edit in this control so the same draft reaches every policy.
                self.calls.append("reply")
                reply = ANSWER
        else:
            raise ValueError("unrecognized tool request")
        return _responses(reply, tool, len(self.calls))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.connection.settimeout(20)
        replay = self.server.replay
        size = int(self.headers.get("Content-Length", "0"))
        if (self.path != "/v1/responses" or not 0 < size <= 16 * 1024 * 1024
                or self.headers.get("authorization") != "Bearer inert-loopback-test"):
            self.send_error(400)
            return
        try:
            with self.server.lock:
                body = replay.answer(json.loads(self.rfile.read(size)))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except (KeyError, TypeError, ValueError, RuntimeError, OSError):
            replay.error = traceback.format_exc()
            self.send_error(400)


def trial(task):
    root, mode, draft = task
    location = root / "runs" / mode / draft.key
    location.mkdir(parents=True)
    (location / "brief.txt").write_text(draft.brief)
    replay = Replay(draft)
    source = root / "snapshot"
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.lock = threading.Lock()
        server.replay = replay
        threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05},
                         daemon=True).start()
        # Allowlist the environment. No provider keys, proxies, previous project
        # paths, user preferences or printer credentials go into a trial.
        env = {
            "PATH": os.environ["PATH"], "HOME": str(location),
            "HOTEND_PYTHON": str(root / "venv/bin/python"),
            "HOTEND_PYTHON_SRC": str(source / "python"),
            "HOTEND_SANDBOX_BIN": str(root / "hotend-sandbox"),
            "PILOT_MODE": mode, "PILOT_DIR": str(location), "PILOT_PORT": str(server.server_port),
            "PYTHONDONTWRITEBYTECODE": "1", "OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1",
        }
        try:
            start = time.monotonic()
            with (location / "execution.log").open("wb") as log:
                completed = subprocess.run(
                    [root / "offline-core", "--ignored", "--exact",
                     "review_pilot::conversation", "--nocapture"],
                    cwd=source / "crates/hotend-core", env=env,
                    stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, timeout=270, check=False,
                )
        finally:
            server.shutdown()
            (location / "traffic.json").write_text(json.dumps({
                "events": replay.calls, "transport_error": replay.error,
                "seconds": round(time.monotonic() - start, 2),
            }))
    if replay.error or completed.returncode or not (location / "result.json").is_file():
        print("FAILED", mode, draft.key, flush=True)
    else:
        print("Done", mode, draft.key, len(replay.calls), "requests", flush=True)


def load(path):
    return json.loads(path.read_bytes())


def same_step(reference, candidate):
    """Different OCC style record order is permitted, different material isn't."""
    from build123d import import_step

    a, b = reference.read_bytes(), candidate.read_bytes()
    if a == b:
        return True
    # The exporter emits B-rep records before the presentation style table.
    sep = b" = MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION"
    if sep not in a or a.partition(sep)[0] != b.partition(sep)[0]:
        return False
    left, right = (import_step(p).children for p in (reference, candidate))
    if len(left) != len(right) or not left:
        return False
    for x, y in zip(left, right, strict=True):
        if (x.label != y.label or tuple(x.color) != tuple(y.color)
                or not x.is_valid or not y.is_valid or abs(x.volume - y.volume) > 1e-6):
            return False
        if x.cut(y).volume > 1e-6 or y.cut(x).volume > 1e-6:
            return False
    return True


def verify(root):
    candidate = load(root / "candidate.json")
    manifest = root / "sources.json"
    if (candidate["fixtures"] != fixture_hashes()
            or candidate["sha256"] != sha(manifest.read_bytes())
            or candidate["core"] != sha((root / "offline-core").read_bytes())
            or candidate["sandbox"] != sha((root / "hotend-sandbox").read_bytes())):
        raise RuntimeError("frozen fixture or binary changed")
    for path, digest in load(manifest).items():
        if path.startswith("python/") and sha((root / "snapshot" / path).read_bytes()) != digest:
            raise RuntimeError(f"runtime source changed: {path}")
    return candidate


def evaluate(root):
    candidate = verify(root)
    rows = []
    cache = {}
    initial = {}
    for draft in drafts():
        for mode in MODES:
            directory = root / "runs" / mode / draft.key
            result = load(directory / "result.json")
            traffic = load(directory / "traffic.json")
            events = traffic["events"]
            first = result["versions"][0]
            if (traffic["transport_error"] or first["n"] != 1
                    or first["hash"] != sha(draft.first.encode())):
                raise RuntimeError(f"{directory} did not reproduce the original draft")
            # The reviewer and any correction already finished. Score the
            # original and active STEP exports without exposing a grader to either.
            digest = sha((directory / "1.step").read_bytes())
            base = initial.setdefault(draft.key, directory / "1.step")
            if not same_step(base, directory / "1.step"):
                raise RuntimeError(f"{directory} changed the starting STEP")
            observed = []
            for n in [1, result["active"]]:
                path = directory / f"{n}.step"
                key = sha(path.read_bytes())
                if key not in cache:
                    cache[key] = measure(path)
                observed.append(cache[key])
            before, after = observed
            review = result["review"]
            if review["step"] == "waiting":
                end = review["why"]
            else:
                end = review["summary"]["end"]
            rows.append({
                "case": draft.key, "mode": mode, "end": end,
                "policy_error": end in {
                    "review_failed", "fix_failed", "fix_budget", "fix_cut", "failed_files",
                    "no_reviewer", "no_key", "time_limit", "day_limit", "stopped", "closed",
                },
                "first_sha256": digest, "same_bytes": sha(base.read_bytes()) == digest, "before": before, "after": after,
                "pass": all(after.values()), "corrected": not all(before.values()) and all(after.values()),
                "property_regressed": any(ok and not after.get(k) for k, ok in before.items()),
                "active_revision": result["active"], "retained_change": result["active"] != 1,
                "proposal": "proposal" in events,
                "review_requests": sum(s.startswith("review/") for s in events),
                "requests": len(events), "seconds": traffic["seconds"],
            })
    summary = {}
    for mode in MODES:
        part = [row for row in rows if row["mode"] == mode]
        summary[mode] = {
            "cases": len(part), "initial_pass": sum(all(row["before"].values()) for row in part),
            **{k: sum(row[k] for row in part) for k in (
                "pass", "corrected", "property_regressed", "proposal", "retained_change",
                "review_requests", "requests", "policy_error",
            )},
            "seconds": round(sum(row["seconds"] for row in part), 2),
        }
    print(json.dumps(summary, indent=2))
    (root / "report.json").write_text(json.dumps({
        "type": "scripted policy replay", "candidate": candidate, "summary": summary, "trials": rows,
    }, indent=2) + "\n")
    if any(row["policy_error"] for row in rows):
        raise RuntimeError("review policy failures recorded in report.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="A new, empty directory outside the checkout")
    parser.add_argument("--jobs", type=int, choices=range(1, 9), default=3)
    parser.add_argument("--phase", choices=["stage", "play", "score", "all"], default="all")
    args = parser.parse_args()
    out = args.output.resolve()
    if out.is_relative_to(ROOT):
        parser.error("Use a new output folder outside the checkout")
    if load(HERE / "freeze.json") != fixture_hashes():
        parser.error("Frozen inputs do not match")
    if args.phase in ("all", "stage"):
        if out.exists():
            parser.error("A new staging folder is required")
        stage(out)
    if args.phase in ("all", "play"):
        if (out / "runs").exists() or load(out / "fixtures.json") != fixture_hashes():
            parser.error("Missing frozen staging copy or run already started")
        verify(out)
        sys.path.insert(0, str(ROOT / "python/tests/agent"))
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            list(pool.map(trial, [(out, m, d) for d in drafts() for m in MODES]))
    if args.phase in ("all", "play", "score"):
        evaluate(out)


if __name__ == "__main__":
    main()
