"""The device files of a job, through the worker as the core drives it: the core's checked
copy is `devices.json` in the job folder, named by `context.devices_path` (a build, which
runs the model in its own process) and by `devices_path` (the docs op that answers
`list_components`). A synthetic device only, written here; a device whose id is the shipped
sample's is ignored."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest
from conftest import build_request, prepare_job, run_worker

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "fit"))
from test_fit_devices import box_device

MODEL = '''
from build123d import Box, Pos

PARAMS = {"back": {"default": 2.0, "min": 1.0, "max": 3.0, "unit": "mm", "label": "Back",
                   "provenance": "style"}}


def build(p, ctx):
    box = ctx.component("my_box")
    pocket = box.reference.pocket("loose", ctx=ctx)
    plate = Pos(0, 0, -pocket.gap - p.back / 2) * Box(100, 150, p.back)
    # An opening whose edge runs across the middle of the flat area.
    plate -= Pos(-10, 0, -5) * Box(20, 30, 20)
    pocket.place(Pos(0, 0, 0))
    return {"plate": plate}
'''


def _devices(job_dir: Path) -> None:
    files = {"my_box": box_device(guessed=True), "sample_phone": box_device("sample_phone")}
    (job_dir / "devices.json").write_text(json.dumps(files), encoding="utf-8")


@pytest.fixture(scope="module")
def jobs(tmp_path_factory) -> dict:
    root = tmp_path_factory.mktemp("devices")
    docs = prepare_job(root / "docs", {"protocol": 0, "op": "docs", "query": "shipped component",
                                       "limit": 20, "devices_path": "devices.json"})
    _devices(docs)
    request = build_request()
    request["context"]["devices_path"] = "devices.json"
    build = prepare_job(root / "build", request)
    (build / "model.py").write_text(MODEL, encoding="utf-8")
    _devices(build)
    return {"docs": run_worker(docs), "build": run_worker(build)}


def test_the_catalogue_lists_a_device_file_quoted_and_the_shipped_sample_as_shipped(jobs):
    result = jobs["docs"].result
    assert result["status"] == "ok", result
    docs = {entry["name"].rsplit(".", 1)[-1]: entry["doc"] for entry in result["docs"]}
    assert docs["shipped_component_my_box"].startswith(
        '- my_box: "My \\"box\\"", "box" (a device file of this computer')
    assert docs["shipped_component_sample_phone"].startswith(
        "- sample_phone: Sample phone (invented), phone, 80 x 130 x 10 mm")
    assert "my_box, sample_phone (2)" in docs["shipped_components"]


def test_a_build_uses_a_device_file_and_asks_its_quoted_question(jobs):
    result = jobs["build"].result
    assert result["status"] in ("ok", "check_error"), result
    (component,) = result["components"]
    assert component["id"] == "my_box" and component["name"] == '"My \\"box\\""'
    # The model never asked for the flat area; an opening's edge crosses it and its
    # numbers are a guess: a question, quoted, in the result and the provenance row.
    question = {"requirement": "my_box_flat", "guessed_params": [], "quoted": True,
                "text": 'Device file "My \\"box\\"" asks: "Is the flat area 20 mm square? '
                        'Measure it."'}
    assert question in result["questions"]
    rows = [check for check in result["checks"] if check["id"] == "reference_fit"]
    provenance = [row for row in rows if row["data"].get("kind") == "provenance"]
    assert len(provenance) == 1 and provenance[0]["status"] == "warn"
    assert provenance[0]["data"]["questions"] == [question]
    assert provenance[0]["data"]["no_edge"][0]["feature"] == "flat"
    assert not [row for row in rows if row["data"].get("kind") == "no_edge"]
