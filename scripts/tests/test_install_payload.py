"""scripts/installer/install-payload.sh, run with bash against a folder that stands for /.

What is checked: an archive with another SHA-256 than Setup's is refused before anything
changes; a new installation needs a distribution without Hotend, an update needs Setup's
marker and refuses a payload older than the installed one; an entry outside the archive's
top folder is refused; a good run swaps /opt/hotend whole, leaves the marker at
`"complete": false` for the first start and keeps the version file out of /opt/hotend.
"""

from __future__ import annotations

import hashlib
import io
import json
import shutil
import subprocess
import tarfile
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "installer" / "install-payload.sh"
BASH = shutil.which("bash")
pytestmark = pytest.mark.skipif(BASH is None, reason="needs bash")


def archive(path: Path, serial: int, extra: dict[str, bytes] | None = None) -> str:
    files = {
        "./hotend-payload.json": json.dumps(
            {"version": "0.1.0", "commit": "c" * 40, "serial": serial}, indent=2
        ).encode(),
        "./bin/hotend": f"hotend {serial}\n".encode(),
        **(extra or {}),
    }
    with tarfile.open(path, "w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(root: Path, *args: str) -> subprocess.CompletedProcess:
    (root / "opt").mkdir(parents=True, exist_ok=True)
    return subprocess.run(
        [BASH, str(SCRIPT), *args],
        env={"HOTEND_INSTALL_ROOT": str(root), "PATH": "/usr/bin:/bin"},
        capture_output=True,
        text=True,
        check=False,
    )


def marker(root: Path) -> dict:
    return json.loads((root / "etc/hotend/install.json").read_text())


def test_a_new_installation_swaps_in_the_payload_and_leaves_the_marker_unfinished(
    tmp_path,
):
    root = tmp_path / "root"
    payload = tmp_path / "p.tar.gz"
    digest = archive(payload, 5)
    done = run(root, "--new", str(payload), digest)
    assert done.returncode == 0, done.stderr
    assert (root / "opt/hotend/bin/hotend").read_text() == "hotend 5\n"
    assert not (root / "opt/hotend/hotend-payload.json").exists()
    assert marker(root) == {"complete": False}
    assert (
        json.loads((root / "etc/hotend/pending-payload.json").read_text())["serial"]
        == 5
    )
    assert [p.name for p in (root / "opt").iterdir()] == ["hotend"]


def test_an_archive_setup_does_not_carry_is_refused_before_anything_changes(tmp_path):
    root = tmp_path / "root"
    payload = tmp_path / "p.tar.gz"
    archive(payload, 5)
    done = run(root, "--new", str(payload), "0" * 64)
    assert done.returncode == 1 and "SHA-256 differs" in done.stderr
    assert not (root / "opt/hotend").exists() and not (root / "etc").exists()


def test_new_refuses_a_distribution_that_holds_hotend(tmp_path):
    root = tmp_path / "root"
    (root / "opt/hotend").mkdir(parents=True)
    payload = tmp_path / "p.tar.gz"
    done = run(root, "--new", str(payload), archive(payload, 5))
    assert done.returncode == 1 and "already holds Hotend" in done.stderr


def test_update_refuses_a_distribution_without_setups_marker(tmp_path):
    root = tmp_path / "root"
    (root / "opt/hotend").mkdir(parents=True)
    payload = tmp_path / "p.tar.gz"
    done = run(root, "--update", str(payload), archive(payload, 5))
    assert done.returncode == 1 and "not made by Hotend's Setup" in done.stderr


def installed(tmp_path: Path, serial: int) -> Path:
    root = tmp_path / "root"
    payload = tmp_path / "first.tar.gz"
    assert run(root, "--new", str(payload), archive(payload, serial)).returncode == 0
    info = json.loads((root / "etc/hotend/pending-payload.json").read_text())
    (root / "etc/hotend/install.json").write_text(
        json.dumps({**info, "complete": True}, indent=2) + "\n"
    )
    return root


def test_update_refuses_an_older_payload_and_changes_nothing(tmp_path):
    root = installed(tmp_path, 9)
    payload = tmp_path / "old.tar.gz"
    done = run(root, "--update", str(payload), archive(payload, 8))
    assert done.returncode == 1 and "newer than this Setup's" in done.stderr
    assert marker(root)["complete"] is True
    assert (root / "opt/hotend/bin/hotend").read_text() == "hotend 9\n"


def test_update_replaces_the_payload_whole_and_marks_it_unfinished(tmp_path):
    root = installed(tmp_path, 9)
    (root / "opt/hotend/bin/left-over").write_text("from before\n")
    payload = tmp_path / "new.tar.gz"
    done = run(root, "--update", str(payload), archive(payload, 10))
    assert done.returncode == 0, done.stderr
    assert (root / "opt/hotend/bin/hotend").read_text() == "hotend 10\n"
    assert not (root / "opt/hotend/bin/left-over").exists()
    assert marker(root)["complete"] is False and marker(root)["serial"] == 9
    # The same payload again (a repair) is allowed.
    again = run(
        root, "--update", str(payload), hashlib.sha256(payload.read_bytes()).hexdigest()
    )
    assert again.returncode == 0, again.stderr


@pytest.mark.parametrize("name", ["../escape", "./bin/../../escape", "/etc/passwd"])
def test_an_entry_outside_the_archive_is_refused(tmp_path, name):
    root = tmp_path / "root"
    payload = tmp_path / "p.tar.gz"
    digest = archive(payload, 5, {name: b"x\n"})
    done = run(root, "--new", str(payload), digest)
    assert done.returncode == 1 and "entry" in done.stderr
    assert not (root / "opt/hotend").exists()
    assert not (tmp_path / "escape").exists()


def test_leftovers_of_an_interrupted_run_are_removed_by_their_exact_names(tmp_path):
    root = installed(tmp_path, 9)
    opt = root / "opt"
    (opt / ".hotend-new.Ab12Cd").mkdir()
    (opt / ".hotend-new.Ab12Cd/big").write_text("x")
    (opt / ".hotend-new.Ab12Cd.old").mkdir()
    (opt / ".hotend-new.Ab12Cd.info").write_text("{}")
    (opt / ".hotend-new.toolong7").mkdir()
    (opt / "other").mkdir()
    payload = tmp_path / "new.tar.gz"
    done = run(root, "--update", str(payload), archive(payload, 10))
    assert done.returncode == 0, done.stderr
    assert sorted(p.name for p in opt.iterdir()) == [".hotend-new.toolong7", "hotend", "other"]
