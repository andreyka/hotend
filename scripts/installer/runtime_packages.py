#!/usr/bin/env python3
"""Writes the list of Ubuntu packages the installed Hotend needs at run time.

Run by scripts/installer/build-payload.sh on an Ubuntu 24.04 like the one Setup installs.
Every program and shared library of the payload, and of the slicer Setup unpacks, is
asked with `ldd` which libraries it loads; each library that is not shipped with them is
looked up with `dpkg-query -S`, and its package goes on the list, by exact name. A library
that cannot be found, or that no package holds, fails the run. The packages of
packages-extra.txt (what no program links but Hotend needs, each with its reason) are
added.

Usage: runtime_packages.py --out <file> [--slicer <folder>] <file or folder>...
"""

from __future__ import annotations

import argparse
import functools
import os
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ELF = b"\x7fELF"


class Missing(Exception):
    pass


def elf_files(roots: list[Path]) -> list[Path]:
    found = []
    for root in roots:
        paths = [root] if root.is_file() else sorted(root.rglob("*"))
        for path in paths:
            if path.is_file() and not path.is_symlink():
                with path.open("rb") as stream:
                    if stream.read(4) == ELF:
                        found.append(path)
    return found


def loaded(file: Path, library_path: list[Path]) -> tuple[list[Path], list[str]]:
    """The libraries `file` loads, as ldd resolves them, and the names it cannot find."""
    env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LC_ALL": "C"}
    if library_path:
        env["LD_LIBRARY_PATH"] = ":".join(str(p) for p in library_path)
    done = subprocess.run(
        ["ldd", str(file)], env=env, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        if "not a dynamic executable" in done.stdout + done.stderr:
            return [], []
        raise Missing(f"ldd could not read {file}: {done.stderr.strip()[:200]}")
    paths, missing = [], []
    for line in done.stdout.splitlines():
        line = line.strip()
        if "=> not found" in line:
            missing.append(line.split()[0])
        elif "=>" in line:
            target = line.split("=>", 1)[1].split("(", 1)[0].strip()
            if target:
                paths.append(Path(target))
        elif line.startswith("/"):
            paths.append(Path(line.split()[0]))
    return paths, missing


@functools.cache
def package_of(library: Path) -> str | None:
    candidates = [str(library)]
    text = str(library)
    if text.startswith("/usr/lib/"):
        candidates.append(text.removeprefix("/usr"))
    elif text.startswith("/lib"):
        candidates.append("/usr" + text)
    real = str(library.resolve())
    if real not in candidates:
        candidates.append(real)
    for candidate in candidates:
        done = subprocess.run(
            ["dpkg-query", "-S", candidate], capture_output=True, text=True, check=False
        )
        if done.returncode == 0 and done.stdout:
            name = done.stdout.split(":", 1)[0].strip()
            if "," not in name and " " not in name:
                return name
    return None


def needed_packages(
    roots: list[Path], shipped: list[Path], slicer: Path | None
) -> dict[str, set[str]]:
    files = elf_files(roots)
    slicer_libs = [slicer / "bin"] if slicer else []
    if slicer:
        files += elf_files([slicer])
    shipped = [p.resolve() for p in shipped] + ([slicer.resolve()] if slicer else [])
    needs: dict[str, set[str]] = defaultdict(set)
    problems: list[str] = []
    for file in files:
        in_slicer = slicer is not None and file.is_relative_to(slicer)
        libraries, missing = loaded(file, slicer_libs if in_slicer else [])
        problems += [
            f"{file.name} needs {name}, which is not on this computer"
            for name in missing
        ]
        for library in libraries:
            if any(library.resolve().is_relative_to(root) for root in shipped):
                continue
            package = package_of(library)
            if package is None:
                problems.append(f"{file.name} loads {library}, which no package holds")
            else:
                needs[package].add("slicer" if in_slicer else "Hotend")
    if problems:
        raise Missing("\n".join(sorted(set(problems))))
    return needs


def extras(path: Path) -> list[tuple[str, str]]:
    out = []
    for line in path.read_text(encoding="utf-8").splitlines():
        name, _, why = line.partition("#")
        if name.strip():
            out.append((name.strip(), why.strip()))
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--slicer", type=Path)
    parser.add_argument("roots", type=Path, nargs="+")
    args = parser.parse_args(argv)
    try:
        needs = needed_packages(args.roots, args.roots, args.slicer)
    except Missing as error:
        print("runtime_packages: the package list cannot be complete:", file=sys.stderr)
        print(str(error), file=sys.stderr)
        return 1
    lines = [
        "# The Ubuntu packages Setup installs into Hotend's distribution, by exact name.",
        "# Written by scripts/installer/runtime_packages.py from what the programs load.",
    ]
    for name in sorted(needs):
        lines.append(f"{name}  # loaded by {' and '.join(sorted(needs[name]))}")
    for name, why in extras(Path(__file__).with_name("packages-extra.txt")):
        if name not in needs:
            lines.append(f"{name}  # {why}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"runtime_packages: {len(lines) - 2} packages in {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
