"""Hotend's first start inside its WSL distribution: run by Setup as root, never by hand.

Setup runs it in two steps, with the distribution restarted between them so that the new
/etc/wsl.conf and /etc/fstab take effect:

    first_start.py configure --handoff <Windows folder> --windows <Windows folder>
    first_start.py finish    --handoff <Windows folder> --windows <Windows folder> \
                             --payload-info <file>

`configure` upgrades the packages already in the distribution (a plain upgrade, never to
a new Ubuntu release) and installs the runtime packages from Ubuntu's archive
(share/packages.txt),
creates the user `maker` (uid 1000, no password, no sudo), writes /etc/wsl.conf,
/etc/wsl-distribution.conf and Hotend's block of /etc/fstab, creates the two mount points,
and puts the `hotend` command on PATH. `finish` checks that the two folders are mounted as
written and that a program in the hand-off folder does not start, sets the hand-off folder
in maker's settings, compiles the Python files once, and writes the version file and the
marker last: a distribution without the marker's `complete: true` is not a finished
installation. Both steps can run again; each step repeats safely.

Every answer comes as an argument; nothing is asked. The two folders are plain absolute
Windows paths on a drive letter (Setup has already checked that the drive is fixed); they
are checked again here by the same rules as Hotend's hand-off (crates/hotend-printer,
handoff.rs): no control characters, no name Windows forbids, at most 240 characters.
"""

from __future__ import annotations

import argparse
import compileall
import json
import os
import subprocess
import sys
import tempfile
import unicodedata
from dataclasses import dataclass
from pathlib import Path

USER = "maker"
UID = 1000
HOTEND = Path("/opt/hotend")
PYTHON = HOTEND / "lib" / "Hotend" / "python" / "bin" / "python"
MARKER = Path("/etc/hotend/install.json")
FSTAB_BEGIN = "# BEGIN Hotend: written by Hotend's Setup; changed only by it"
FSTAB_END = "# END Hotend"
MAX_WINDOWS_PATH = 240
FORBIDDEN = set('<>:"/\\|?*')
RESERVED = {"CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"}
DIGITS = set("0123456789\u00b9\u00b2\u00b3")

WSL_CONF = """\
# Written by Hotend's Setup. No Windows drive is mounted automatically; /etc/fstab mounts
# C:\\Windows read-only (Hotend starts Bambu Connect's link and Explorer from it) and the
# one hand-off folder. Programs in the hand-off folder do not start; that is a small extra,
# not a wall: Hotend itself acts with the person's rights on Windows and can start
# programs under C:\\Windows, as any Windows program can. Model code runs only in
# Hotend's sandbox, which sees neither folder.
[boot]
systemd = false

[user]
default = maker

[automount]
enabled = false
mountFsTab = true

[interop]
enabled = true
appendWindowsPath = false

[network]
generateResolvConf = true
"""

WSL_DISTRIBUTION_CONF = """\
# Written by Hotend's Setup: no first-start questions in a terminal (Setup asked them),
# and no entries of WSL's own in the Start menu or Windows Terminal.
[shortcut]
enabled = false

[windowsterminal]
enabled = false
"""

HOTEND_COMMAND = """\
#!/bin/sh
# Written by Hotend's Setup: the hotend command with the installed Python environment
# and, when it is installed, the slicer Setup unpacked.
HOTEND_PYTHON=/opt/hotend/lib/Hotend/python/bin/python
export HOTEND_PYTHON
if [ -x /opt/bambu-studio/AppRun ]; then
  HOTEND_BAMBU_STUDIO=/opt/bambu-studio/AppRun
  export HOTEND_BAMBU_STUDIO
fi
exec /opt/hotend/bin/hotend "$@"
"""


class Refused(Exception):
    """An argument or the state of the distribution does not allow the step."""


# ---------------------------------------------------------------- Windows paths


@dataclass(frozen=True)
class WindowsFolder:
    drive: str  # one upper-case letter
    names: tuple[str, ...]

    @property
    def windows(self) -> str:
        return f"{self.drive}:\\" + "\\".join(self.names)

    @property
    def linux(self) -> Path:
        return Path("/mnt", self.drive.lower(), *self.names)

    def fstab_source(self) -> str:
        return fstab_escape(self.windows)

    def fstab_target(self) -> str:
        return fstab_escape(str(self.linux))


