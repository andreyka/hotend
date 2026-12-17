"""Run inside the Harbor case. /work contains inputs and the eventual answer only."""

import json
import math
import re
import subprocess
import sys
from pathlib import Path

from artifacts import CONTRACT, export


def contract(instruction):
    """Select a writer by the public file protocol, never the case identity."""
    line = next(s for s in instruction.splitlines() if s.startswith("Your answer is "))
    for marker, kind in (
        ("submit_assembly", "assembly"),
        ("graph dict", "ecad"),
        ("solid", "part"),
    ):
        if marker in line:
            return kind
    raise ValueError("Unrecognized answer contract")


def image_paths(work, instruction):
    line = re.search(r"^The input images: (.+)\.$", instruction, re.MULTILINE)
    if not line:
        raise ValueError("Missing input list")
    names = line[1].split(", ") if line[1] != "none" else []
    paths = []
    for name in names:
        path = work / name
        if (
            path.is_symlink()
            or not path.resolve().is_relative_to(work.resolve())
            or not path.is_file()
            or path.suffix.lower() != ".png"
        ):
            raise ValueError("Invalid image path")
        paths.append(path)
    return paths


def pictures(paths, dest):
    """Keep every supplied view in order within Hotend's four-picture limit."""
    if len(paths) <= 4:
        return paths
    from PIL import Image

    sheets = []
    for i in range(4):
        group = paths[i * len(paths) // 4 : (i + 1) * len(paths) // 4]
        cols = math.ceil(math.sqrt(len(group)))
        rows = math.ceil(len(group) / cols)
        side = 3200 // max(cols, rows)
        sheet = Image.new("RGB", (cols * side, rows * side), "white")
        for j, path in enumerate(group):
            with Image.open(path) as img:
                img.thumbnail((side, side))
                x = j % cols * side + (side - img.width) // 2
                y = j // cols * side + (side - img.height) // 2
                sheet.paste(img.convert("RGB"), (x, y))
        output = (
            dest / f"views-{1 + i * len(paths) // 4}-{(i + 1) * len(paths) // 4}.png"
        )
        sheet.save(output)
        sheets.append(output)
    return sheets


def measurements(work):
    from build123d import import_step

    for path in sorted(work.rglob("*")):
        if (
            not path.is_file()
            or path.is_symlink()
            or not path.resolve().is_relative_to(work)
        ):
            continue
        suffix = path.suffix.lower()
        name = path.relative_to(work).as_posix()
        if suffix in {".txt", ".md", ".csv", ".json"}:
            yield name + "\n" + path.read_text()
        elif suffix in {".step", ".stp"}:
            shape = import_step(path)
            box = shape.bounding_box()
            numbers = [*box.min, *box.max, shape.volume]
            yield f"{name} XYZ min, max, volume (mm, mm³): " + ", ".join(
                f"{v:.7g}" for v in numbers
            )


def prepare(work, dest, instruction):
    kind = contract(instruction)
    paths = image_paths(work, instruction)
    images = pictures(paths, dest)
    notes = [
        "Hotend submission interface",
        (
            "Use your normal design tools. The host creates answer.py for you. "
            "The attached images follow the listed order, left to right then top to bottom "
            "within grouped sheets. Files available to you are represented below."
        ),
        CONTRACT[kind],
        *measurements(work),
    ]
    prompt = instruction + "\n\n" + "\n".join(notes)
    if len(prompt.encode()) > 32768:
        raise ValueError("Staged text exceeds the Hotend message limit")
    return kind, prompt, images, len(paths)


def submission_text(record):
    """Old results carry the displayed transcript and no revision binding."""
    if "answer_version" not in record or record["answer_version"] != record["version"]:
        return ""
    text = record["text"]
    return text if isinstance(text, str) else ""


def main():
    work = Path("/work")
    case = Path.cwd()
    params = json.loads(Path("trial.json").read_text())
    kind, prompt, images, count = prepare(work, case, params.pop("instruction"))
    Path("request.json").write_text(
        json.dumps(dict(params, prompt=prompt, images=list(map(str, images))))
    )
    subprocess.run(["/opt/hotend/benchcad"], check=True)
    record = json.loads(Path("result.json").read_text())
    step = None
    if record["version"] is not None:
        step = (
            case
            / "data/projects"
            / record["project"]
            / "versions"
            / str(record["version"])
            / "model.step"
        )
    submitted = export(work, kind, step, submission_text(record))
    review = (record["review"] or {}).get("summary", {})
    usage = record["usage"] or {}
    metadata = {
        "kind": kind,
        "seed_images": count,
        "attachments": record["attachments"],
        "submitted": submitted,
        "version": record["version"],
        "review_calls": review.get("reviews", 0),
        "fixes": review.get("fixes", 0),
        "review_end": review.get("end"),
        "tool_calls": usage.get("tool_calls", 0),
        "input_tokens": usage.get("input_tokens", 0) + review.get("input_tokens", 0),
        "output_tokens": usage.get("output_tokens", 0) + review.get("output_tokens", 0),
    }
    Path("accounting.json").write_text(json.dumps(metadata))
    if not record["events"] or record["events"][-1].get("stop_reason") not in (
        "done",
        "budget",
    ):
        sys.exit("Hotend message failed. Inspect the private case record.")


if __name__ == "__main__":
    main()
