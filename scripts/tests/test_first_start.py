"""scripts/installer/first_start.py, run against a folder that stands for the distribution.

What is checked: the Windows folders Setup passes are taken only as plain absolute paths
on a drive letter and by the hand-off's own name rules, also with spaces and letters
outside ASCII; the fstab lines escape what would change a field, mount C:\\Windows
read-only and the hand-off folder without programs, set-user-id or devices; Hotend's block
of /etc/fstab replaces itself and leaves other lines alone; `configure` writes the WSL
settings, the user and the `hotend` command, refuses a user number taken by someone else,
and repeats safely; `finish` refuses a distribution without Setup's marker, wrong mount
options and other Windows folders, and writes the version file and the marker last.
"""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "installer" / "first_start.py"
spec = importlib.util.spec_from_file_location("first_start", SCRIPT)
assert spec and spec.loader
first = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = first
spec.loader.exec_module(first)


@pytest.mark.parametrize(
    ("text", "linux", "source"),
    [
        (
            r"C:\Users\Ann\Hotend",
            "/mnt/c/Users/Ann/Hotend",
            r"C:\134Users\134Ann\134Hotend",
        ),
        (
            r"d:\Zoë Müller\Hotend Ünd",
            "/mnt/d/Zoë Müller/Hotend Ünd",
            r"D:\134Zoë\040Müller\134Hotend\040Ünd",
        ),
        (
            r"E:\печать\3D #1 (it's)",
            "/mnt/e/печать/3D #1 (it's)",
            r"E:\134печать\1343D\040#1\040(it's)",
        ),
    ],
)
def test_a_plain_windows_folder_is_taken_with_spaces_and_letters_outside_ascii(
    text, linux, source
):
    folder = first.windows_folder(text)
    assert str(folder.linux) == linux
    assert folder.fstab_source() == source
    assert (
        " " not in folder.fstab_target()
        and "\\040" in folder.fstab_target()
        or (" " not in linux)
    )


@pytest.mark.parametrize(
    "text",
    [
        "",
        "C:",
        "C:\\",
        "Hotend",
        r"\\server\share\Hotend",
        r"\\?\C:\Hotend",
        "C:/Users/Ann/Hotend",
        r"C:Users\Ann",
        r"1:\Hotend",
        r"C:\Users\\Hotend",
        "C:\\Users\\Ann\\",
        r"C:\Users\..\Windows",
        r"C:\Users\.\Hotend",
        r"C:\Users\Ann\Hotend.",
        r"C:\Users\Ann\Hotend ",
        r"C:\Users\Ann\NUL",
        r"C:\Users\Ann\com1.txt",
        r"C:\Users\Ann\Ho:tend",
        r"C:\Users\Ann\Ho*tend",
        "C:\\Users\\Ann\nmalicious",
        "C:\\Users\\Ann\x00",
        "C:\\Users\\Ann\x85",
        "C:\\Users\\Ann\udcff",
        "C:\\" + "a" * 240,
    ],
)
def test_anything_but_a_plain_windows_folder_is_refused(text):
    with pytest.raises(first.Refused):
        first.windows_folder(text)


def test_the_fstab_block_mounts_windows_read_only_and_the_handoff_without_programs():
    block = first.fstab_block(
        first.windows_folder(r"C:\Users\Zoë M\Hotend"),
        first.windows_folder(r"C:\Windows"),
    )
    lines = block.splitlines()
    assert lines[0] == first.FSTAB_BEGIN and lines[-1] == first.FSTAB_END
    windows = lines[1].split()
    handoff = lines[2].split()
    assert windows == [
        r"C:\134Windows",
        "/mnt/c/Windows",
        "drvfs",
        "ro,nosuid,nodev",
        "0",
        "0",
    ]
    assert handoff[:3] == [
        r"C:\134Users\134Zoë\040M\134Hotend",
        "/mnt/c/Users/Zoë\\040M/Hotend",
        "drvfs",
    ]
    assert set(handoff[3].split(",")) >= {"rw", "noexec", "nosuid", "nodev"}


def test_the_handoff_folder_cannot_be_inside_windows():
    with pytest.raises(first.Refused, match="inside the Windows folder"):
        first.fstab_block(
            first.windows_folder(r"C:\Windows\Temp\Hotend"),
            first.windows_folder(r"C:\Windows"),
        )


