"""scripts/installer/first_start.py, run against a folder that stands for the distribution.

What is checked: the Windows folders Setup passes are taken only as plain absolute paths
on a drive letter and by the hand-off's own name rules, also with spaces and letters
outside ASCII; the fstab lines escape what would change a field, mount C:\\Windows
read-only and the hand-off folder without programs, set-user-id or devices; Hotend's block
of /etc/fstab replaces itself and leaves other lines alone; `configure` writes the WSL
settings, the user and the `hotend` command, refuses a user number taken by someone else,
and repeats safely; `finish` refuses a distribution without Setup's marker, wrong mount
options and other Windows folders, and writes the version file and the marker last. Bambu
Studio, unpacked by a stand-in for fetch-slicer.sh, ends up at /opt/bambu-studio-<version>
owned by root, without set-user-id bits or write rights for others, and is not fetched
again; a tree with a link leading outside it, or a failed fetch, leaves nothing behind,
and leftovers of an interrupted run are removed.
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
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


@pytest.mark.parametrize("handoff", [r"C:\Windows\Temp\Hotend", r"c:\windows\Hotend"])
def test_the_handoff_folder_cannot_be_inside_windows(handoff):
    with pytest.raises(first.Refused, match="inside the Windows folder"):
        first.fstab_block(
            first.windows_folder(handoff), first.system_folder(r"C:\WINDOWS")
        )


@pytest.mark.parametrize("spelled", [r"C:\Windows", r"C:\WINDOWS", r"D:\WinNT"])
def test_windows_is_mounted_where_hotend_starts_its_programs(spelled):
    block = first.fstab_block(
        first.windows_folder(r"D:\Hotend"), first.system_folder(spelled)
    )
    source, target = block.splitlines()[1].split()[:2]
    assert source == spelled.replace("\\", "\\134")
    opener = SCRIPT.parents[2] / "crates/hotend-printer/src/opener.rs"
    assert f'WSL_WINDOWS_DIR: &str = "{target}"' in opener.read_text(encoding="utf-8")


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


INFO = {"version": "0.1.0", "commit": "ab" * 20, "serial": 7, "release": "24.04"}


# What root has under `wsl --exec` in stock Ubuntu 24.04.
ROOT_PATH = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"


class Distribution:
    """A folder standing for the distribution, and a record of the programs run in it."""

    def __init__(self, root: Path):
        self.root = root
        self.ran: list[list[str]] = []
        self.owners: dict[str, int] = {}
        self.unpack = self.good_tree
        (root / "etc").mkdir(parents=True)
        (root / "etc/passwd").write_text("root:x:0:0:root:/root:/bin/bash\n")
        (root / "etc/group").write_text("root:x:0:\nsudo:x:27:\n")
        (root / "etc/fstab").write_text("LABEL=cloudimg-rootfs / ext4 defaults 0 1\n")
        (root / "etc/os-release").write_text('NAME="Ubuntu"\nVERSION_ID="24.04"\n')
        (root / "etc/hotend").mkdir()
        (root / "etc/hotend/pending-payload.json").write_text(json.dumps(INFO))
        share = root / "opt/hotend/share"
        share.mkdir(parents=True)
        (share / "packages.txt").write_text(
            "# runtime\nlibgtk-3-0t64\nlibwebkit2gtk-4.1-0  # window\n"
        )
        self.system = first.System(root, self.run, self.chown)

    def chown(self, path, uid, gid):
        self.owners[str(Path(path).relative_to(self.root))] = uid

    @staticmethod
    def good_tree(tree: Path) -> None:
        (tree / "bin").mkdir(parents=True)
        (tree / "AppRun").write_text("#!/bin/sh\n")
        (tree / "bin/bambu-studio").write_text("program\n")
        (tree / "resources").mkdir()
        (tree / "resources/profile.json").write_text("{}\n")
        (tree / "lib").symlink_to("bin")
        os.chmod(tree / "AppRun", 0o4775)
        os.chmod(tree / "bin/bambu-studio", 0o777)
        os.chmod(tree / "resources/profile.json", 0o666)
        os.chmod(tree, 0o700)

    programs_start = False  # whether a program in the hand-off folder would start

    def run(self, command, **kwargs):
        if command[0].endswith(".hotend-noexec-check"):
            if not self.programs_start:
                raise PermissionError(13, "Permission denied", command[0])
            return subprocess.CompletedProcess(command, 0)
        self.ran.append(command)
        # As subprocess looks a program up: on the PATH it is given, or on root's. It must
        # really be there on Ubuntu.
        path = kwargs.get("env", os.environ).get("PATH")
        if path == os.environ.get("PATH"):
            path = ROOT_PATH
        assert shutil.which(command[0], path=path), (
            f"{command[0]} is not on the PATH {path}"
        )
        if command[0] == first.RUNUSER and command[5].endswith("fetch-slicer.sh"):
            assert command[6:9] == [
                first.SLICER_URL,
                str(first.SLICER_SIZE),
                first.SLICER_SHA256,
            ]
            folder = self.root / command[9].lstrip("/")
            assert folder.parent == self.root / "home/maker" and not any(
                folder.iterdir()
            )
            if self.unpack is None:
                return subprocess.CompletedProcess(command, 1)
            self.unpack(folder / "tree")
        if command[0] == "useradd":
            with (self.root / "etc/passwd").open("a") as passwd:
                passwd.write("maker:x:1000:1000:Hotend:/home/maker:/bin/bash\n")
            (self.root / "home/maker").mkdir(parents=True)
        return subprocess.CompletedProcess(command, 0)


HANDOFF = first.windows_folder(r"C:\Users\Zoë Müller\Hotend")
WINDOWS = first.system_folder(r"C:\WINDOWS")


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
    # Without systemd the one command at each start makes maker's private runtime folder.
    boot = wsl.split("[boot]\n")[1].split("\n\n")[0].splitlines()
    assert boot == [
        "systemd = false",
        "command = /usr/bin/install -d -m 0700 -o maker -g maker /run/user/1000",
    ]
    assert (first.USER, first.UID) == ("maker", 1000)
    assert (
        "[shortcut]\nenabled = false"
        in (tmp_path / "etc/wsl-distribution.conf").read_text()
    )
    command = tmp_path / "usr/local/bin/hotend"
    assert command.stat().st_mode & 0o777 == 0o755
    assert 'exec /opt/hotend/libexec/run hotend "$@"' in command.read_text()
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
    (tmp_path / "etc/hotend/install.json").write_text('{"complete": false}\n')
    info = tmp_path / "payload.json"
    info.write_text(json.dumps(INFO))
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
    first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert order == ["/opt/hotend/hotend-payload.json", "/etc/hotend/install.json"]
    marker = json.loads((tmp_path / "etc/hotend/install.json").read_text())
    assert marker == {**INFO, "complete": True, "handoff": HANDOFF.windows}
    settings = [c for c in dist.ran if "settings" in c]
    assert settings[-1][-2:] == ["--handoff-folder", "/mnt/c/Users/Zoë Müller/Hotend"]
    assert not list((tmp_path / "mnt/c/Users/Zoë Müller/Hotend").iterdir())


def test_a_step_of_makers_starts_through_the_real_lookup(tmp_path, monkeypatch):
    """Nothing stands in for subprocess here, only for runuser itself."""
    said = tmp_path / "said"
    stand_in = tmp_path / "runuser"
    stand_in.write_text(f'#!/bin/sh\nprintf "%s\\n" "$PATH" "$HOME" "$@" > "{said}"\n')
    stand_in.chmod(0o755)
    assert Path(first.RUNUSER).is_absolute()
    monkeypatch.setattr(first, "RUNUSER", str(stand_in))
    first.as_maker(first.System(tmp_path), ["/bin/true", "a b"], "a step")
    assert said.read_text().splitlines() == [
        "/usr/local/bin:/usr/bin:/bin",
        "/home/maker",
        "-u",
        "maker",
        "--",
        "/bin/true",
        "a b",
    ]


def test_an_unexpected_error_is_one_sentence_and_its_traceback_only_for_the_log(
    monkeypatch, capsys
):
    def broken(system, *_args, **_kwargs):
        system.step = "compiling"
        raise OSError(28, "No space left on device")

    monkeypatch.setattr(first.os, "geteuid", lambda: 0)
    monkeypatch.setattr(first, "configure", broken)
    folders = ["--handoff", r"D:\Hotend", "--windows", r"C:\WINDOWS"]
    assert first.main(["configure", *folders]) == 1
    out, err = capsys.readouterr()
    assert err.count("\n") == 1
    assert "stopped at compiling" in err and "No space left on device" in err
    assert "Traceback" in out
    assert all(line.startswith("log: ") for line in out.splitlines())


def test_a_program_that_cannot_be_started_is_a_plain_refusal(tmp_path):
    system = first.System(tmp_path)
    with pytest.raises(first.Refused, match="a step failed: no-such-program cannot be"):
        system.run(["no-such-program"], "a step", env={"PATH": "/usr/bin"})


def test_finish_refuses_a_distribution_setup_did_not_make(tmp_path):
    dist, info = finished_setup(tmp_path)
    (tmp_path / "etc/hotend/install.json").unlink()
    mounts(tmp_path, GOOD_MOUNTS)
    with pytest.raises(first.Refused, match="no Hotend marker"):
        first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")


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
        first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert json.loads((tmp_path / "etc/hotend/install.json").read_text()) == {
        "complete": False
    }
    assert not (tmp_path / "opt/hotend/hotend-payload.json").exists()


def test_finish_refuses_a_handoff_folder_where_a_program_starts(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    dist.programs_start = True
    with pytest.raises(first.Refused, match="starts; it must not"):
        first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert not list((tmp_path / "mnt/c/Users/Zoë Müller/Hotend").iterdir())


def fetches(dist):
    return [c for c in dist.ran if any(str(a).endswith("fetch-slicer.sh") for a in c)]


def test_finish_puts_bambu_studio_in_place_as_roots_and_does_not_fetch_it_twice(
    tmp_path,
):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    (tmp_path / "opt/bambu-studio-02.08.00.01").mkdir(parents=True)
    first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    opt = tmp_path / "opt"
    final = opt / f"bambu-studio-{first.SLICER_VERSION}"
    assert os.readlink(opt / "bambu-studio") == final.name
    assert sorted(p.name for p in opt.iterdir()) == [
        "bambu-studio",
        final.name,
        "hotend",
    ]
    assert (final / "lib").is_symlink()
    # Owners change before the tree moves into place: compare inside the tree.
    roots = {
        "/" + path.split("/tree", 1)[1].lstrip("/")
        for path, uid in dist.owners.items()
        if "/tree" in path and uid == 0
    }
    for path in [final, *final.rglob("*")]:
        inside = "/" + str(path.relative_to(final)).removeprefix(".")
        assert inside.rstrip("/") in {r.rstrip("/") for r in roots}, inside
        if not path.is_symlink():
            assert path.lstat().st_mode & 0o7022 == 0, inside
    assert (final / "AppRun").stat().st_mode & 0o777 == 0o755
    assert (final / "resources/profile.json").stat().st_mode & 0o777 == 0o644
    assert not [p for p in (tmp_path / "home/maker").iterdir()]
    first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert len(fetches(dist)) == 1


def outside_link(tree):
    Distribution.good_tree(tree)
    (tree / "resources/escape").symlink_to("/etc")


@pytest.mark.parametrize(
    ("unpack", "message"),
    [
        (outside_link, "link that leads outside"),
        (None, "fetching Bambu Studio failed"),
        (lambda tree: tree.mkdir(), "AppRun is missing"),
    ],
)
def test_a_refused_bambu_studio_leaves_nothing_and_no_marker(tmp_path, unpack, message):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    dist.unpack = unpack
    with pytest.raises(first.Refused, match=message):
        first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert sorted(p.name for p in (tmp_path / "opt").iterdir()) == ["hotend"]
    assert not [p for p in (tmp_path / "home/maker").iterdir()]
    assert json.loads((tmp_path / "etc/hotend/install.json").read_text()) == {
        "complete": False
    }


def test_leftovers_of_an_interrupted_slicer_install_are_removed(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    opt = tmp_path / "opt"
    (opt / ".bambu-studio-new.k2j4x9/tree").mkdir(parents=True)
    (opt / ".bambu-studio-new.link.42").symlink_to("bambu-studio-01")
    first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="fetch")
    assert not list(opt.glob(".bambu-studio-new.*"))


def test_finish_with_the_slicer_skipped_fetches_nothing_and_finishes(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="skip")
    assert not fetches(dist)
    assert sorted(p.name for p in (tmp_path / "opt").iterdir()) == ["hotend"]
    marker = json.loads((tmp_path / "etc/hotend/install.json").read_text())
    assert marker["complete"] is True


def test_finish_needs_to_be_told_whether_to_fetch_the_slicer(tmp_path):
    with pytest.raises(SystemExit) as stopped:
        first.main(
            [
                "finish",
                "--handoff",
                r"C:\H",
                "--windows",
                r"C:\Windows",
                "--payload-info",
                str(tmp_path / "p.json"),
            ]
        )
    assert stopped.value.code == 2


def test_both_steps_refuse_a_distribution_of_another_release(tmp_path):
    dist, info = finished_setup(tmp_path)
    mounts(tmp_path, GOOD_MOUNTS)
    (tmp_path / "etc/os-release").write_text('NAME="Ubuntu"\nVERSION_ID="26.04"\n')
    message = "built for Ubuntu 24.04, and this distribution is Ubuntu 26.04"
    with pytest.raises(first.Refused, match=message):
        first.configure(dist.system, HANDOFF, WINDOWS)
    with pytest.raises(first.Refused, match=message):
        first.finish(dist.system, HANDOFF, WINDOWS, info, slicer="skip")
    assert json.loads((tmp_path / "etc/hotend/install.json").read_text()) == {
        "complete": False
    }
