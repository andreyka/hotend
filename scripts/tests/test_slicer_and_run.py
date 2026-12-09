"""scripts/installer/run and scripts/installer/fetch-slicer.sh, on made-up folders.

What is checked: the hotend command and the window go through run and get the same Python
and the same slicer by the same rule, whatever the environment held before, and no slicer
when none is unpacked; fetch-slicer.sh unpacks a made-up AppImage from its ELF offset
without running it, and a wrong hash, a file that is not an AppImage, an address that is
not HTTPS or a folder that is not empty leave nothing behind; the download gives up on a
connection that does not open or stalls, and says Setup can be run again.
"""

from __future__ import annotations

import hashlib
import os
import re
import shutil
import struct
import subprocess
from pathlib import Path

import pytest

INSTALLER = Path(__file__).resolve().parents[1] / "installer"


def layout(opt: Path, slicer: bool) -> Path:
    hotend = opt / "hotend"
    (hotend / "bin").mkdir(parents=True)
    (hotend / "libexec").mkdir()
    (hotend / "lib/Hotend/python/bin").mkdir(parents=True)
    shutil.copy(INSTALLER / "run", hotend / "libexec/run")
    os.chmod(hotend / "libexec/run", 0o755)
    for program in ("hotend", "hotend-desktop"):
        path = hotend / "bin" / program
        path.write_text(
            '#!/bin/sh\necho "$HOTEND_PYTHON|${HOTEND_BAMBU_STUDIO-none}|$*"\n'
            'echo "$HOTEND_SECRETS|${HOTEND_SECRETS_FILE-none}"\n'
        )
        os.chmod(path, 0o755)
    if slicer:
        (opt / "bambu-studio-1").mkdir()
        (opt / "bambu-studio-1/AppRun").write_text("#!/bin/sh\n")
        os.chmod(opt / "bambu-studio-1/AppRun", 0o755)
        (opt / "bambu-studio").symlink_to("bambu-studio-1")
    return hotend / "libexec/run"


def start(run: Path, *args: str) -> subprocess.CompletedProcess:
    env = {"PATH": "/usr/bin:/bin", "HOTEND_PYTHON": "/elsewhere/python"}
    env["HOTEND_BAMBU_STUDIO"] = "/elsewhere/AppRun"
    env["HOTEND_SECRETS"] = "env"
    env["HOTEND_SECRETS_FILE"] = "/elsewhere/secrets.json"
    return subprocess.run(
        [str(run), *args], capture_output=True, text=True, env=env, check=False
    )


@pytest.mark.parametrize("slicer", [True, False])
def test_the_command_and_the_window_get_the_same_python_and_slicer(tmp_path, slicer):
    opt = tmp_path / "o p t"
    run = layout(opt, slicer)
    command = start(run, "hotend", "build", "a b.py")
    window = start(run, "hotend-desktop")
    assert command.returncode == 0 and window.returncode == 0, command.stderr
    first, keys = command.stdout.splitlines()
    python, found, args = first.split("|")
    assert python == str(opt / "hotend/lib/Hotend/python/bin/python")
    assert found == (str(opt / "bambu-studio/AppRun") if slicer else "none")
    assert args == "build a b.py"
    assert window.stdout.splitlines() == [f"{python}|{found}|", keys]
    # Keys go to Hotend's own file at its usual place, whatever was inherited.
    assert keys == "file|none"