def test_hotends_block_replaces_itself_and_keeps_other_lines():
    block = first.fstab_block(
        first.windows_folder(r"D:\Prints"), first.windows_folder(r"C:\Windows")
    )
    current = "LABEL=cloudimg-rootfs / ext4 defaults 0 1\n# a comment of the person"
    once = first.with_block(current, block)
    twice = first.with_block(once, block)
    assert once == twice
    assert once.startswith(current + "\n")
    other = first.fstab_block(
        first.windows_folder(r"E:\Other"), first.windows_folder(r"C:\Windows")
    )
    replaced = first.with_block(once, other)
    assert "Prints" not in replaced and replaced.count(first.FSTAB_BEGIN) == 1
    with pytest.raises(first.Refused):
        first.with_block(first.FSTAB_BEGIN + "\n", block)


class Distribution:
    """A folder standing for the distribution, and a record of the programs run in it."""

    def __init__(self, root: Path):
        self.root = root
        self.ran: list[list[str]] = []
        (root / "etc").mkdir(parents=True)
        (root / "etc/passwd").write_text("root:x:0:0:root:/root:/bin/bash\n")
        (root / "etc/group").write_text("root:x:0:\nsudo:x:27:\n")
        (root / "etc/fstab").write_text("LABEL=cloudimg-rootfs / ext4 defaults 0 1\n")
        share = root / "opt/hotend/share"
        share.mkdir(parents=True)
        (share / "packages.txt").write_text(
            "# runtime\nlibgtk-3-0t64\nlibwebkit2gtk-4.1-0  # window\n"
        )
        self.system = first.System(root, self.run)

    programs_start = False  # whether a program in the hand-off folder would start

    def run(self, command, **kwargs):
        if command[0].endswith(".hotend-noexec-check"):
            if not self.programs_start:
                raise PermissionError(13, "Permission denied", command[0])
            return subprocess.CompletedProcess(command, 0)
        self.ran.append(command)
        if command[0] == "useradd":
            with (self.root / "etc/passwd").open("a") as passwd:
                passwd.write("maker:x:1000:1000:Hotend:/home/maker:/bin/bash\n")
            (self.root / "home/maker").mkdir(parents=True)
        return subprocess.CompletedProcess(command, 0)


HANDOFF = first.windows_folder(r"C:\Users\Zoë Müller\Hotend")
WINDOWS = first.windows_folder(r"C:\Windows")


def test_configure_writes_the_settings_the_user_and_the_command_and_repeats_safely(
    tmp_path,
):
    dist = Distribution(tmp_path)
    first.configure(dist.system, HANDOFF, WINDOWS)
    assert dist.ran[0] == ["apt-get", "update"]
    assert dist.ran[1][:3] == ["apt-get", "upgrade", "--yes"]
    assert "Dpkg::Options::=--force-confold" in dist.ran[1]
    assert "dist-upgrade" not in dist.ran[1] and "full-upgrade" not in dist.ran[1]
    assert dist.ran[2][-3:] == ["--", "libgtk-3-0t64", "libwebkit2gtk-4.1-0"]
    assert [c[0] for c in dist.ran].count("useradd") == 1
    wsl = (tmp_path / "etc/wsl.conf").read_text()
    assert (
        "default = maker" in wsl
        and "enabled = false" in wsl
        and "appendWindowsPath = false" in wsl
    )
    assert (
        "[shortcut]\nenabled = false"
        in (tmp_path / "etc/wsl-distribution.conf").read_text()
    )
    command = tmp_path / "usr/local/bin/hotend"
    assert command.stat().st_mode & 0o777 == 0o755
    assert (tmp_path / "mnt/c/Users/Zoë Müller/Hotend").is_dir()
    assert (tmp_path / "home/maker").stat().st_mode & 0o777 == 0o750
    fstab = (tmp_path / "etc/fstab").read_text()
    first.configure(dist.system, HANDOFF, WINDOWS)
    assert (tmp_path / "etc/fstab").read_text() == fstab
    assert [c[0] for c in dist.ran].count("useradd") == 1


def test_configure_refuses_a_user_number_that_belongs_to_someone_else(tmp_path):
    dist = Distribution(tmp_path)
    with (tmp_path / "etc/passwd").open("a") as passwd:
        passwd.write("ubuntu:x:1000:1000::/home/ubuntu:/bin/bash\n")
    with pytest.raises(first.Refused, match="belongs to another user, ubuntu"):
        first.configure(dist.system, HANDOFF, WINDOWS)


