"""Static feature discovery and conflict-checked, atomic edits of a source snapshot."""

import hashlib
from pathlib import Path

import pytest
from conftest import MODELS, prepare_job, run_worker

from hotend_engine.errors import ModelError
from hotend_engine.features import edit_features
from hotend_engine.model import MAX_SOURCE_BYTES
from hotend_engine.request import FeatureEdit, parse_request

# A non-ASCII prefix in the same line as a target, another earlier in the file,
# comments, a shared helper, defaults and an otherwise valid model that must NOT run.
SOURCE = '''"""Private note about a µm-sized 🎨 decoration."""
raise RuntimeError("the feature worker ran code")
PARAMS = {"radius": {"default": 7, "label": "Rädius", "provenance": "style"}, "lid": {"default": 2, "provenance": "guessed"}}
CONTRACT = {"name": "Boîte", "parts": ["shell"], "requirements": [
    {"kind": "dimension", "id": "rim", "part": "shell", "axis": "z", "name": "Rim",
     "params": ["lid"], "value": 2, "provenance": "guessed"}]}
def _rim(p, ctx):
    """Private dimensions."""
    return p["lid"] * 3  # leave this note
def make_lid(p, ctx, /, *, title: str = "private-default"):
    return p.radius + _rim(p, ctx) + round(1.0) + p.get("lid", 0)
def build(p, ctx):
    return {"shell": make_lid(p, ctx)}
'''
RIM = '''def _rim(p, ctx):
    """Private dimensions."""
    return p["lid"] * 3'''
NEW_RIM = "def _rim(p, ctx):\n    return p.lid * 5"


def snapshot(tmp_path, source=SOURCE):
    path = tmp_path / "model.py"
    path.write_bytes(source.encode())
    return path


def items(report):
    return {(item["kind"], item["name"]): item for item in report["items"]}


def edit(item, value):
    return FeatureEdit(kind=item["kind"], name=item["name"], sha256=item["sha256"], value=value)


def test_inspection_discloses_only_identifiers_and_source_coordinates(tmp_path):
    job = prepare_job(tmp_path / "job", {"op": "features", "edits": []})
    raw = snapshot(job, SOURCE.replace("\n", "\r\n")).read_bytes()
    run = run_worker(job)
    assert run.returncode == 0 and run.result["status"] == "ok", run.result
    report = run.result["features"]
    assert report["source_sha256"] == hashlib.sha256(raw).hexdigest()
    assert report["code"] is None and "private" not in str(report).lower()
    index = items(report)
    assert set(index) == {("parameter", "radius"), ("parameter", "lid"), ("requirement", "rim"),
                          ("function", "_rim"), ("function", "make_lid")}
    for item in index.values():
        start, end = item["start"], item["end"]
        assert item["sha256"] == hashlib.sha256(raw[start:end]).hexdigest()
        assert raw[start:end].startswith(b"def " if item["kind"] == "function" else b"{")
    fn = index["function", "make_lid"]
    assert fn["signature"] == "make_lid(p, ctx, /, *, title)"
    assert fn["dependencies"] == ["_rim", "p.lid", "p.radius"]
    assert report["partial"] is False
    assert fn["parts"] == ["shell"]
    assert index["function", "_rim"]["parts"] == []  # reached through make_lid
    assert index["requirement", "rim"]["parts"] == ["shell"]
    assert index["function", "_rim"]["dependencies"] == ["p.lid"]
    assert index["requirement", "rim"]["dependencies"] == ["p.lid"]
    assert index["parameter", "lid"]["signature"] == ""
    assert run.files() == {"model.py", "request.json", "result.json"}


def test_assignment_flow_keeps_independent_halves_separate(tmp_path):
    source = SOURCE.split("CONTRACT =")[0] + """
def body(p):
    return Box(1, 2, 3)
def cap(p):
    return Box(1, 2, 1)
def build(p, ctx):
    a, b = body(p), cap(p)
    width: float = p["radius"] + 0.2
    b += Cylinder(width, p.get("lid"))
    cover = b
    b = a
    return {"box": b, "lid": cover}
"""
    report = edit_features(snapshot(tmp_path, source), ())
    assert report["partial"] is False
    index = items(report)
    assert index["function", "body"]["parts"] == ["box"]
    assert index["function", "cap"]["parts"] == ["lid"]
    assert index["parameter", "radius"]["parts"] == ["lid"]
    assert index["parameter", "lid"]["parts"] == ["lid"]