def window(tmp_path: Path, home: Path, says: str) -> subprocess.CompletedProcess:
    """Starts a stand-in window that writes `says` to its error output."""
    opt = tmp_path / "opt"
    run = opt / "hotend/libexec/run"
    if not run.exists():
        layout(opt, False)
        (opt / "hotend/hotend-payload.json").write_text(
            '{\n  "version": "0.1.0",\n  "commit": "abc123",\n  "serial": 1\n}\n'
        )
        for program in ("hotend", "hotend-desktop"):
            (opt / "hotend/bin" / program).write_text(
                '#!/bin/sh\necho "$SAYS" >&2\numask\nexit 3\n'
            )
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "SAYS": says}
    return subprocess.run(
        [str(run), "hotend-desktop"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
        umask=0o022,
    )


def test_the_windows_error_output_is_kept_in_a_log_of_its_own(tmp_path):
    home = tmp_path / "ho me"
    home.mkdir()
    done = window(tmp_path, home, "first trouble")
    state = home / ".local/state/hotend"
    log, previous = state / "window.log", state / "window.previous.log"
    # The window's own end and file modes are as without the log.
    assert done.returncode == 3 and done.stderr == ""
    assert done.stdout.strip() == "0022"
    head, *rest = log.read_text().splitlines()
    assert re.fullmatch(
        r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d Hotend 0\.1\.0, commit abc123",
        head,
    )
    assert rest == ["first trouble"]
    assert state.stat().st_mode & 0o777 == 0o700
    assert log.stat().st_mode & 0o777 == 0o600
    assert not previous.exists()
    # A second start keeps the first one's log, and no more than that one.
    window(tmp_path, home, "second trouble")
    assert previous.read_text().splitlines()[1:] == ["first trouble"]
    window(tmp_path, home, "third trouble")
    assert log.read_text().splitlines()[1:] == ["third trouble"]
    assert previous.read_text().splitlines()[1:] == ["second trouble"]
    assert sorted(p.name for p in state.iterdir()) == [
        "window.log",
        "window.previous.log",
    ]


def test_the_log_is_never_written_through_a_link(tmp_path):
    home = tmp_path / "home"
    state = home / ".local/state/hotend"
    state.mkdir(parents=True)
    other = tmp_path / "other.txt"
    other.write_text("untouched")
    (state / "window.log").symlink_to(other)
    window(tmp_path, home, "trouble")
    assert other.read_text() == "untouched"
    assert (state / "window.log").read_text().splitlines()[1:] == ["trouble"]


def test_the_window_starts_also_when_there_can_be_no_log(tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (home / ".local").write_text("in the way")
    done = window(tmp_path, home, "trouble")
    assert done.returncode == 3 and done.stderr == "trouble\n"


def test_the_command_keeps_its_error_output_in_the_terminal(tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    window(tmp_path, home, "x")
    log = home / ".local/state/hotend/window.log"
    before = log.read_text()
    done = subprocess.run(
        [str(tmp_path / "opt/hotend/libexec/run"), "hotend"],
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin", "HOME": str(home), "SAYS": "here"},
        check=False,
    )
    assert done.returncode == 3 and done.stderr == "here\n"
    assert log.read_text() == before


def test_run_starts_nothing_else(tmp_path):
    run = layout(tmp_path / "opt", False)
    done = start(run, "../../../bin/sh")
    assert done.returncode == 2 and not done.stdout


def appimage(path: Path, tmp_path: Path, elf: bool = True) -> tuple[int, str]:
    tree = tmp_path / "source"
    (tree / "bin").mkdir(parents=True)
    (tree / "AppRun").write_text("#!/bin/sh\necho ran >&2\n")
    (tree / "bin/bambu-studio").write_text("program\n")
    os.chmod(tree / "AppRun", 0o755)
    os.chmod(tree / "bin/bambu-studio", 0o755)
    image = tmp_path / "fs.squashfs"
    subprocess.run(
        ["mksquashfs", str(tree), str(image), "-quiet", "-no-progress", "-all-root"],
        check=True,
        capture_output=True,
    )
    header = bytearray(64)
    header[:6] = b"\x7fELF\x02\x01" if elf else b"#!/bin"
    struct.pack_into("<Q", header, 0x28, 64)
    struct.pack_into("<HH", header, 0x3A, 64, 2)
    data = bytes(header) + bytes(128) + image.read_bytes()
    path.write_bytes(data)
    return len(data), hashlib.sha256(data).hexdigest()


def fetch(url: str, size: int, sha: str, folder: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["bash", str(INSTALLER / "fetch-slicer.sh"), url, str(size), sha, str(folder)],
        capture_output=True,
        text=True,
        check=False,
    )


needs_squashfs = pytest.mark.skipif(
    not shutil.which("mksquashfs") or os.geteuid() == 0,
    reason="needs squashfs-tools and a user other than root",
)


@needs_squashfs
def test_fetch_unpacks_an_appimage_without_running_it(tmp_path):
    source = tmp_path / "Bambu Studio.AppImage"
    size, sha = appimage(source, tmp_path)
    folder = tmp_path / "work"
    folder.mkdir()
    done = fetch(f"file://{source}", size, sha, folder)
    assert done.returncode == 0, done.stderr
    assert "ran" not in done.stderr
    assert sorted(p.name for p in folder.iterdir()) == ["tree"]
    lines = done.stdout.splitlines()
    assert f"progress {size} {size}" in lines
    matched = f"Bambu Studio: {size} bytes with SHA-256 {sha}, as Hotend expects"
    assert lines.index(matched) < lines.index("Bambu Studio: unpacked")
    assert os.access(folder / "tree/bin/bambu-studio", os.X_OK)


@needs_squashfs
@pytest.mark.parametrize("spoil", ["hash", "elf", "http", "full"])
def test_a_refused_fetch_leaves_nothing(tmp_path, spoil):
    source = tmp_path / "BambuStudio.AppImage"
    size, sha = appimage(source, tmp_path, elf=spoil != "elf")
    folder = tmp_path / "work"
    folder.mkdir()
    url = f"file://{source}"
    if spoil == "hash":
        sha = "0" * 64
    if spoil == "http":
        url = "http://example.invalid/BambuStudio.AppImage"
    if spoil == "full":
        (folder / "old").write_text("x")
    done = fetch(url, size, sha, folder)
    assert done.returncode != 0
    assert ("as Hotend expects" in done.stdout) == (spoil == "elf")
    left = sorted(p.name for p in folder.iterdir())
    assert left == (["old"] if spoil == "full" else [])


def test_the_download_gives_up_on_a_dead_or_stalled_connection():
    script = (INSTALLER / "fetch-slicer.sh").read_text()
    assert "--connect-timeout 30" in script
    assert "--speed-limit 20000 --speed-time 60" in script
    assert "run Setup again" in script