def check_name(name: str) -> None:
    """The rules of Hotend's hand-off for one name (handoff.rs, check_windows_name)."""
    if not name:
        raise Refused("a folder name in the path is empty")
    for char in name:
        category = unicodedata.category(char)
        if category in ("Cc", "Cs") or char in FORBIDDEN:
            raise Refused(
                f"the folder name {name[:80]!r} holds a character Windows forbids"
            )
    if name in (".", ".."):
        raise Refused("the path holds `.` or `..`")
    if name.endswith((".", " ")):
        raise Refused(f"the folder name {name[:80]!r} ends with a dot or a space")
    stem = name.split(".", 1)[0].rstrip().upper()
    numbered = stem[:3] in ("COM", "LPT") and len(stem) == 4 and stem[3] in DIGITS
    if stem in RESERVED or numbered:
        raise Refused(
            f"the folder name {name[:80]!r} is a device name Windows reserves"
        )


def windows_folder(text: str) -> WindowsFolder:
    """A plain absolute Windows folder on a drive letter, at least one name below the
    drive: `C:\\Users\\Zoë Müller\\Hotend`. No network or device path, no forward
    slashes, no empty name, no trailing backslash."""
    if not isinstance(text, str) or len(text) < 4:
        raise Refused(
            "the folder must be a full Windows path such as C:\\Users\\you\\Hotend"
        )
    if any(unicodedata.category(char) in ("Cc", "Cs") for char in text):
        raise Refused("the folder's path holds a control character or broken text")
    if len(text.encode("utf-16-le")) // 2 > MAX_WINDOWS_PATH:
        raise Refused(f"the folder's path is longer than {MAX_WINDOWS_PATH} characters")
    letter, colon, backslash, rest = text[0], text[1], text[2], text[3:]
    if not (
        letter.isascii() and letter.isalpha() and colon == ":" and backslash == "\\"
    ):
        raise Refused(
            "the folder must start with a drive letter, a colon and a backslash"
        )
    names = tuple(rest.split("\\"))
    for name in names:
        check_name(name)
    return WindowsFolder(letter.upper(), names)


def fstab_escape(field: str) -> str:
    """A field of /etc/fstab: the characters that would end or change it are written as
    the octal escapes mount reads back (backslash first)."""
    return (
        field.replace("\\", "\\134")
        .replace(" ", "\\040")
        .replace("\t", "\\011")
        .replace("\n", "\\012")
    )


def fstab_block(handoff: WindowsFolder, windows: WindowsFolder) -> str:
    if handoff.drive == windows.drive and (
        handoff.names[: len(windows.names)] == windows.names
        or windows.names[: len(handoff.names)] == handoff.names
    ):
        raise Refused(
            "the hand-off folder cannot be inside the Windows folder or hold it"
        )
    lines = [
        FSTAB_BEGIN,
        f"{windows.fstab_source()} {windows.fstab_target()} drvfs ro,nosuid,nodev 0 0",
        (
            f"{handoff.fstab_source()} {handoff.fstab_target()} drvfs "
            f"rw,noexec,nosuid,nodev,uid={UID},gid={UID} 0 0"
        ),
        FSTAB_END,
    ]
    return "\n".join(lines) + "\n"


def with_block(current: str, block: str) -> str:
    """`current` fstab with Hotend's block replaced (or added at the end); other lines
    are kept as they are."""
    out: list[str] = []
    inside = False
    for line in current.splitlines(keepends=True):
        if line.rstrip("\n") == FSTAB_BEGIN:
            if inside:
                raise Refused("/etc/fstab holds Hotend's block twice")
            inside = True
            continue
        if line.rstrip("\n") == FSTAB_END and inside:
            inside = False
            continue
        if not inside:
            out.append(line)
    if inside:
        raise Refused("/etc/fstab holds the start of Hotend's block but not its end")
    text = "".join(out)
    if text and not text.endswith("\n"):
        text += "\n"
    return text + block


# ---------------------------------------------------------------- the distribution


class System:
    """What a step does to the distribution; the tests give it a root folder of their own
    and a stand-in for the programs it runs."""

    def __init__(self, root: Path = Path("/"), run=None):
        self.root = root
        self._run = run or self._real_run

    def path(self, absolute: Path | str) -> Path:
        return self.root / Path(absolute).relative_to("/")

    @staticmethod
    def _real_run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
        return subprocess.run(command, check=False, **kwargs)

    def run(
        self, command: list[str], what: str, **kwargs
    ) -> subprocess.CompletedProcess:
        done = self._run(command, **kwargs)
        if done.returncode != 0:
            raise Refused(f"{what} failed (exit {done.returncode})")
        return done

    def write(self, absolute: str | Path, text: str, mode: int = 0o644) -> None:
        """Writes a file whole: to a new file beside it, then renamed over it."""
        target = self.path(absolute)
        target.parent.mkdir(parents=True, exist_ok=True)
        handle, temporary = tempfile.mkstemp(
            dir=target.parent, prefix=f".{target.name}."
        )
        try:
            with os.fdopen(handle, "w", encoding="utf-8") as stream:
                stream.write(text)
            os.chmod(temporary, mode)
            os.replace(temporary, target)
        except BaseException:
            Path(temporary).unlink(missing_ok=True)
            raise


