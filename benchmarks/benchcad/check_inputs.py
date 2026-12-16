"""Check the exact Hotend input adapter on a staged Public or example set.

Run with Hotend's Python. Reads only the non-reportable index, instructions and
agent-side input folders. The aggregate output contains no benchmark content.
"""

import argparse
import json
import re
import tempfile
from collections import Counter
from pathlib import Path

from PIL import Image
from public_tasks import DATASET as PUBLIC
from sample_tasks import DATASET as EXAMPLES
from worker import prepare


def check(tasks):
    tasks = tasks.resolve()
    index = json.loads((tasks / "dataset.json").read_text())
    if index["reportable"] is not False or index["dataset"] not in {PUBLIC, EXAMPLES}:
        raise ValueError("Expected staged examples or BenchCAD Public")
    rows = index["tasks"]
    if (
        not rows
        or len(rows) != index["n_tasks"]
        or len({r["name"] for r in rows}) != len(rows)
    ):
        raise ValueError("Incomplete or duplicate input list")
    counts = Counter(grouped_cases=0)
    kinds = Counter()
    for row in rows:
        if not re.fullmatch("t[1-6]-case[0-9]+", row["name"]):
            raise ValueError("Bad trial name")
        folder = tasks / row["name"]
        root = folder / "environment/task"
        brief = folder / "instruction.md"
        if root.resolve() != root or brief.resolve() != brief:
            raise ValueError("Linked input")
        with tempfile.TemporaryDirectory() as temp:
            kind, prompt, images, count = prepare(root, Path(temp), brief.read_text())
            if row["kind"] != kind or len(images) > 4:
                raise ValueError("Inconsistent submission type or attachment count")
            for path in images:
                with Image.open(path) as image:
                    if (
                        image.width * image.height > 40_000_000
                        or path.stat().st_size > 64 << 20
                    ):
                        raise ValueError("Image exceeds Hotend attachment limits")
                    image.verify()
            counts.update(
                checked=1,
                views=count,
                attachments=len(images),
                grouped_cases=int(count > 4),
            )
            counts["max_message_bytes"] = max(
                counts["max_message_bytes"], len(prompt.encode())
            )
            kinds[kind] += 1
    return dict(
        counts,
        dataset=index["dataset"],
        check="inputs_only",
        reportable=False,
        kinds=dict(kinds),
    )


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--tasks", type=Path, required=True)
    print(json.dumps(check(cli.parse_args().tasks)))
