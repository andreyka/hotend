"""Hotend's first start inside its WSL distribution: run by Setup as root, never by hand.

Setup runs it in two steps, with the distribution restarted between them so that the new
/etc/wsl.conf and /etc/fstab take effect:

    first_start.py configure --handoff <Windows folder> --windows <Windows folder>
    first_start.py finish    --handoff <Windows folder> --windows <Windows folder> \
                             --payload-info <file> --slicer fetch|skip

`configure` upgrades the packages already in the distribution (a plain upgrade, never to
a new Ubuntu release) and installs the runtime packages from Ubuntu's archive
(share/packages.txt),
creates the user `maker` (uid 1000, no password, no sudo), writes /etc/wsl.conf,
/etc/wsl-distribution.conf and Hotend's block of /etc/fstab, creates the two mount points,
and puts the `hotend` command on PATH. `finish` checks that the two folders are mounted as
written and that a program in the hand-off folder does not start, sets the hand-off folder
in maker's settings, puts Bambu Studio in place (below), compiles the Python files once,
and writes the version file and the marker (with the hand-off folder in it) last: a distribution without the marker's `complete: true` is not a finished
installation. Both steps can run again; each step repeats safely.

Both steps first check that the distribution is the Ubuntu release the payload was built
for (its version information says which): the packages it names and the C library its
programs need are that release's.

With `--slicer fetch` (the person pressed for it on Setup's slicer page), Bambu Studio,
the one version pinned here, is downloaded and unpacked by maker
(libexec/fetch-slicer.sh, which never runs the download) into a new empty folder; then, as
root, the tree is moved out of maker's reach, made root's without following links, cleared
of set-user-id bits and of write rights for the group and others, checked that every link
stays inside, and only then moved to /opt/bambu-studio-<version>, with /opt/bambu-studio
pointing at it. A failure anywhere leaves nothing. maker can read and run it, not change
it. When that version is already in place nothing is downloaded. With `--slicer skip` the
distribution is finished without it; Hotend's window then says the slicer is missing, and
Setup offers the page again when it runs again.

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
import shutil
import stat
import subprocess
import sys
import tempfile
import traceback
import unicodedata
from dataclasses import dataclass, replace
from pathlib import Path

USER = "maker"
UID = 1000
HOTEND = Path("/opt/hotend")
PYTHON = HOTEND / "lib" / "Hotend" / "python" / "bin" / "python"
MARKER = Path("/etc/hotend/install.json")
PENDING = Path("/etc/hotend/pending-payload.json")  # written by install-payload.sh
RUN = HOTEND / "libexec" / "run"
SLICER_VERSION = "02.09.01.70"
SLICER_FILE = f"BambuStudio_ubu24-v{SLICER_VERSION}-20261103183404.AppImage"
SLICER_URL = (
    "https://github.com/bambulab/BambuStudio/releases/download/"
    f"v{SLICER_VERSION}/{SLICER_FILE}"
)
SLICER_SIZE = 255822328
SLICER_SHA256 = "668dabb1be53c758189ed6bc89935285dea5e0af46216546b1bafd6882e9aff0"
SLICER_LINK = Path("/opt/bambu-studio")
FSTAB_BEGIN = "# BEGIN Hotend: written by Hotend's Setup; changed only by it"
FSTAB_END = "# END Hotend"
MAX_WINDOWS_PATH = 240
RUNUSER = "/usr/sbin/runuser"
# Where Hotend starts Explorer and Bambu Connect's link from (opener.rs, WSL_WINDOWS_DIR).
# Windows may spell its folder in capitals; names in Linux differ by case, so it is always
# mounted here.
WINDOWS_MOUNT = Path("/mnt/c/Windows")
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
# The command at each start makes maker's private runtime folder, which systemd would
# make: Hotend keeps there which CPUs its jobs use, so that they do not share them.
[boot]
systemd = false
command = /usr/bin/install -d -m 0700 -o maker -g maker /run/user/1000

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
# Written by Hotend's Setup: the hotend command. /opt/hotend/libexec/run decides which
# Python and which slicer it uses, the same way as for the window started from Start.
exec /opt/hotend/libexec/run hotend "$@"
"""


class Refused(Exception):
    """An argument or the state of the distribution does not allow the step."""


# ---------------------------------------------------------------- Windows paths


@dataclass(frozen=True)
class WindowsFolder:
    drive: str  # one upper-case letter
    names: tuple[str, ...]
    mount: Path | None = None  # where it is mounted, if not at its own path

    @property
    def windows(self) -> str:
        return f"{self.drive}:\\" + "\\".join(self.names)

    @property
    def linux(self) -> Path:
        return self.mount or Path("/mnt", self.drive.lower(), *self.names)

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