def read_packages(system: System) -> list[str]:
    listed = system.path(HOTEND / "share" / "packages.txt").read_text(encoding="utf-8")
    names = [line.split("#", 1)[0].strip() for line in listed.splitlines()]
    names = [name for name in names if name]
    for name in names:
        if not (name[0].isascii() and name[0].isalnum()) or not all(
            c.isascii() and (c.isalnum() or c in "+-.:") for c in name
        ):
            raise Refused(
                f"the package list holds a name that is not a package: {name!r}"
            )
    return names


def install_packages(system: System) -> None:
    packages = read_packages(system)
    env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
    system.run(["apt-get", "update"], "apt-get update", env=env)
    # Nothing else updates this distribution: the packages already in it are upgraded
    # whenever Setup runs (a plain upgrade, never to a new Ubuntu release), keeping the
    # configuration files as they are.
    system.run(
        [
            "apt-get",
            "upgrade",
            "--yes",
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
        ],
        "upgrading the installed packages",
        env=env,
    )
    system.run(
        ["apt-get", "install", "--yes", "--no-install-recommends", "--", *packages],
        "installing the runtime packages",
        env=env,
    )


def ensure_user(system: System) -> None:
    passwd = system.path("/etc/passwd").read_text(encoding="utf-8")
    for line in passwd.splitlines():
        fields = line.split(":")
        if len(fields) < 4:
            continue
        if fields[0] == USER:
            if fields[2] != str(UID):
                raise Refused(f"the user {USER} exists with another number than {UID}")
            break
        if fields[2] == str(UID):
            raise Refused(f"the number {UID} belongs to another user, {fields[0]}")
    else:
        system.run(
            [
                "useradd",
                "--create-home",
                "--uid",
                str(UID),
                "--user-group",
                "--shell",
                "/bin/bash",
                "--comment",
                "Hotend",
                USER,
            ],
            f"creating the user {USER}",
        )
    home = system.path(f"/home/{USER}")
    if home.is_dir():
        os.chmod(home, 0o750)
    sudoers = system.path("/etc/group").read_text(encoding="utf-8")
    for line in sudoers.splitlines():
        name, _, _, members = (line.split(":") + ["", "", ""])[:4]
        if name in ("sudo", "admin") and USER in members.split(","):
            raise Refused(
                f"the user {USER} is in the group {name}; Hotend's user has no sudo"
            )


def make_mount_points(system: System, folders: list[WindowsFolder]) -> None:
    """Creates the mount points in the distribution's own file system. While WSL's
    automatic mounts are still on, /mnt/<drive> shows the Windows drive itself, so the
    folders are made through a private view of / in a mount namespace of their own."""
    if system.root != Path("/"):
        for folder in folders:
            system.path(folder.linux).mkdir(parents=True, exist_ok=True)
        return
    view = Path(tempfile.mkdtemp(prefix="hotend-root-", dir="/run"))
    try:
        script = [str(PYTHON), "-I", str(Path(__file__).resolve()), "mkdirs", str(view)]
        script += [str(f.linux) for f in folders]
        system.run(
            ["unshare", "--mount", "--propagation", "private", "--", *script],
            "creating the mount points",
        )
    finally:
        view.rmdir()


def mkdirs_in_view(view: Path, points: list[str]) -> None:
    """Inside the private mount namespace of make_mount_points."""
    subprocess.run(["mount", "--bind", "/", str(view)], check=True)
    try:
        for point in points:
            if not point.startswith("/mnt/") or ".." in Path(point).parts:
                raise Refused(f"not a mount point under /mnt: {point!r}")
            target = view / point.lstrip("/")
            target.mkdir(parents=True, exist_ok=True)
            os.chmod(target, 0o755)
    finally:
        subprocess.run(["umount", str(view)], check=True)


def configure(system: System, handoff: WindowsFolder, windows: WindowsFolder) -> None:
    block = fstab_block(handoff, windows)
    install_packages(system)
    ensure_user(system)
    system.write("/etc/wsl.conf", WSL_CONF)
    system.write("/etc/wsl-distribution.conf", WSL_DISTRIBUTION_CONF)
    fstab = system.path("/etc/fstab")
    current = fstab.read_text(encoding="utf-8") if fstab.exists() else ""
    system.write("/etc/fstab", with_block(current, block))
    make_mount_points(system, [windows, handoff])
    system.write("/usr/local/bin/hotend", HOTEND_COMMAND, mode=0o755)


# ---------------------------------------------------------------- finish


