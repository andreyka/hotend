"""Read only the public inputs of a CADGenBench fixture, before launching Hotend.

Source: https://huggingface.co/datasets/HuggingAI4Engineering/cadgenbench-data
Hugging AI4Engineering / CADGenBench (ODC-BY). The model sees the public brief,
images and measurements, without fixture IDs, local paths or evaluator output.
"""

import math
import re
from collections import Counter
from pathlib import Path

import yaml

VIEWS = ("iso", "front", "top", "right")
PROMPT_BYTES = 32 * 1024  # hotend_core::MAX_MESSAGE_BYTES
SUBMIT = (
    "Use your normal Hotend tools to build and verify the requested solid in "
    "millimetres. Save the result as the active model. The host submits your "
    "final saved STEP file automatically. Code in chat cannot be submitted."
)


def _file(root, name):
    path = root / name
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"Expected a regular, nonempty public input: {name}")
    return path


def describe(fixture: Path) -> tuple[str, str, list[Path]]:
    """Return task type, complete user brief and ordered public image paths."""
    if fixture.is_symlink() or not fixture.is_dir():
        raise ValueError("Expected a fixture directory")
    root = fixture.resolve()
    data = yaml.safe_load(_file(root, "description.yaml").read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise TypeError("Missing task description")
    brief = data.get("description")
    if not isinstance(brief, str) or not brief.strip():
        raise ValueError("Empty task description")
    brief = brief.strip()
    files = data.get("input_files")
    mode = data.get("input_type")
    # In the published snapshot the generation records omit task_type.
    kind = {"text+image": "generation", "text+step": "editing"}.get(mode)
    if not kind or data.get("task_type", kind) != kind:
        raise ValueError("Unexpected or inconsistent task type")
    if kind == "generation":
        if (
            not isinstance(files, list)
            or not 1 <= len(files) <= 4
            or not all(
                isinstance(f, str) and re.fullmatch(r"input(?:[1-9]\d*)?\.png", f)
                for f in files
            )
            or len(set(files)) != len(files)
        ):
            raise ValueError("Expected one to four distinct public drawings")
        images = [_file(root, f) for f in files]
    else:
        if files != ["input.step"]:
            raise ValueError("Expected the starting STEP")
        _file(root, "input.step")
        edit = _file(root, "edit_description.txt").read_text(encoding="utf-8").strip()
        if not edit:
            raise ValueError("Empty edit request")
        if edit.split() != brief.split():
            brief += "\n\nRequested change\n" + edit
        renders = root / "renders"
        if renders.is_symlink() or not renders.is_dir():
            raise ValueError("Missing public renders directory")
        images = [_file(renders, f"{view}.png") for view in VIEWS]
    return kind, brief, images


def _number(value):
    if not math.isfinite(value):
        raise ValueError("Non-finite STEP measurement")
    return f"{round(value, 5) + 0.0:.10g}"


def _xyz(point):
    return ",".join(map(_number, point))


def _face(face, kind):
    """Summarize the original B-rep without inferring design intent or edits."""
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.TopAbs import TopAbs_REVERSED

    if kind == "CYLINDER":
        surface = BRepAdaptor_Surface(face.wrapped)
        cylinder = surface.Cylinder()
        origin = cylinder.Location().Coord()
        axis = cylinder.Axis().Direction().Coord()
        inward = (
            face.wrapped.Orientation() == TopAbs_REVERSED
        ) == cylinder.Position().Direct()

        def at(v):
            return _xyz(o + v * d for o, d in zip(origin, axis, strict=True))

        span = math.degrees(surface.LastUParameter() - surface.FirstUParameter())
        return " ".join(
            (
                "inner" if inward else "outer",
                _number(2 * cylinder.Radius()),
                at(surface.FirstVParameter()),
                at(surface.LastVParameter()),
                _number(span),
            )
        )
    box = face.bounding_box()
    label = _xyz(face.normal_at()) if kind == "PLANE" else kind.lower()
    return f"{label} {_xyz(box.min)} {_xyz(box.max)}"


def _measurements(step, budget):
    from build123d import import_step

    shape = import_step(step)
    solids = shape.solids()
    if not solids or shape.volume <= 0:
        raise ValueError("The starting STEP does not describe a solid")
    bounds = shape.bounding_box()
    faces = [(face.geom_type.name, face) for face in shape.faces()]
    counts = Counter(kind for kind, _ in faces)
    lines = [
        "Starting STEP measurements in its original XYZ frame, mm",
        f"Bounds min {_xyz(bounds.min)} max {_xyz(bounds.max)} size {_xyz(bounds.size)}",
        f"Solids {len(solids)} volume {_number(shape.volume)} mm^3",
        "Face counts "
        + ", ".join(f"{kind.lower()} {n}" for kind, n in sorted(counts.items())),
        "Faces in decreasing area. All rows begin with area in mm^2.",
        "Planar rows give outward normal, XYZ min and max.",
        (
            "Cylindrical rows give inner/outer, diameter, axis endpoints and angular span in degrees. "
            "Partial surfaces may be fillets or slots."
        ),
        "Other rows give surface type, XYZ min and max.",
    ]
    # For intricate solids retain the largest surfaces and flag omitted detail.
    # Never cut the user's brief or emit a partial row.
    remaining = budget - len("\n".join(lines).encode()) - 64
    if remaining < 0:
        raise ValueError("No room for STEP measurements")
    ranked = sorted(((f.area, k, f) for k, f in faces), key=lambda t: -t[0])
    for index, (area, kind, face) in enumerate(ranked):
        row = f"{_number(area)} {_face(face, kind)}"
        remaining -= len(row.encode()) + 1
        if remaining < 0:
            lines.append(f"Smaller faces omitted: {len(ranked) - index}")
            break
        lines.append(row)
    return "\n".join(lines), all(s.is_valid for s in solids)


def packet(fixture: Path) -> dict:
    """Build JSON-compatible input with at most four ordered image paths."""
    kind, brief, images = describe(fixture)
    prompt = brief + "\n\n" + SUBMIT
    valid_source = False
    if kind == "editing":
        prompt += (
            "\nPreserve all unrequested geometry and the starting coordinate frame. "
            "The starting solid is represented by measurements and the attached "
            "isometric, front, top and right views, in that order.\n\n"
        )
        measurements, valid_source = _measurements(
            fixture / "input.step", PROMPT_BYTES - len(prompt.encode())
        )
        prompt += measurements
    if len(prompt.encode()) > PROMPT_BYTES:
        raise ValueError("Brief exceeds Hotend's input limit")
    return {
        "task_type": kind,
        "prompt": prompt,
        "images": list(map(str, images)),
        "valid_source": valid_source,
    }