@pytest.mark.parametrize("body", [
    'return {ctx.name: make_lid(p, ctx)}',
    'return {"shell": make_lid(p, ctx), **ctx.extra}',
    'return {"shell": make_lid(p, ctx), "shell": p.radius}',
    'return {"not a part": p.radius}',
    'if p.radius: return {"shell": p.radius}\n    return {"shell": p.lid}',
    'out = {}\n    out["shell"] = make_lid(p, ctx)\n    return out',
    'return make_lid(p, ctx)',
])
def test_unknown_part_mapping_never_invents_an_output(tmp_path, body):
    source = SOURCE.split("def build(")[0] + "def build(p, ctx):\n    " + body
    report = edit_features(snapshot(tmp_path, source), ())
    assert report["partial"] is True
    assert all(not i["parts"] for i in report["items"] if i["kind"] != "requirement")


@pytest.mark.parametrize("expr", [
    'getattr(p, ctx.key)', 'p[ctx.key]', 'p.get(ctx.key)', 'ctx.select(p)',
    'globals()[ctx.alias](p, ctx)', 'ctx.select(make_lid)', 'alias(p)',
])
def test_dynamic_parameter_or_helper_marks_map_partial(tmp_path, expr):
    source = SOURCE.replace('def build(p, ctx):', 'def alias(q): return q.radius\ndef build(p, ctx):')
    source = source.replace('return {"shell": make_lid(p, ctx)}', 'return {"shell": ' + expr + '}')
    report = edit_features(snapshot(tmp_path, source), ())
    assert report["partial"] is True
    assert "ctx.key" not in str(report)


def test_atomic_edit_preserves_every_byte_outside_the_selected_nodes(tmp_path):
    folder = prepare_job(tmp_path / "job", None)
    path = snapshot(folder, SOURCE.replace("\n", "\r\n"))
    before = path.read_bytes()
    index = items(edit_features(path, ()))
    changes = [
        edit(index["function", "_rim"], NEW_RIM),
        edit(index["parameter", "lid"], {"default": 3, "provenance": "guessed", "label": "L'école"}),
        edit(index["requirement", "rim"], {"kind": "dimension", "id": "rim", "part": "shell",
             "axis": "z", "name": "Rim", "params": ["lid"], "value": 3, "provenance": "guessed"}),
    ]
    (folder / "request.json").write_text(parse_request(
        {"op": "features", "edits": changes}).model_dump_json())
    job = run_worker(folder)
    assert job.returncode == 0 and job.result["status"] == "ok", job.result
    report = job.result["features"]
    assert items(report) == index and report["source_sha256"] == hashlib.sha256(before).hexdigest()
    expected = before
    for change in changes:  # replace by exact old text, independent of patch offsets
        item = index[change.kind, change.name]
        old = before[item["start"]:item["end"]]
        new = change.value if change.kind == "function" else repr(change.value)
        expected = expected.replace(old, new.encode())
    assert report["code"].encode() == expected
    assert path.read_bytes() == before


def test_undo_recovers_selected_nodes_only_including_original_formatting(tmp_path):
    path = snapshot(tmp_path)
    previous = SOURCE.replace(RIM, NEW_RIM).replace('"default": 2', '"default": 3')
    previous = previous.replace('"value": 2', '"value": 3').replace(" * 5", " * 6")
    (tmp_path / "restore.py").write_bytes(previous.replace("p.radius", "888").encode())
    index = items(edit_features(path, ()))
    undo = tuple(edit(index[key], None) for key in (
        ("function", "_rim"), ("requirement", "rim"), ("parameter", "lid")))
    assert edit_features(path, undo)["code"] == previous
    assert path.read_text() == SOURCE


@pytest.mark.parametrize("replacement", [
    NEW_RIM + "\nOTHER = 1",
    NEW_RIM + "\ndef build(p, ctx): return {}",
    "def new_name(p, ctx): pass",
    "def _rim(p): pass",
    "def _rim(p, context): pass",
    "def _rim(p, ctx=None): pass",
    "def _rim(p, ctx) -> int: pass",
    "def _rim(p: str, ctx): pass",
    "def _rim(p, ctx): global build",
    "def _rim(p, ctx): return (",
    "@patch\ndef _rim(p, ctx): pass",
    "async def _rim(p, ctx): pass",
    "def _rim(p, ctx):\n  # missing body",
    {"code": NEW_RIM},
    None,
])
def test_cannot_inject_a_sibling_or_change_an_interface(tmp_path, replacement):
    path = snapshot(tmp_path)
    index = items(edit_features(path, ()))
    with pytest.raises(ModelError):
        edit_features(path, (edit(index["function", "_rim"], replacement),))
    assert path.read_text() == SOURCE


