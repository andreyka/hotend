#!/usr/bin/env python3
"""Slices a small part with a finished payload archive and the real Bambu Studio.

Usage:   python3 scripts/installer/prove_payload.py <payload.tar.gz> --slicer <folder>
             [--counter-proof]

`--slicer` is Bambu Studio as fetch-slicer.sh unpacks it, the version first_start.py pins.

The archive is unpacked into a new temporary folder laid out as Setup lays out /opt:
`opt/hotend` from the archive and `opt/bambu-studio` as a link to the slicer. Everything is
started as Setup's `hotend` command starts it, through `libexec/run`, with an environment of
its own, a home folder and a data folder in the temporary folder. Then:

  1. `hotend doctor` must meet every hard requirement and find the pinned slicer usable;
  2. the test box (python/tests/models/box.py) is built;
  3. it is sliced for the X2D on the Textured PEI plate, with Generic PLA and with Generic
     TPU. Each slice must come from the real slicer, for that material and plate, and its
     file must be there with the SHA-256 the slice names. How long the whole `hotend slice`
     took on this computer is recorded beside the print time the slicer states.

With `--counter-proof` the helper programs are then removed from the copy one at a time:
doctor must fail and name the one that is missing, and a slice must fail without the
launcher or the profile reader.

On success `<payload.tar.gz>.proof` is written beside the archive. Its first line is the
archive's SHA-256, which hotend-setup.iss compares before it compiles a Setup. An older proof
is removed first, so a failed run leaves none.

What this does not prove is in LIMITS below and in every proof record.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
MODEL = REPO / "python" / "tests" / "models" / "box.py"
sys.path.insert(0, str(HERE))
from first_start import SLICER_VERSION
from helper_programs import helpers

PRINTER = "bambu-x2d"
PLATE = "textured-pei"
MATERIALS = ("pla-generic", "tpu-generic")
# A slice cannot work without these; the other helpers serve other parts of Hotend.
SLICING_NEEDS = ("hotend-sandbox", "hotend-profile-flatten")
TIMEOUT_S = 900
LIMITS = (
    (
        "This computer has more system packages than a fresh installation, so a package "
        "missing from packages.txt would not show here."
    ),
    "The payload was not at /opt/hotend, and nothing was installed by Setup.",
)


class Failed(Exception):
    """The payload does not do what an installed Hotend must do."""


def sha256(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def proof_path(archive: Path) -> Path:
    return archive.with_name(archive.name + ".proof")


class Installed:
    """The unpacked payload, used as an installed Hotend is."""

    def __init__(self, root: Path, archive: Path, slicer: Path) -> None:
        self.hotend = root / "opt" / "hotend"
        self.data = root / "data"
        self.home = root / "home"
        for folder in (self.hotend, self.home):
            folder.mkdir(parents=True)
        with tarfile.open(archive) as packed:
            packed.extractall(self.hotend, filter="tar")
        (root / "opt" / "bambu-studio").symlink_to(slicer)

    def run(self, *args: str) -> subprocess.CompletedProcess[str]:
        command = [
            str(self.hotend / "libexec" / "run"),
            "hotend",
            "--data-dir",
            str(self.data),
        ]
        return subprocess.run(
            [*command, *args],
            check=False,
            capture_output=True,
            text=True,
            timeout=TIMEOUT_S,
            stdin=subprocess.DEVNULL,
            cwd=self.home,
            env={"HOME": str(self.home), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"},
        )

    def must(self, *args: str) -> str:
        done = self.run(*args)
        if done.returncode != 0:
            said = (done.stdout + done.stderr).strip()[-2000:]
            raise Failed(
                f"`hotend {' '.join(args)}` ended with {done.returncode}:\n{said}"
            )
        return done.stdout

    def doctor(self) -> dict:
        return json.loads(self.run("doctor", "--json").stdout)


def check_doctor(report: dict) -> None:
    missing = [
        f"{row['label']}: {row['detail']}"
        for row in report["checks"]
        if row["required"] and row["status"] == "fail"
    ]
    if missing or report["ok"] is not True:
        raise Failed("doctor: " + ("; ".join(missing) or "not ok"))
    if not any(
        row["id"] == "helpers" and row["status"] == "ok" for row in report["checks"]
    ):
        raise Failed("doctor has no row for the helper programs")
    usable = [
        s for s in report["slicers"] if s["kind"] == "bambu-studio" and s["usable"]
    ]
    if not any(SLICER_VERSION in json.dumps(found) for found in usable):
        raise Failed(f"doctor does not find Bambu Studio {SLICER_VERSION} usable")


def check_slice(outcome: dict, material: str, took_s: float) -> str:
    """What the slice was, in one line; `Failed` if it is not the slice asked for."""
    summary, job = outcome["summary"], outcome["record"]["job"]
    slicer = summary["slicer"]
    if slicer["name"] != "Bambu Studio" or slicer["version"] != SLICER_VERSION:
        raise Failed(f"{material}: sliced by {slicer['name']} {slicer['version']}")
    asked = (PRINTER, material, PLATE)
    made = (job["printer_id"], job["material"]["id"], job["plate_type"])
    if made != asked:
        raise Failed(f"asked for {asked}, sliced {made}")
    file = Path(outcome["output_path"])
    if not file.is_file() or sha256(file) != summary["sha256"].lower():
        raise Failed(
            f"{material}: the sliced file is missing or is not the one recorded"
        )
    if summary["layers"] < 1 or summary["time_s"] <= 0:
        raise Failed(f"{material}: {summary['layers']} layers in {summary['time_s']} s")
    return (
        f"{material} on {PLATE}: {summary['layers']} layers, "
        f"print time {summary['time_s']:.0f} s, sliced in {took_s:.1f} s, "
        f"{slicer['name']} {slicer['version']}, file {summary['sha256'].lower()}"
    )


def choose(hotend: Installed, material: str) -> None:
    hotend.must(
        "settings",
        "set",
        "--printer",
        PRINTER,
        "--material",
        material,
        "--plate-type",
        PLATE,
    )


def prove(hotend: Installed) -> list[str]:
    check_doctor(hotend.doctor())
    lines = ["doctor: every hard requirement met"]
    hotend.must("build", str(MODEL))
    for material in MATERIALS:
        choose(hotend, material)
        started = time.monotonic()
        said = hotend.must("slice", "--json")
        took_s = time.monotonic() - started
        lines.append(check_slice(json.loads(said), material, took_s))
    return lines


def counter_prove(hotend: Installed) -> list[str]:
    lines = []
    for program, _ in helpers():
        place = hotend.hotend / "bin" / program
        aside = place.with_name(program + ".aside")
        place.rename(aside)
        try:
            report = hotend.doctor()
            row = next(row for row in report["checks"] if row["id"] == "helpers")
            if report["ok"] or row["status"] != "fail" or program not in row["detail"]:
                raise Failed(f"doctor does not miss {program}")
            said = f"without {program}: doctor fails"
            if program in SLICING_NEEDS:
                if hotend.run("slice", "--json").returncode == 0:
                    raise Failed(f"a slice works without {program}")
                said += ", a slice fails"
            lines.append(said)
        finally:
            aside.rename(place)
    return lines


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("archive", type=Path)
    parser.add_argument("--slicer", type=Path, required=True)
    parser.add_argument("--counter-proof", action="store_true")
    args = parser.parse_args(argv)
    archive, slicer = args.archive.resolve(), args.slicer.resolve()
    proof = proof_path(archive)
    proof.unlink(missing_ok=True)
    if not os.access(slicer / "AppRun", os.X_OK):
        print(f"prove_payload: no Bambu Studio in {slicer}", file=sys.stderr)
        return 2
    digest = sha256(archive)
    print(f"prove_payload: archive {digest}")
    root = Path(tempfile.mkdtemp(prefix="hotend-proof-", dir=archive.parent))
    try:
        hotend = Installed(root, archive, slicer)
        lines = prove(hotend)
        if args.counter_proof:
            lines += counter_prove(hotend)
        if sha256(archive) != digest:
            raise Failed("the archive changed while it was tested")
    except (Failed, subprocess.TimeoutExpired, ValueError, KeyError) as error:
        print(f"prove_payload: FAILED: {error}", file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(root, ignore_errors=True)
    for line in lines:
        print(f"    {line}")
    record = [digest, *lines, "Not proven:", *LIMITS]
    proof.write_text("\n".join(record) + "\n", encoding="utf-8")
    print(f"prove_payload: passed, {proof.name} written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
