"""Every program Hotend looks for beside itself is on the one list that is also shipped.

What is checked: the installer's scripts read the list of crates/hotend-sandbox/src/helpers.rs;
no other source file looks for a program beside the running one; every program the
repository builds is a main program, a helper or a known development tool; Setup's check for
a running Hotend knows every shipped program.
"""

from __future__ import annotations

import importlib.util
import re
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
INSTALLER = REPO / "scripts" / "installer"
SCRIPT = INSTALLER / "helper_programs.py"
spec = importlib.util.spec_from_file_location("helper_programs", SCRIPT)
assert spec and spec.loader
listed = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = listed
spec.loader.exec_module(listed)

MAIN = {"hotend", "hotend-desktop"}
# Built from a checkout only; no installed Hotend has or needs them.
TOOLS = {"hotend-fake-slicer", "hotend-bridge", "hotend-confirm-dialog"}
# The files that may ask where the running program is or name an executable, and why.
MAY_ASK = {
    "crates/hotend-sandbox/src/helpers.rs": "the list and its lookup",
    "crates/hotend-sandbox/src/command.rs": "names the launcher's place in an error",
    "crates/hotend-slicer/src/fake/mod.rs": "the stand-in slicer, a development tool",
    "crates/hotend-core/src/runtime.rs": "whether Setup installed this program",
    "crates/hotend-core/src/testutil.rs": "tests only",
}


def programs() -> set[str]:
    return {program for program, _ in listed.helpers()}


def test_the_profile_reader_and_the_other_helpers_are_listed():
    assert {"hotend-sandbox", "hotend-profile-flatten", "hotend-decode"} <= programs()


def test_the_list_is_printed_for_the_payload_build():
    done = subprocess.run(
        [sys.executable, str(SCRIPT)], capture_output=True, text=True, check=True
    )
    assert "hotend-profile-flatten hotend-slicer" in done.stdout.splitlines()
    assert len(done.stdout.splitlines()) == len(listed.helpers())


def test_a_helper_left_out_of_the_list_stops_the_build(tmp_path):
    text = listed.SOURCE.read_text(encoding="utf-8")
    shorter = re.sub(r"\[Helper; \d+\] = \[LAUNCHER, ", "[Helper; 2] = [", text)
    assert shorter != text
    broken = tmp_path / "helpers.rs"
    broken.write_text(shorter, encoding="utf-8")
    with pytest.raises(ValueError, match="HELPERS"):
        listed.helpers(broken)


def test_no_other_file_looks_for_a_program_beside_the_running_one():
    asking = set()
    for folder in [*REPO.glob("crates/*/src"), REPO / "apps/desktop/src-tauri/src"]:
        for file in folder.rglob("*.rs"):
            if re.search(r"current_exe\(|EXE_SUFFIX", file.read_text(encoding="utf-8")):
                asking.add(file.relative_to(REPO).as_posix())
    assert asking <= set(MAY_ASK), "take the program from hotend_sandbox::helpers"


def test_every_program_of_the_repository_is_shipped_or_known_as_a_tool():
    built = set()
    for manifest in [
        *REPO.glob("crates/*/Cargo.toml"),
        REPO / "apps/desktop/src-tauri/Cargo.toml",
    ]:
        cargo = tomllib.loads(manifest.read_text(encoding="utf-8"))
        built |= {program["name"] for program in cargo.get("bin", [])}
    assert built == MAIN | programs() | TOOLS


def test_the_packages_named_build_the_helpers():
    for program, package in listed.helpers():
        manifest = REPO / "crates" / package / "Cargo.toml"
        cargo = tomllib.loads(manifest.read_text(encoding="utf-8"))
        assert cargo["package"]["name"] == package
        assert program in {built["name"] for built in cargo["bin"]}


def test_the_payload_build_takes_the_helpers_from_the_list():
    text = (INSTALLER / "build-payload.sh").read_text(encoding="utf-8")
    commands = "\n".join(line for line in text.splitlines() if not line.startswith("#"))
    assert "helper_programs.py" in commands
    for program in programs():
        assert program not in commands, f"{program} is named by hand"


def test_setup_knows_every_shipped_program_when_it_looks_for_a_running_hotend():
    text = (INSTALLER / "hotend-setup.iss").read_text(encoding="utf-8")
    found = re.search(r"""'"(hotend\|[a-z|-]+)"'""", text)
    assert found
    # The kernel keeps the first 15 characters of a program's name; pgrep sees only those.
    assert set(found[1].split("|")) == {name[:15] for name in MAIN | programs()}