@pytest.mark.parametrize("value", [
    {"default": 5, "max": 1, "provenance": "style"},
    {"default": 1, "provenance": "web"},
    {"default": 1, "provenance": "forged"},
    {"default": 1, "provenance": "style", "bogus": 0},
    "{'default': 1, 'provenance':'style'}",
])
def test_one_invalid_edit_rejects_the_entire_batch(tmp_path, value):
    path = snapshot(tmp_path)
    index = items(edit_features(path, ()))
    changes = (edit(index["function", "_rim"], NEW_RIM), edit(index["parameter", "lid"], value))
    with pytest.raises(ModelError):
        edit_features(path, changes)
    assert path.read_text() == SOURCE


def test_no_partial_results_or_private_traceback_on_conflict(tmp_path):
    job = prepare_job(tmp_path / "job", None)
    path = snapshot(job)
    index = items(edit_features(path, ()))
    stale = edit(index["function", "_rim"], NEW_RIM).model_copy(update={"sha256": "0" * 64})
    (job / "request.json").write_text(parse_request(
        {"op": "features", "edits": [stale]}).model_dump_json())
    run = run_worker(job)
    assert run.returncode == 0 and run.result["status"] == "model_error"
    assert "features" not in run.result and "private" not in str(run.result).lower()
    assert run.result["error"]["type"] == "FeatureError"


@pytest.mark.parametrize("source", [
    SOURCE + "\ndef _rim(p, ctx): pass",
    SOURCE + "\nif flag:\n    _rim = another",
    SOURCE + "\nimport package as _rim",
    SOURCE + "\ndel _rim",
    SOURCE + "\nfrom elsewhere import *",
    SOURCE.replace('"default": 2', '"default": 2, "default": 5'),
    SOURCE.replace('"params": ["lid"]', '"params": [], "params": ["lid"]'),
])
def test_duplicate_or_shadowed_names_never_select_an_arbitrary_node(tmp_path, source):
    with pytest.raises(ModelError):
        edit_features(snapshot(tmp_path, source), ())


def test_unsupported_helpers_and_legacy_models_keep_the_whole_script_path(tmp_path):
    path = snapshot(tmp_path, '''PARAMS = {}
@wrap
def optional(p): pass
def build(p, ctx):
    def nested(p): pass
    return nested(p)
''')
    assert edit_features(path, ())["items"] == []


def test_changed_key_or_kind_and_incompatible_restores_fail(tmp_path):
    path = snapshot(tmp_path)
    index = items(edit_features(path, ()))
    fn = edit(index["function", "_rim"], NEW_RIM)
    req = index["requirement", "rim"]
    (tmp_path / "restore.py").write_text(SOURCE.replace(RIM, "def _rim(p): return 12"))
    for changes in [(fn, fn), (fn.model_copy(update={"name": "build"}),),
                    (edit(index["function", "_rim"], None),),
                    (edit(req, {"kind": "dimension", "id": "new"}),),
                    (edit(req, {"kind": "wall_min", "id": "rim"}),)]:
        with pytest.raises(ModelError):
            edit_features(path, changes)


def test_protocol_and_source_limits(tmp_path):
    path = snapshot(tmp_path)
    item = items(edit_features(path, ()))["function", "_rim"]
    change = edit(item, NEW_RIM)
    for request in [{"edits": [change] * 9}, {"model_path": "other.py"},
                    {"edits": [change.model_copy(update={"name": "bad.name"}).model_dump()]}]:
        with pytest.raises(ValueError):
            parse_request({"op": "features", **request})
    with pytest.raises(ModelError):
        edit_features(path, (edit(item, NEW_RIM + " + " + "v" * MAX_SOURCE_BYTES),))
    with pytest.raises(ModelError):
        edit_features(snapshot(tmp_path, SOURCE + "".join(
            f"\ndef helper_{n}(): pass" for n in range(193))), ())


@pytest.mark.parametrize("scenario", ["sample-phone-case", "dumpling-steamer"])
def test_real_existing_scripts_can_be_indexed_without_importing_their_dependencies(scenario):
    model = Path(MODELS, "scenarios", scenario, "model.py")
    report = edit_features(model, ())
    assert {"function", "parameter", "requirement"} <= {item["kind"] for item in report["items"]}
