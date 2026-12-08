"""scripts/installer/check_payload_tree.py on made-up staging folders.

What is checked: a clean folder with files, folders and inside links passes; a link out of
the folder, a dangling link, a set-user-id bit, a file others can write to and a named pipe
each fail the check, which names the entry.
"""

from __future__ import annotations

import importlib.util
import os
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "installer" / "check_payload_tree.py"
spec = importlib.util.spec_from_file_location("check_payload_tree", SCRIPT)
assert spec and spec.loader
tree = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = tree
spec.loader.exec_module(tree)


def clean(root: Path) -> Path:
    (root / "bin").mkdir(parents=True)
    (root / "bin/hotend").write_text("program\n")
    os.chmod(root / "bin/hotend", 0o755)
    os.chmod(root / "bin", 0o755)
    (root / "lib/python/bin").mkdir(parents=True)
    (root / "lib/python/bin/python3.13").write_text("python\n")
    (root / "lib/python/bin/python").symlink_to("python3.13")
    for folder in (root, root / "lib", root / "lib/python", root / "lib/python/bin"):
        os.chmod(folder, 0o755)
    os.chmod(root / "lib/python/bin/python3.13", 0o755)
    return root


def test_a_clean_payload_passes(tmp_path):
    assert tree.problems(clean(tmp_path / "stage")) == []


@pytest.mark.parametrize(
    ("spoil", "expected"),
    [
        (lambda r: (r / "bin/out").symlink_to("/etc/passwd"), "bin/out: a link"),
        (lambda r: (r / "bin/gone").symlink_to("missing"), "bin/gone: a link"),
        (lambda r: os.chmod(r / "bin/hotend", 0o4755), "bin/hotend: has a set-user-id"),
        (lambda r: os.chmod(r / "bin/hotend", 0o757), "bin/hotend: writable by"),
        (lambda r: os.mkfifo(r / "bin/pipe"), "bin/pipe: neither a file"),
    ],
)
def test_anything_an_installation_must_not_get_fails(tmp_path, spoil, expected):
    root = clean(tmp_path / "stage")
    spoil(root)
    found = tree.problems(root)
    assert any(line.startswith(expected) for line in found), found
