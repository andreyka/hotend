"""scripts/installer/prove_payload.py with a made-up payload and slicer.

What is checked: the payload is used through `libexec/run` with an environment, a home and a
data folder of its own; a payload that meets doctor and slices both materials gets a proof
record whose first line is the archive's SHA-256 and which says how long each slice took and
what is not proven; a slice
by another slicer, for another plate, or with another file than the one recorded, a doctor
that misses something, and a doctor that does not notice a missing helper all fail and leave
no proof, also when an older one was there; nothing is left of the temporary folder.
"""

from __future__ import annotations

import importlib.util
import re
import sys
import tarfile
from pathlib import Path

import pytest

INSTALLER = Path(__file__).resolve().parents[1] / "installer"
spec = importlib.util.spec_from_file_location(
    "prove_payload", INSTALLER / "prove_payload.py"
)
assert spec and spec.loader
prove = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = prove
spec.loader.exec_module(prove)

# Stands in for libexec/run and everything behind it.
STAND_IN = """#!/usr/bin/env python3
import hashlib, json, os, sys
from pathlib import Path
SPOIL = "{spoil}"
root = Path(__file__).resolve().parents[1]
assert sys.argv[1:3] == ["hotend", "--data-dir"], sys.argv
data, command = Path(sys.argv[3]), sys.argv[4:]
assert set(os.environ) <= {{"HOME", "PATH", "LANG", "LC_CTYPE"}}, sorted(os.environ)
assert Path(os.environ["HOME"]).parent == data.parent
assert (root.parent / "bambu-studio" / "AppRun").exists()
data.mkdir(exist_ok=True)
names = ["hotend-sandbox", "hotend-profile-flatten", "hotend-decode"]
gone = [n for n in names if not (root / "bin" / n).exists()]
if command[0] == "doctor":
    if SPOIL == "blind":
        gone = []
    bad = bool(gone) or SPOIL == "doctor"
    print(json.dumps({{
        "ok": not bad,
        "checks": [
            {{"id": "helpers", "label": "helper programs", "required": True,
              "status": "fail" if bad else "ok", "detail": ", ".join(gone) or "all"}},
            {{"id": "slicer.bambu-studio", "label": "slicer", "required": False,
              "status": "ok", "detail": ""}},
        ],
        "slicers": [{{"kind": "bambu-studio", "usable": True, "version": "{version}"}}],
    }}))
    sys.exit(1 if bad else 0)
if command[:2] == ["settings", "set"]:
    (data / "material").write_text(command[command.index("--material") + 1])
    (data / "plate").write_text(command[command.index("--plate-type") + 1])
if command[0] == "slice":
    if {{"hotend-sandbox", "hotend-profile-flatten"}} & set(gone):
        sys.exit(1)
    file = data / "plate_1.gcode.3mf"
    file.write_text("sliced")
    digest = hashlib.sha256(file.read_bytes()).hexdigest()
    print(json.dumps({{
        "record": {{"job": {{
            "printer_id": "bambu-x2d",
            "material": {{"id": (data / "material").read_text()}},
            "plate_type": "cool" if SPOIL == "plate" else (data / "plate").read_text(),
        }}}},
        "summary": {{
            "sha256": "0" * 64 if SPOIL == "file" else digest,
            "layers": 200, "time_s": 3600.0,
            "slicer": {{"name": "Hotend stand-in" if SPOIL == "slicer" else "Bambu Studio",
                        "version": "{version}"}},
        }},
        "output_path": str(file),
    }}))
"""


def payload(tmp_path: Path, spoil: str = "") -> list[str]:
    """A made-up archive and slicer; the arguments of a whole run."""
    stage = tmp_path / "stage"
    (stage / "bin").mkdir(parents=True)
    (stage / "libexec").mkdir()
    for program, _ in prove.helpers():
        (stage / "bin" / program).write_text("program\n")
    run = stage / "libexec" / "run"
    run.write_text(STAND_IN.format(spoil=spoil, version=prove.SLICER_VERSION))
    run.chmod(0o755)
    out = tmp_path / "out"
    out.mkdir()
    with tarfile.open(out / "payload.tar.gz", "w:gz") as packed:
        packed.add(stage, arcname=".")
    slicer = tmp_path / "slicer"
    slicer.mkdir()
    (slicer / "AppRun").write_text("#!/bin/sh\n")
    (slicer / "AppRun").chmod(0o755)
    return [str(out / "payload.tar.gz"), "--slicer", str(slicer), "--counter-proof"]


def test_a_payload_that_slices_gets_a_proof_of_its_own_hash(tmp_path):
    arguments = payload(tmp_path)
    assert prove.main(arguments) == 0
    archive = Path(arguments[0])
    lines = prove.proof_path(archive).read_text().splitlines()
    assert lines[0] == prove.sha256(archive)
    text = "\n".join(lines)
    for material in ("pla-generic", "tpu-generic"):
        assert re.search(
            rf"^{material} on textured-pei: 200 layers, print time 3600 s, "
            r"sliced in [0-9]+[.][0-9] s, Bambu Studio ",
            text,
            re.MULTILINE,
        )
    assert "without hotend-profile-flatten: doctor fails, a slice fails" in text
    assert all(limit in lines for limit in prove.LIMITS)
    assert sorted(p.name for p in archive.parent.iterdir()) == [
        "payload.tar.gz",
        "payload.tar.gz.proof",
    ]


@pytest.mark.parametrize("spoil", ["doctor", "slicer", "plate", "file", "blind"])
def test_a_payload_that_does_not_gets_none_and_an_older_proof_goes(tmp_path, spoil):
    arguments = payload(tmp_path, spoil)
    archive = Path(arguments[0])
    prove.proof_path(archive).write_text("old\n")
    assert prove.main(arguments) == 1
    assert [p.name for p in archive.parent.iterdir()] == ["payload.tar.gz"]


def test_the_payload_build_ends_with_the_proof_and_keeps_no_archive_without_it():
    text = (INSTALLER / "build-payload.sh").read_text(encoding="utf-8")
    end = text[text.index('say "== archive"') :]
    assert 'prove_payload.py" "$OUT/$NAME.tar.gz"' in end
    failed = end[end.index("prove_payload.py") :]
    assert 'rm -f "$OUT/$NAME.tar.gz"' in failed and "exit 1" in failed


def test_setup_is_compiled_only_from_the_archive_that_was_proven():
    text = (INSTALLER / "hotend-setup.iss").read_text(encoding="utf-8")
    directives = text[: text.index("[Setup]")]
    assert '#define ProofFile Payload + ".proof"' in directives
    assert "#if !FileExists(ProofFile)" in directives
    assert "#if GetSHA256OfFile(Payload) != PayloadSha256" in directives
    assert "#if ProvenSha256 != PayloadSha256" in directives
    assert directives.count("#error") >= 7
