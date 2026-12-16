"""Package a single reviewed Hotend result for BenchCAD's answer.py contract.

Only fixed Python source goes into the verifier. The model supplies data, never
code. No case metadata, reference files, scoring, repair, or version selection.
"""

import copy
import io
import json
import math
import re
import shutil
import tempfile
from pathlib import Path

CONTRACT = {
    "part": (
        "Use Hotend's normal modeling tools. Save the requested part as the active "
        "model in the requested coordinates. The host packages its STEP as the answer."
    ),
    "assembly": (
        "Use supplied STEP parts unchanged. For new types save one named solid per "
        "type in the active Hotend model. End with one JSON code block containing "
        "'instances', a list of objects with part_id, optional instance_id and transform "
        "(a rigid row-major 4 by 4 matrix in mm from the supplied or saved part's frame "
        "to the assembly frame). Optional 'parts' maps new part IDs to saved solid names "
        "when different. The host packages these solids and placements as the answer."
    ),
    "ecad": (
        "End with the requested circuit graph as one JSON code block containing "
        "components, nets and incidences. The host packages it unchanged as the answer."
    ),
}

# The verifier restores its own tools.py, removes top-level submission artifacts
# and appends tools.finish(globals()). Generated programs run relative to its copy.
_PROGRAM = {
    "part": """\
import cadquery as cq
result = cq.importers.importStep("_hotend_output/model.step")
""",
    "assembly": """\
import json
from pathlib import Path
import tools

folder = Path("_hotend_output")
instances = json.loads((folder / "instances.json").read_text())
for pid in sorted({row["part_id"] for row in instances}):
    generated = folder / (pid + ".step")
    if generated.is_file():
        tools.export_part(generated, pid)
    else:
        tools.use_part(pid)
tools.submit_assembly(instances)
""",
    "ecad": """\
import json
from pathlib import Path
result = json.loads(Path("_hotend_output/graph.json").read_text())
""",
}


def _object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def _parse(text):
    if not isinstance(text, str):
        raise TypeError("missing answer")
    # Only the final block can be a submission. Never search earlier candidates.
    text = text.strip()
    if not text.startswith(("{", "[")):
        fences = list(re.finditer(r"(?m)^ *(```|~~~)([^\n]*)$", text))
        if len(fences) < 2 or len(fences) % 2:
            raise ValueError("missing JSON block")
        start, end = fences[-2:]
        if (
            start[1] != end[1]
            or start[2].strip().lower() not in ("", "json")
            or end[2].strip()
            or end.end() != len(text)
        ):
            raise ValueError("missing final JSON block")
        text = text[start.end() : end.start()]
    return json.loads(text, object_pairs_hook=_object)


def _write_json(path, payload):
    path.write_text(json.dumps(payload, allow_nan=False) + "\n", encoding="utf-8")


def _graph(graph):
    if not isinstance(graph, dict) or not all(
        isinstance(graph.get(k), list) for k in ("components", "nets", "incidences")
    ):
        raise ValueError("missing circuit graph")
    terminals = set()
    nets = set()
    components = set()
    for item in graph["components"]:
        if not isinstance(item, dict) or not item.get("id") or item["id"] in components:
            raise ValueError("invalid component")
        components.add(item["id"])
        if (
            not item.get("type")
            or not item.get("terminals")
            or not isinstance(item["terminals"], list)
        ):
            raise TypeError("missing terminals")
        for pin in item["terminals"]:
            if not isinstance(pin, str) or not pin or pin in terminals:
                raise ValueError("invalid terminal")
            terminals.add(pin)
    for item in graph["nets"]:
        if not isinstance(item, dict) or not item.get("id") or item["id"] in nets:
            raise ValueError("invalid net")
        nets.add(item["id"])
    assigned = {}
    for pair in graph["incidences"]:
        if not isinstance(pair, list) or len(pair) != 2:
            raise ValueError("invalid incidence")
        pin, net = pair
        if pin not in terminals or net not in nets or pin in assigned:
            raise ValueError("invalid connectivity")
        assigned[pin] = net
    return graph


def _rigid(matrix):
    if not isinstance(matrix, list) or len(matrix) != 4:
        return False
    for row in matrix:
        if (
            not isinstance(row, list)
            or len(row) != 4
            or any(type(v) not in (int, float) or not math.isfinite(v) for v in row)
        ):
            return False
    if [round(v, 6) for v in matrix[3]] != [0, 0, 0, 1]:
        return False
    import numpy as np

    rotation = np.array(matrix, dtype=float)[:3, :3]
    return bool(
        np.max(np.abs(rotation)) <= 1.001
        and np.max(np.abs(rotation @ rotation.T - np.eye(3))) <= 1e-3
        and abs(np.linalg.det(rotation) - 1) <= 1e-3
    )


def _model(path):
    from hotend_engine.readback import read_step

    if path is None or path.is_symlink() or not path.is_file():
        raise ValueError("no active STEP")
    return read_step(path)


def _assembly(work, out, step, payload):
    if isinstance(payload, list):
        payload = {"instances": payload}
    if not isinstance(payload, dict):
        raise TypeError("missing assembly")
    instances, names = payload.get("instances"), payload.get("parts", {})
    if not isinstance(instances, list) or not instances or not isinstance(names, dict):
        raise ValueError("invalid assembly")
    provided = work / "step_files"
    if provided.is_symlink():
        raise ValueError("unsafe input directory")
    parts = None
    seen = set()
    for row in instances:
        if not isinstance(row, dict) or not _rigid(row.get("transform")):
            raise ValueError("invalid placement")
        pid = row["part_id"]
        if not isinstance(pid, str) or not re.fullmatch(r"[a-z][a-z0-9_]{0,63}", pid):
            raise ValueError("invalid part id")
        if pid in seen:
            continue
        seen.add(pid)
        filename = pid + ".step"
        supplied = provided / filename
        if supplied.is_symlink():
            raise ValueError("linked supplied part")
        if supplied.is_file():
            continue
        if parts is None:
            parts = _model(step)
        shape = parts[names.get(pid, pid)]
        if len(parts) == 1:
            shutil.copyfile(step, out / filename)
        else:
            from build123d import export_step
            from hotend_engine.export import STEP_TIMESTAMP

            shape = copy.copy(shape)
            shape.parent = None
            stream = io.BytesIO()
            if not export_step(shape, stream, timestamp=STEP_TIMESTAMP):
                raise ValueError("could not export part")
            (out / filename).write_bytes(stream.getvalue())
    _write_json(out / "instances.json", instances)


def export(work: Path, kind: str, step: Path | None, text: str) -> bool:
    """Write one submission to a fresh work directory. Reject unusable outputs."""
    answer = work / "answer.py"
    output = work / "_hotend_output"
    if (
        kind not in _PROGRAM
        or answer.exists()
        or answer.is_symlink()
        or output.is_symlink()
        or output.exists()
    ):
        return False
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        staging = Path(tmp)
        data = staging / "data"
        data.mkdir()
        try:
            if kind == "part":
                _model(step)
                shutil.copyfile(step, data / "model.step")
            elif kind == "assembly":
                _assembly(work, data, step, _parse(text))
            else:
                _write_json(data / "graph.json", _graph(_parse(text)))
        except (
            KeyError,
            ValueError,
            TypeError,
            RecursionError,
            OverflowError,
            RuntimeError,
        ):
            return False
        (staging / "answer.py").write_text(_PROGRAM[kind], encoding="utf-8")
        data.rename(output)
        (staging / "answer.py").rename(answer)
    return True