def test_configure_refuses_a_maker_with_sudo(tmp_path):
    dist = Distribution(tmp_path)
    (tmp_path / "etc/group").write_text("root:x:0:\nsudo:x:27:maker\n")
    with pytest.raises(first.Refused, match="no sudo"):
        first.configure(dist.system, HANDOFF, WINDOWS)


def test_configure_refuses_a_package_list_with_an_option_in_it(tmp_path):
    dist = Distribution(tmp_path)
    (tmp_path / "opt/hotend/share/packages.txt").write_text("--allow-unauthenticated\n")
    with pytest.raises(first.Refused, match="not a package"):
        first.configure(dist.system, HANDOFF, WINDOWS)


def mounts(tmp_path, lines):
    proc = tmp_path / "proc/self"
    proc.mkdir(parents=True, exist_ok=True)
    (proc / "mounts").write_text("".join(f"{line}\n" for line in lines))


GOOD_MOUNTS = [
    "/dev/sdc / ext4 rw,relatime 0 0",
    r"C:\134Windows /mnt/c/Windows 9p ro,nosuid,nodev,relatime 0 0",
    (
        r"C:\134Users\134Zoë\040Müller\134Hotend /mnt/c/Users/Zoë\040Müller/Hotend 9p "
        "rw,nosuid,nodev,noexec,relatime 0 0"
    ),
]


def finished_setup(tmp_path):
    dist = Distribution(tmp_path)
    first.configure(dist.system, HANDOFF, WINDOWS)
    (tmp_path / "etc/hotend").mkdir()
    (tmp_path / "etc/hotend/install.json").write_text('{"complete": false}\n')
    info = tmp_path / "payload.json"
    info.write_text(json.dumps({"version": "0.1.0", "commit": "ab" * 20, "serial": 7}))
    return dist, info


def test_finish_writes_the_version_file_and_the_marker_last(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    order = []
    real_write = dist.system.write
    dist.system.write = lambda path, *a, **k: (
        order.append(str(path)),
        real_write(path, *a, **k),
    )
    first.finish(dist.system, HANDOFF, WINDOWS, info)
    assert order == ["/opt/hotend/hotend-payload.json", "/etc/hotend/install.json"]
    marker = json.loads((tmp_path / "etc/hotend/install.json").read_text())
    assert marker == {
        "version": "0.1.0",
        "commit": "ab" * 20,
        "serial": 7,
        "complete": True,
    }
    settings = [c for c in dist.ran if c[:2] == ["runuser", "-u"]]
    assert settings[-1][-2:] == ["--handoff-folder", "/mnt/c/Users/Zoë Müller/Hotend"]
    assert not list((tmp_path / "mnt/c/Users/Zoë Müller/Hotend").iterdir())


def test_finish_refuses_a_distribution_setup_did_not_make(tmp_path):
    dist, info = finished_setup(tmp_path)
    (tmp_path / "etc/hotend/install.json").unlink()
    mounts(tmp_path, GOOD_MOUNTS)
    with pytest.raises(first.Refused, match="no Hotend marker"):
        first.finish(dist.system, HANDOFF, WINDOWS, info)


@pytest.mark.parametrize(
    ("lines", "message"),
    [
        (GOOD_MOUNTS[:2], "is not mounted"),
        (
            [GOOD_MOUNTS[0], GOOD_MOUNTS[1].replace(" ro,", " rw,"), GOOD_MOUNTS[2]],
            "without ro",
        ),
        ([*GOOD_MOUNTS[:2], GOOD_MOUNTS[2].replace("noexec,", "")], "without noexec"),
        (
            [*GOOD_MOUNTS, "D:\\134 /mnt/d 9p rw 0 0"],
            "other Windows folders are mounted: /mnt/d",
        ),
    ],
)
def test_finish_refuses_mounts_other_than_written(tmp_path, lines, message):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, lines)
    with pytest.raises(first.Refused, match=message):
        first.finish(dist.system, HANDOFF, WINDOWS, info)
    assert json.loads((tmp_path / "etc/hotend/install.json").read_text()) == {
        "complete": False
    }
    assert not (tmp_path / "opt/hotend/hotend-payload.json").exists()


def test_finish_refuses_a_handoff_folder_where_a_program_starts(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    dist.programs_start = True
    with pytest.raises(first.Refused, match="starts; it must not"):
        first.finish(dist.system, HANDOFF, WINDOWS, info)
    assert not list((tmp_path / "mnt/c/Users/Zoë Müller/Hotend").iterdir())
