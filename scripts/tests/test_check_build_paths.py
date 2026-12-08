"""scripts/installer/check_build_paths.py on a made-up staging folder.

What is checked: a program (a binary file) that holds a planted path of the build fails
the check, and so does the bare user name as a word; the check names the file and how
often, never the text it found; a name that only appears inside a longer word passes.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "installer" / "check_build_paths.py"
HOME = "/home/builder-x7"  # a made-up home folder, not the one of any computer


def check(folder: Path, *extra: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(SCRIPT), str(folder), "--text", HOME, *extra],
        capture_output=True,
        text=True,
        check=False,
    )


def stand_in_program(path: Path, inside: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(
        b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64 + inside + b"\x00\xff" * 32
    )


def test_a_program_with_a_planted_path_fails_the_check(tmp_path):
    stand_in_program(
        tmp_path / "bin/hotend", HOME.encode() + b"/.cargo/registry/src/x/lib.rs\x00"
    )
    stand_in_program(
        tmp_path / "bin/hotend-sandbox", b"/build/cargo/registry/src/x/lib.rs"
    )
    done = check(tmp_path)
    assert done.returncode == 1
    assert "bin/hotend: 1 times" in done.stderr
    assert "hotend-sandbox" not in done.stderr
    assert HOME not in done.stderr


def test_the_bare_user_name_fails_as_a_word_only(tmp_path):
    stand_in_program(tmp_path / "lib/a.so", b"built by builder-x7 on a laptop")
    stand_in_program(tmp_path / "lib/b.so", b"xbuilder-x7y and builder-x7_cache")
    done = check(tmp_path, "--word", "builder-x7")
    assert done.returncode == 1
    assert "lib/a.so: 1 times" in done.stderr and "lib/b.so" not in done.stderr


def test_a_clean_folder_passes(tmp_path):
    stand_in_program(tmp_path / "bin/hotend", b"/hotend/crates/hotend-core/src/core.rs")
    (tmp_path / "licences").mkdir()
    (tmp_path / "licences/INDEX.txt").write_text(
        "rust/serde-1.0.0\tserde\t1.0.0\tMIT\n"
    )
    assert check(tmp_path, "--word", "builder-x7").returncode == 0