def mounted(system: System) -> dict[str, list[str]]:
    """The mount points of /proc/self/mounts with their file system type and options."""
    table = system.path("/proc/self/mounts").read_text(encoding="utf-8")
    out = {}
    for line in table.splitlines():
        fields = line.split()
        if len(fields) >= 4:
            point = (
                fields[1].encode().decode("unicode_escape").encode("latin-1").decode()
            )
            out[point] = [fields[2], *fields[3].split(",")]
    return out


def check_mounts(
    system: System, handoff: WindowsFolder, windows: WindowsFolder
) -> None:
    table = mounted(system)
    for folder, needed in (
        (windows, {"ro"}),
        (handoff, {"rw", "noexec", "nosuid", "nodev"}),
    ):
        entry = table.get(str(folder.linux))
        if entry is None:
            raise Refused(f"{folder.windows} is not mounted at {folder.linux}")
        missing = needed - set(entry[1:])
        if missing:
            raise Refused(
                f"{folder.linux} is mounted without {', '.join(sorted(missing))}"
            )
    others = [
        p for p, e in table.items() if e[0] in ("drvfs", "9p") and p.startswith("/mnt/")
    ]
    extra = sorted(set(others) - {str(handoff.linux), str(windows.linux)})
    if extra:
        raise Refused(f"other Windows folders are mounted: {', '.join(extra)}")


def check_no_program_starts(system: System, handoff: WindowsFolder) -> None:
    """A program placed in the hand-off folder must not start."""
    folder = system.path(handoff.linux)
    probe = folder / ".hotend-noexec-check"
    probe.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    try:
        os.chmod(probe, 0o755)
        try:
            done = system._run([str(probe)])
        except PermissionError:
            return
        if done.returncode == 0:
            raise Refused(f"a program in {handoff.windows} starts; it must not")
    finally:
        probe.unlink(missing_ok=True)


def as_maker(system: System, command: list[str], what: str) -> None:
    env = {
        "HOME": f"/home/{USER}",
        "USER": USER,
        "LOGNAME": USER,
        "PATH": "/usr/local/bin:/usr/bin:/bin",
        "LANG": "C.UTF-8",
    }
    system.run(["runuser", "-u", USER, "--", *command], what, env=env)


def finish(
    system: System, handoff: WindowsFolder, windows: WindowsFolder, payload_info: Path
) -> None:
    info = json.loads(payload_info.read_text(encoding="utf-8"))
    if set(info) != {"version", "commit", "serial"} or not isinstance(
        info["serial"], int
    ):
        raise Refused("the payload's version information is not as Setup writes it")
    marker = system.path(MARKER)
    if not marker.exists():
        raise Refused("this distribution has no Hotend marker; Setup did not make it")
    check_mounts(system, handoff, windows)
    check_no_program_starts(system, handoff)
    as_maker(
        system,
        [
            "/usr/local/bin/hotend",
            "settings",
            "set",
            "--handoff-folder",
            str(handoff.linux),
        ],
        "setting the hand-off folder",
    )
    library = system.path(HOTEND / "lib" / "Hotend" / "python" / "lib")
    if library.is_dir() and not compileall.compile_dir(
        str(library),
        quiet=1,
        workers=2,
        ddir=str(HOTEND / "lib" / "Hotend" / "python" / "lib"),
    ):
        raise Refused("compiling the Python files failed")
    system.write(HOTEND / "hotend-payload.json", json.dumps(info, indent=2) + "\n")
    system.write(MARKER, json.dumps({**info, "complete": True}, indent=2) + "\n")


# ---------------------------------------------------------------- command line


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="first_start.py", description=__doc__.split("\n")[0]
    )
    sub = parser.add_subparsers(dest="step", required=True)
    for step in ("configure", "finish"):
        one = sub.add_parser(step)
        one.add_argument("--handoff", required=True)
        one.add_argument("--windows", required=True)
        if step == "finish":
            one.add_argument("--payload-info", type=Path, required=True)
    hidden = sub.add_parser("mkdirs")
    hidden.add_argument("view", type=Path)
    hidden.add_argument("points", nargs="+")
    args = parser.parse_args(argv)
    try:
        if os.geteuid() != 0:
            raise Refused("first_start.py runs as root, started by Setup")
        if args.step == "mkdirs":
            mkdirs_in_view(args.view, args.points)
            return 0
        handoff = windows_folder(args.handoff)
        windows = windows_folder(args.windows)
        system = System()
        if args.step == "configure":
            configure(system, handoff, windows)
        else:
            finish(system, handoff, windows, args.payload_info)
    except Refused as error:
        print(f"Hotend's first start stopped: {error}", file=sys.stderr)
        return 1
    print(f"Hotend's first start: {args.step} done")
    return 0


if __name__ == "__main__":
    sys.exit(main())
