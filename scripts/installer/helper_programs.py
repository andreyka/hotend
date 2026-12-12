#!/usr/bin/env python3
"""The helper programs an installed Hotend needs beside its main programs.

The list is the one Hotend itself uses, `HELPERS` in crates/hotend-sandbox/src/helpers.rs:
this script reads it there, so a helper added to Hotend is also built, licensed and shipped.

Usage:   python3 scripts/installer/helper_programs.py
Prints one line per helper: `<program> <cargo package>`.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[2] / "crates/hotend-sandbox/src/helpers.rs"
# `pub const NAME: Helper = Helper::new("program", "package", …`, over any line breaks.
ENTRY = re.compile(
    r'pub const ([A-Z_]+): Helper\s*=\s*Helper::new\(\s*"([a-z-]+)",\s*"([a-z-]+)"'
)
LIST = re.compile(r"pub const HELPERS: \[Helper; (\d+)\] = \[([A-Z_,\s]+)\];")


def helpers(source: Path = SOURCE) -> list[tuple[str, str]]:
    """`(program, cargo package)` of every helper; ValueError if the list cannot be read."""
    text = source.read_text(encoding="utf-8")
    entries = {name: (program, package) for name, program, package in ENTRY.findall(text)}
    found = LIST.search(text)
    if found is None:
        raise ValueError(f"{source}: no list HELPERS")
    names = [name.strip() for name in found[2].split(",") if name.strip()]
    if len(names) != int(found[1]) or set(names) != set(entries):
        raise ValueError(f"{source}: HELPERS is not the list of the helpers defined there")
    return [entries[name] for name in names]


if __name__ == "__main__":
    try:
        for program, package in helpers():
            print(program, package)
    except (OSError, ValueError) as error:
        sys.exit(f"helper_programs: {error}")
