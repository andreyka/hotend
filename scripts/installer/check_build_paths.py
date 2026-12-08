#!/usr/bin/env python3
"""Fails when a file of the payload names the computer that built it.

Run by scripts/installer/build-payload.sh on the whole staging folder, binary files
included: every file is read as bytes and searched for each of the given texts (the home
folder of the build, the checkout, the staging folder) and for the bare user name as a
whole word. The names come from the build's environment as arguments; none is written in
any script.

Usage: check_build_paths.py <folder> --text <path>... --word <name>...
Exit 0 when nothing is found; 1 with the files and what each holds.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path


def findings(folder: Path, texts: list[str], words: list[str]) -> list[str]:
    patterns = [re.escape(text.encode()) for text in texts if text]
    patterns += [
        rb"(?<![A-Za-z0-9_.-])" + re.escape(word.encode()) + rb"(?![A-Za-z0-9_-])"
        for word in words
        if word
    ]
    if not patterns:
        raise SystemExit("check_build_paths: nothing to look for")
    search = re.compile(b"|".join(patterns))
    out = []
    for path in sorted(folder.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        hits = search.findall(path.read_bytes())
        if hits:
            out.append(f"{path.relative_to(folder)}: {len(hits)} times")
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("folder", type=Path)
    parser.add_argument("--text", action="append", default=[])
    parser.add_argument("--word", action="append", default=[])
    args = parser.parse_args(argv)
    found = findings(args.folder, args.text, args.word)
    if found:
        print(
            "check_build_paths: these files name the computer of the build:",
            file=sys.stderr,
        )
        for line in found[:50]:
            print(f"  {line}", file=sys.stderr)
        if len(found) > 50:
            print(f"  ... and {len(found) - 50} more", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