def system_folder(text: str) -> WindowsFolder:
    """Windows' own folder, mounted where Hotend looks for it however it is spelled."""
    return replace(windows_folder(text), mount=WINDOWS_MOUNT)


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
    inner = [name.casefold() for name in handoff.names]
    outer = [name.casefold() for name in windows.names]
    if handoff.drive == windows.drive and (
        inner[: len(outer)] == outer or outer[: len(inner)] == inner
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


# ---------------------------------------------------------------- the release


def read_payload_info(path: Path) -> dict:
    """The payload's version information, as build-payload.sh writes it."""
    try:
        info = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise Refused(f"the payload's version information cannot be read: {error}")
    if (
        not isinstance(info, dict)
        or set(info) != {"version", "commit", "serial", "release"}
        or not isinstance(info["serial"], int)
        or not isinstance(info["release"], str)
    ):
        raise Refused("the payload's version information is not as Setup writes it")
    return info


def check_release(system: System, info: dict) -> None:
    """The distribution must be the Ubuntu release the payload was built for."""
    found = ""
    release = system.path("/etc/os-release")
    if release.exists():
        for line in release.read_text(encoding="utf-8").splitlines():
            key, _, value = line.partition("=")
            if key == "VERSION_ID":
                found = value.strip().strip('"')
    if found != info["release"]:
        raise Refused(
            f"this Hotend is built for Ubuntu {info['release']}, and this distribution is "
            f"Ubuntu {found or 'of an unknown release'}"
        )


# ---------------------------------------------------------------- the distribution


class System:
    """What a step does to the distribution; the tests give it a root folder of their own
    and a stand-in for the programs it runs."""

    def __init__(self, root: Path = Path("/"), run=None, chown=None):
        self.root = root
        self.step = ""  # the latest step, for the message of an unexpected error
        self._run = run or self._real_run
        self._chown = chown or (
            lambda path, uid, gid: os.chown(path, uid, gid, follow_symlinks=False)
        )

    def chown(self, path: Path, uid: int, gid: int) -> None:
        """Changes the owner of a path itself, never of what a link leads to."""
        self._chown(path, uid, gid)

    def path(self, absolute: Path | str) -> Path:
        return self.root / Path(absolute).relative_to("/")

    @staticmethod
    def _real_run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
        return subprocess.run(command, check=False, **kwargs)

    def run(
        self, command: list[str], what: str, **kwargs
    ) -> subprocess.CompletedProcess:
        # Setup shows the latest "step:" line under its progress bar.
        self.step = what
        print(f"step: {what}", flush=True)
        try:
            done = self._run(command, **kwargs)
        except OSError as error:
            raise Refused(
                f"{what} failed: {command[0]} cannot be started ({error.strerror})"
            ) from error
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
    check_release(system, read_payload_info(system.path(PENDING)))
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
    # By its full path: a program is looked up on the PATH it is given, and maker's has no
    # /usr/sbin.
    system.run([RUNUSER, "-u", USER, "--", *command], what, env=env)


# ---------------------------------------------------------------- the slicer


def slicer_in_place(system: System) -> bool:
    final = system.path(SLICER_LINK.parent / f"bambu-studio-{SLICER_VERSION}")
    link = system.path(SLICER_LINK)
    return (
        link.is_symlink()
        and os.readlink(link) == final.name
        and (final / "AppRun").is_file()
        and os.access(final / "AppRun", os.X_OK)
    )


def seal_tree(system: System, tree: Path) -> None:
    """Makes an unpacked tree root's and unchangeable by others; refuses anything but files,
    folders and links that stay inside it."""
    top = tree.resolve()
    system.chown(top, 0, 0)
    os.chmod(top, 0o755)
    for folder, names, files in os.walk(top, topdown=True, followlinks=False):
        for name in [*names, *files]:
            path = Path(folder) / name
            info = path.lstat()
            system.chown(path, 0, 0)
            if stat.S_ISLNK(info.st_mode):
                target = Path(os.path.realpath(path))
                if not target.is_relative_to(top) or not target.exists():
                    raise Refused(
                        "Bambu Studio's files hold a link that leads outside them"
                    )
                continue
            if not (stat.S_ISREG(info.st_mode) or stat.S_ISDIR(info.st_mode)):
                raise Refused("Bambu Studio's files hold something that is not a file")
            # Readable by all, runnable where the owner could run it, writable by root
            # alone; no set-user-id or set-group-id bit.
            runnable = stat.S_ISDIR(info.st_mode) or info.st_mode & stat.S_IXUSR
            os.chmod(path, 0o755 if runnable else 0o644)


def install_slicer(system: System, url: str = SLICER_URL) -> None:
    """Puts the pinned Bambu Studio at /opt/bambu-studio-<version>; nothing on failure."""
    opt = system.path(SLICER_LINK.parent)
    for leftover in opt.glob(".bambu-studio-new.*"):
        if leftover.is_symlink():
            leftover.unlink()
        else:
            shutil.rmtree(leftover, ignore_errors=True)
    if slicer_in_place(system):
        return
    home = system.path(f"/home/{USER}")
    work = Path(tempfile.mkdtemp(dir=home, prefix=".hotend-slicer."))
    staging = None
    try:
        system.chown(work, UID, UID)
        os.chmod(work, 0o700)
        as_maker(
            system,
            [
                "/bin/bash",
                str(HOTEND / "libexec" / "fetch-slicer.sh"),
                url,
                str(SLICER_SIZE),
                SLICER_SHA256,
                "/" + str(work.relative_to(system.root)),
            ],
            "fetching Bambu Studio",
        )
        tree = work / "tree"
        if tree.is_symlink() or not tree.is_dir():
            raise Refused("fetching Bambu Studio left no unpacked program")
        # Out of maker's reach first: /opt is root's.
        staging = Path(tempfile.mkdtemp(dir=opt, prefix=".bambu-studio-new."))
        os.chmod(staging, 0o700)
        moved = staging / "tree"
        os.rename(tree, moved)
        seal_tree(system, moved)
        for program in ("AppRun", "bin/bambu-studio"):
            path = moved / program
            if path.is_symlink() or not os.access(path, os.X_OK):
                raise Refused(f"Bambu Studio's {program} is missing")
        final = opt / f"bambu-studio-{SLICER_VERSION}"
        if final.is_symlink():
            final.unlink()
        elif final.exists():
            shutil.rmtree(final)
        os.rename(moved, final)
        link = opt / f".bambu-studio-new.link.{os.getpid()}"
        link.unlink(missing_ok=True)
        link.symlink_to(final.name)
        system.chown(link, 0, 0)
        os.replace(link, system.path(SLICER_LINK))
        for older in opt.glob("bambu-studio-*"):
            if older != final and not older.is_symlink() and older.is_dir():
                shutil.rmtree(older)
    finally:
        shutil.rmtree(work, ignore_errors=True)
        if staging is not None:
            shutil.rmtree(staging, ignore_errors=True)


# ---------------------------------------------------------------- finish


def finish(
    system: System,
    handoff: WindowsFolder,
    windows: WindowsFolder,
    payload_info: Path,
    *,
    slicer: str,
) -> None:
    if slicer not in ("fetch", "skip"):
        raise Refused("--slicer is fetch or skip")
    info = read_payload_info(payload_info)
    check_release(system, info)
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
    if slicer == "fetch":
        install_slicer(system)
    library = system.path(HOTEND / "lib" / "Hotend" / "python" / "lib")
    if library.is_dir() and not compileall.compile_dir(
        str(library),
        quiet=1,
        workers=2,
        ddir=str(HOTEND / "lib" / "Hotend" / "python" / "lib"),
    ):
        raise Refused("compiling the Python files failed")
    system.write(HOTEND / "hotend-payload.json", json.dumps(info, indent=2) + "\n")
    # The hand-off folder is kept here too: Setup reads it when its registry key is gone.
    marker_text = {**info, "complete": True, "handoff": handoff.windows}
    system.write(MARKER, json.dumps(marker_text, indent=2) + "\n")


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
            one.add_argument("--slicer", choices=("fetch", "skip"), required=True)
    hidden = sub.add_parser("mkdirs")
    hidden.add_argument("view", type=Path)
    hidden.add_argument("points", nargs="+")
    args = parser.parse_args(argv)
    system = System()
    try:
        if os.geteuid() != 0:
            raise Refused("first_start.py runs as root, started by Setup")
        if args.step == "mkdirs":
            mkdirs_in_view(args.view, args.points)
            return 0
        handoff = windows_folder(args.handoff)
        windows = system_folder(args.windows)
        if args.step == "configure":
            configure(system, handoff, windows)
        else:
            finish(system, handoff, windows, args.payload_info, slicer=args.slicer)
    except Refused as error:
        print(f"Hotend's first start stopped: {error}", file=sys.stderr)
        return 1
    except Exception as error:  # noqa: BLE001
        # Setup writes a "log:" line to its log only, and shows the plain sentence.
        for line in traceback.format_exc().splitlines():
            print(f"log: {line}", flush=True)
        print(
            f"Hotend's first start stopped at {system.step or args.step}, for a reason it "
            f"did not expect: {type(error).__name__}: {error}",
            file=sys.stderr,
        )
        return 1
    print(f"Hotend's first start: {args.step} done")
    return 0


if __name__ == "__main__":
    sys.exit(main())
