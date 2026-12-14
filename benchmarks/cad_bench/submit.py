"""Harbor adapter for scoring sealed Hotend submissions with no further model calls."""

import hashlib
import json
import os
from pathlib import Path

from harbor.agents.base import BaseAgent

from prepare import digest


def match_case(root: Path, instruction: str):
    # Bind by full prompt, independent of Harbor's trial names or job scheduling order.
    key = digest(instruction)
    candidates = []
    for metrics in root.glob("*/metrics.json"):
        record = json.loads(metrics.read_text())
        if record["instruction_sha256"] == key:
            candidates.append((metrics.parent / "final.py", record))
    if len(candidates) != 1:
        raise ValueError("Expected exactly one sealed submission for this instruction")
    path, record = candidates[0]
    if (
        record["id"] != path.parent.name
        or path.is_symlink()
        or path.parent.is_symlink()
        or hashlib.sha256(path.read_bytes()).hexdigest() != record["final_sha256"]
    ):
        raise ValueError("Invalid submission path or digest")
    return path, record


class Hotend(BaseAgent):
    @staticmethod
    def name():
        return "hotend"

    def version(self):
        return "0.1.2"

    async def setup(self, environment):
        pass

    async def run(self, instruction, environment, context):
        path, record = match_case(Path(os.environ["HOTEND_SUBMISSIONS"]), instruction)
        usage = record["usage"]
        context.n_input_tokens = usage["input"]
        context.n_output_tokens = usage["output"]
        context.n_cache_tokens = usage["read"]
        context.cost_usd = usage["estimated_usd"]
        context.metadata = record
        await environment.upload_file(
            source_path=path, target_path="/workspace/final.py"
        )
