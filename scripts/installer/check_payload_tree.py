#!/usr/bin/env python3
"""Fails when the payload's staging folder holds anything an installation must not get.

Run by scripts/installer/build-payload.sh before packing. Allowed are regular files,
folders and symbolic links, nothing else; no set-user-id or set-group-id bit; nothing
writable by the group or by others; and every symbolic link resolves to a file or folder
inside the staging folder. install-payload.sh then relies on the archive's pinned SHA-256.

Usage: check_payload_tree.py <folder>
"""

from __future__ import annotations

import os
import stat
import sys
from pathlib import Path


def problems(folder: Path) -> list[str]:
    root = folder.resolve()
    out = []
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        info = path.lstat()
        mode = info.st_mode
        if stat.S_ISLNK(mode):
            target = Path(os.path.realpath(path))
            if not target.is_relative_to(root) or not target.exists():
                out.append(
                    f"{relative}: a link that does not lead to a file inside the payload"
                )
            continue
        if not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
            out.append(f"{relative}: neither a file, a folder nor a link")
        if mode & (stat.S_ISUID | stat.S_ISGID):
            out.append(f"{relative}: has a set-user-id or set-group-id bit")
        if mode & (stat.S_IWGRP | stat.S_IWOTH):
            out.append(f"{relative}: writable by the group or by others")
    return out


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("usage: check_payload_tree.py <folder>", file=sys.stderr)
        return 2
    found = problems(Path(args[0]))
    if found:
        print("check_payload_tree: the payload cannot be packed:", file=sys.stderr)
        for line in found[:50]:
            print(f"  {line}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
