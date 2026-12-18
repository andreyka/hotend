"""Summarize Bambu output and Hotend acceptance separately, keeping all failures."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import subprocess
from zipfile import ZipFile

from paired import ARMS, SOURCE_MANIFEST


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def load(path):
    return json.loads(path.read_text())


def measure(directory, driver):
    verdict = load(directory / "measured.json")
    status = verdict["status"]
    row = {
        "verdict": status,
        "reason": verdict.get("code") or verdict.get("reason"),
        "generated": False,
    }
    if status == "blocked":
        return row
    request = load(directory / "request.json")
    params = load(directory / "profiles/flatten-report.json")["items"]
    row["profiles"] = {item["role"]: item["name"] for item in params}
    if request["arm"] != "planned":
        keys = [k["key"] for i in params for k in i["applied"]]
        if keys != ["curr_bed_type"]:
            raise ValueError("Control has non-stock settings")
    else:
        row["plan_sha256"] = verdict["plan"]["sha256"]
        row["support_requested"] = verdict["plan"]["settings"]["fields"][
            "supports.enabled"
        ]
    output = directory / "output"
    result = load(output / "result.json")
    row["slicer_return_code"] = result["return_code"]
    if result["return_code"] != 0:
        if status != "refused":
            raise ValueError("Unexpected result")
        return row
    [plate] = result["sliced_plates"]
    [filament] = plate["filaments"]
    archive = output / "plate_1.gcode.3mf"
    sha = digest(archive)
    if status == "sliced":
        if sha != verdict["slice"]["sha256"]:
            raise ValueError("slice hash differs")
        spatial = verdict["spatial"]
        moves = verdict["support_moves"]
        layers = verdict["slice"]["layers"]
        paths = verdict["slice"].get("toolpath") or {}
        if "support_filament_mm" in paths:
            row["support_filament_mm"] = paths["support_filament_mm"]
        row["advisories"] = [
            w["code"]
            for w in verdict["slice"]["warnings"]
            if w["code"].startswith("toolpath_") or w["code"] == "printed_outside_parts"
        ]
    else:
        # Inspect rejected outputs only for aggregate measurements, never handoff.
        with ZipFile(archive) as z:
            entry = z.getinfo("Metadata/plate_1.gcode")
            if entry.file_size > 1 << 30:
                raise ValueError("over scan limit")
            probe = json.loads(
                subprocess.check_output(
                    [driver, "--proof"], input=z.read(entry), timeout=300
                )
            )
        if probe["incomplete"] or not probe["part_moves"]:
            raise ValueError("unassessed G-code")
        spatial = probe["spatial"]
        moves = probe["support_moves"]
        layers = probe["layers"]
    if not (
        layers > 0 and plate["total_predication"] > 0 and filament["total_used_g"] > 0
    ):
        raise ValueError("incomplete slice")
    row.update(
        generated=True,
        sha256=sha,
        layers=layers,
        time_s=plate["total_predication"],
        grams=filament["total_used_g"],
        support_moves=moves,
    )
    if spatial is not None:
        for key in (
            "first_layer_contact_mm2",
            "unsupported_islands",
            "first_unsupported_layer",
            "islands_without_brim",
            "model_size_mm",
        ):
            row[key] = spatial[key]
        # Auto-arrange can spin the original STL. Comparing its rotated bounds
        # with the source axes would mislabel an in-plane turn as a size error.
        if request["arm"] != "stock" and spatial["model_size_mm"] is not None:
            row["size_error_mm"] = [
                round(abs(high - low - size), 4)
                for low, high, size in zip(
                    request["min"],
                    request["max"],
                    spatial["model_size_mm"],
                    strict=True,
                )
            ]
    return row


def rows_for(corpus, root, driver):
    manifest = corpus / "source-models.csv"
    if digest(manifest) != SOURCE_MANIFEST:
        raise ValueError("Unexpected manifest")
    with manifest.open(encoding="utf-8-sig") as f:
        rows = list(csv.DictReader(f))
    output = []
    for source in rows:
        model = source["model_id"]
        folder = root / model
        if digest(folder / "stock/model.stl") != source["sha256"]:
            raise ValueError("Source mismatch")
        pose = load(folder / "orientation.json")
        if pose["fits"] and digest(folder / "pose/plate.3mf") != digest(
            folder / "planned/plate.3mf"
        ):
            raise ValueError("Different plates for pose and planned")
        arms = {arm: measure(folder / arm, driver) for arm in ARMS}
        for arm, row in arms.items():
            if "profiles" in row and row["profiles"] != arms["stock"]["profiles"]:
                raise ValueError(f"{model} {arm} uses a different base profile")
        trial = {}
        if (folder / "selection.json").exists():
            selection = load(folder / "selection.json")
            name = selection.get("trial", "original")
            if name not in {"original", "candidate"} or selection["chosen"] not in {
                "planned",
                name,
            }:
                raise ValueError("Unknown selection")
            alt = measure(folder / name, driver)
            if "profiles" in alt and alt["profiles"] != arms["stock"]["profiles"]:
                raise ValueError("Trial uses a different base profile")
            if name == "original" and digest(folder / "original/plate.3mf") != digest(
                folder / "centered/plate.3mf"
            ):
                raise ValueError("Original candidate does not match fixed control")
            if arms["planned"]["verdict"] != "sliced" or (
                selection["chosen"] == name and alt["verdict"] != "sliced"
            ):
                raise ValueError("Selection requires a verified slice")
            trial = {"selection": selection, name: alt}
        output.append(
            dict(
                model=model,
                stratum=source["corpus_stratum"],
                source_sha256=source["sha256"],
                up=pose["up"],
                yaw=pose["yaw"],
                reader_notes=pose["reader_notes"],
                arms=arms,
                **trial,
            )
        )
    return output


def aggregate(rows):
    common = [row for row in rows if all(row["arms"][a]["generated"] for a in ARMS)]
    out = {"common": len(common), "inputs": len(rows)}
    for arm in ARMS:
        all_rows = [r["arms"][arm] for r in rows]
        paired = [r["arms"][arm] for r in common]
        flags = [x.get("unsupported_islands") for x in paired]
        sizes = [x["size_error_mm"] for x in paired if x.get("size_error_mm")]
        out[arm] = dict(
            generated=sum(x["generated"] for x in all_rows),
            accepted=sum(x["verdict"] == "sliced" for x in all_rows),
            hours=round(sum(x["time_s"] for x in paired) / 3600, 3),
            grams=round(sum(x["grams"] for x in paired), 2),
            with_support=sum(x["support_moves"] > 0 for x in paired),
            unsupported_assessed=sum(i is not None for i in flags),
            unsupported_flagged=sum(i is not None and i > 0 for i in flags),
            unsupported_total=sum(i for i in flags if i is not None),
            dimensions_assessed=len(sizes),
            size_flags=sum(max(x, y) > 0.4 or z > 0.2 for x, y, z in sizes)
            if sizes
            else None,
        )
        if any("support_filament_mm" in x for x in paired):
            lengths = [x.get("support_filament_mm") for x in paired]
            out[arm]["support_filament_mm"] = (
                round(sum(lengths), 5) if None not in lengths else None
            )
    if any("selection" in r for r in rows):
        # Keep the initial single-pose results intact so improvements can be attributed.
        selected = []
        for r in rows:
            arms = dict(r["arms"])
            choice = r.get("selection", {}).get("chosen", "planned")
            if choice != "planned":
                arms["planned"] = r[choice]
            selected.append(dict(arms=arms))
        out["selected"] = aggregate(selected)["planned"]
        out["compared"] = sum("selection" in r for r in rows)
        out["reverted_to_original"] = sum(
            r.get("selection", {}).get("chosen") == "original" for r in rows
        )
        if any("trial" in r.get("selection", {}) for r in rows):
            out["selected_candidate"] = sum(
                r.get("selection", {}).get("chosen") == "candidate" for r in rows
            )
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ["corpus", "root", "driver", "out"]:
        p.add_argument(name, type=Path)
    args = p.parse_args()
    rows = rows_for(args.corpus, args.root, args.driver.resolve(strict=True))
    report = aggregate(rows)
    print(json.dumps(report, indent=2))
    args.out.write_text(
        json.dumps(
            dict(
                corpus="OpenGCode MultiSlicer v1.0.0",
                bambu_studio="02.09.01.70",
                summary=report,
                rows=rows,
            ),
            indent=2,
            allow_nan=False,
        )
        + "\n"
    )


if __name__ == "__main__":
    main()
