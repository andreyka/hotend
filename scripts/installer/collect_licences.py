#!/usr/bin/env python3
"""Collects the licence and notice files of everything the installed Hotend ships.

Run by scripts/installer/build-payload.sh; reads only what is already on this computer and
downloads nothing:

- Rust: every crate linked into the shipped programs (`hotend`, `hotend-desktop` and the
  helpers of helper_programs.py), from `cargo metadata` for Linux x86_64. Normal dependencies only:
  build scripts, development dependencies and procedural macros run while building and are
  not part of a program, so they and what only they use are left out. The files come from
  the crate's own folder in cargo's registry.
- Window: every production package of apps/desktop, from `pnpm licenses list --prod`, and
  the build-time packages named in the list below whose code ends up in the window's files.
- Python: every distribution in the shipped environment, from its `*.dist-info` folder; the
  interpreter's own licence and the libraries built into it, as the interpreter itself
  reports them; and every library a wheel carries in its `<name>.libs/` folder, from the
  wheel's own record (`sboms/auditwheel.cdx.json`).

A component whose package holds no licence file needs an entry in
scripts/installer/licence-fallbacks.toml that says where its text is taken from and why
that is the right text. A component with neither, and an entry that matches nothing any
more, fail the run: the folder is complete or there is none.

Out: `<out>/LICENSE` and `<out>/NOTICE` (Hotend's own), one folder per component under
`rust/`, `window/`, `python/`, `runtime/` and `bundled/`, and `INDEX.txt`, one line per
component.
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from helper_programs import helpers  # noqa: E402

# File names that hold a licence or a notice. Matched against the start of the name, any case.
LICENCE_NAME = re.compile(
    r"^(licen[cs]e|copying|notice|unlicense|copyright|patents)", re.IGNORECASE
)
# The shipped programs: the packages whose linked crates are collected.
RUST_ROOTS = tuple(
    dict.fromkeys(["hotend-cli", "hotend-desktop", *(package for _, package in helpers())])
)
TARGET = "x86_64-unknown-linux-gnu"
COMMON_LICENCES = Path("/usr/share/common-licenses")
DEBIAN_DOCS = Path("/usr/share/doc")
# The name of Hotend's own Python distribution (python/pyproject.toml).
OWN_PYTHON = "hotend-python"


class Incomplete(Exception):
    """The folder cannot be complete; the message lists every reason."""


@dataclass
class Component:
    ecosystem: str  # rust, window, python, runtime, bundled
    name: str
    version: str
    licence: str  # as the package declares it; "" when it declares nothing
    folder: Path | None  # where its own files are, when it has a folder
    files: list[Path] = field(default_factory=list)  # licence files found in it
    within: str = ""  # bundled: the wheel that carries it

    @property
    def key(self) -> str:
        return f"{self.name}-{self.version}" if self.version else self.name


def licence_files(folder: Path, recursive: bool = False) -> list[Path]:
    """The licence and notice files directly in `folder` (and below it when `recursive`)."""
    if not folder.is_dir():
        return []
    found: list[Path] = []
    walk = folder.rglob("*") if recursive else folder.iterdir()
    for path in sorted(walk):
        if path.is_file() and not path.is_symlink() and LICENCE_NAME.match(path.name):
            found.append(path)
    return found


# ---------------------------------------------------------------- Rust


def rust_components(
    metadata: dict, roots: tuple[str, ...] = RUST_ROOTS
) -> list[Component]:
    """The crates linked into the programs of `roots`, from `cargo metadata` output."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    start = [p["id"] for p in metadata["packages"] if p["name"] in roots]
    missing_roots = set(roots) - {packages[i]["name"] for i in start}
    if missing_roots:
        raise Incomplete(
            f"cargo metadata has no package {', '.join(sorted(missing_roots))}"
        )

    def proc_macro(package: dict) -> bool:
        return any("proc-macro" in t["kind"] for t in package["targets"])

    seen: set[str] = set()
    stack = list(start)
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if not any(kind["kind"] is None for kind in dep["dep_kinds"]):
                continue
            if proc_macro(packages[dep["pkg"]]):
                continue
            stack.append(dep["pkg"])
    out = []
    for package_id in seen:
        package = packages[package_id]
        folder = Path(package["manifest_path"]).parent
        own = package["source"] is None
        files = [] if own else licence_files(folder)
        if package.get("license_file") and not own:
            named = (folder / package["license_file"]).resolve()
            if named.is_file() and named not in files:
                files.append(named)
        out.append(
            Component(
                "rust",
                package["name"],
                package["version"],
                package.get("license") or "",
                None if own else folder,
                files,
            )
        )
    return sorted(out, key=lambda c: (c.name, c.version))


def own_rust(component: Component) -> bool:
    return component.ecosystem == "rust" and component.folder is None


# ---------------------------------------------------------------- window


def window_components(
    listing: dict, extras: list[dict], everything: dict
) -> list[Component]:
    """The window's packages: `listing` is `pnpm licenses list --prod --json`; `extras` are
    the build-time packages of the list whose code is in the window's files, looked up in
    `everything` (`pnpm licenses list --json`, development packages included)."""

    def entries(source: dict):
        for licence, packages in source.items():
            for package in packages:
                for version, path in zip(
                    package["versions"], package["paths"], strict=True
                ):
                    yield package["name"], version, licence, Path(path)

    out = {}
    for name, version, licence, path in entries(listing):
        out[(name, version)] = Component(
            "window", name, version, licence, path, licence_files(path)
        )
    for extra in extras:
        matches = [e for e in entries(everything) if e[0] == extra["name"]]
        if not matches:
            raise Incomplete(
                f"the build-time window package {extra['name']} is not installed"
            )
        for name, version, licence, path in matches:
            out[(name, version)] = Component(
                "window", name, version, licence, path, licence_files(path)
            )
    return sorted(out.values(), key=lambda c: (c.name, c.version))


# ---------------------------------------------------------------- Python


def site_packages(environment: Path) -> Path:
    found = sorted((environment / "lib").glob("python3*/site-packages"))
    if len(found) != 1:
        raise Incomplete(f"no single site-packages folder in {environment}")
    return found[0]


def metadata_fields(dist_info: Path) -> dict[str, list[str]]:
    text = (dist_info / "METADATA").read_text(encoding="utf-8", errors="replace")
    header = text.split("\n\n", 1)[0]
    fields: dict[str, list[str]] = {}
    for line in header.splitlines():
        if ":" in line and not line.startswith((" ", "\t")):
            key, value = line.split(":", 1)
            fields.setdefault(key.strip(), []).append(value.strip())
    return fields


def python_components(environment: Path) -> list[Component]:
    """The distributions of the environment and the libraries their wheels carry."""
    packages = site_packages(environment)
    out = []
    for dist_info in sorted(packages.glob("*.dist-info")):
        fields = metadata_fields(dist_info)
        name = fields.get("Name", [dist_info.name])[0]
        version = fields.get("Version", [""])[0]
        licence = (fields.get("License-Expression") or fields.get("License") or [""])[0]
        files = licence_files(dist_info, recursive=True)
        files = [f for f in files if "sboms" not in f.relative_to(dist_info).parts]
        out.append(Component("python", name, version, licence, dist_info, files))
        record = dist_info / "sboms" / "auditwheel.cdx.json"
        if record.is_file():
            listed = json.loads(record.read_text(encoding="utf-8"))
            seen = set()
            for part in listed.get("components", []):
                if (
                    not str(part.get("purl", "")).startswith("pkg:pypi/")
                    and part["name"] not in seen
                ):
                    seen.add(part["name"])
                    out.append(
                        Component(
                            "bundled", part["name"], "", "", None, [], within=name
                        )
                    )
    return out


# Asks the shipped interpreter which libraries are built into it. Run with -I and an
# empty environment; it prints one JSON list of [name, version] pairs.
RUNTIME_QUERY = r"""
import json, platform, sys
found = [["CPython", platform.python_version()]]
def add(name, version=""):
    found.append([name, version])
try:
    import ssl
    add("OpenSSL", ssl.OPENSSL_VERSION.split()[1])
except ImportError:
    pass
try:
    import sqlite3
    add("SQLite", sqlite3.sqlite_version)
except ImportError:
    pass
try:
    import zlib
    add("zlib", zlib.ZLIB_RUNTIME_VERSION)
except ImportError:
    pass
try:
    import pyexpat
    add("expat", pyexpat.EXPAT_VERSION.removeprefix("expat_"))
except ImportError:
    pass
try:
    import _decimal
    add("mpdecimal", _decimal.__libmpdec_version__)
except ImportError:
    pass
try:
    import readline
    add("libedit" if "libedit" in (readline.__doc__ or "") or
        readline._READLINE_LIBRARY_VERSION.startswith("EditLine") else "readline")
except ImportError:
    pass
for module, name in (("_ctypes", "libffi"), ("_bz2", "bzip2"), ("_lzma", "xz"),
                     ("_uuid", "libuuid")):
    try:
        __import__(module)
        add(name)
    except ImportError:
        pass
try:
    import curses
    add("ncurses", ".".join(map(str, curses.ncurses_version)))
except ImportError:
    pass
try:
    import tkinter
    add("Tcl/Tk", str(tkinter.TclVersion))
except ImportError:
    pass
print(json.dumps(found))
"""


def runtime_components(environment: Path) -> list[Component]:
    """The interpreter and the libraries built into it. CPython's own licence file comes
    with it; every library needs an entry of the fallback list."""
    python = environment / "bin" / "python"
    done = subprocess.run(
        [str(python), "-I", "-c", RUNTIME_QUERY],
        env={},
        capture_output=True,
        text=True,
        check=False,
    )
    if done.returncode != 0:
        raise Incomplete(
            f"the shipped interpreter did not answer: {done.stderr[-400:]}"
        )
    out = []
    stdlib = sorted((environment / "lib").glob("python3.*/LICENSE.txt"))
    for name, version in json.loads(done.stdout):
        files = list(stdlib) if name == "CPython" else []
        folder = stdlib[0].parent if files else None
        out.append(Component("runtime", name, version, "", folder, files))
    return out


def wheels_with_unrecorded_libraries(environment: Path) -> list[str]:
    """Top-level `<name>.libs` folders whose wheel has no auditwheel record."""
    packages = site_packages(environment)
    recorded = set()
    for record in packages.glob("*.dist-info/sboms/auditwheel.cdx.json"):
        for line in (
            (record.parent.parent / "RECORD").read_text(encoding="utf-8").splitlines()
        ):
            top = line.split("/", 1)[0]
            if top.endswith(".libs"):
                recorded.add(top)
    return sorted(p.name for p in packages.glob("*.libs") if p.name not in recorded)


# ---------------------------------------------------------------- fallbacks


@dataclass
class Fallback:
    ecosystem: str
    name: str
    version: str
    sources: list[dict]
    note: str
    within: str = ""
    used: bool = False


def read_fallbacks(path: Path) -> list[Fallback]:
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    out = []
    for ecosystem in ("rust", "window", "python", "runtime", "bundled", "libs"):
        for entry in data.get(ecosystem, []):
            unknown = set(entry) - {"name", "version", "sources", "note", "within"}
            if unknown or not entry.get("note") or "name" not in entry:
                raise Incomplete(
                    f"{path}: a [[{ecosystem}]] entry is malformed: {entry}"
                )
            out.append(
                Fallback(
                    ecosystem,
                    entry["name"],
                    entry.get("version", ""),
                    entry.get("sources", []),
                    entry["note"],
                    entry.get("within", ""),
                )
            )
    return out


def resolve_source(
    source: dict, repo: Path, registry: Path | None, texts: Path
) -> Path:
    """The file one fallback source names; it must exist."""
    kinds = {"crate", "common", "debian", "repo", "text"} & set(source)
    if len(kinds) != 1 or set(source) - kinds - {"file"}:
        raise Incomplete(f"a fallback source is malformed: {source}")
    kind = kinds.pop()
    value = source[kind]
    if "/" in value or value.startswith("."):
        raise Incomplete(f"a fallback source names a path, not a name: {source}")
    if kind == "crate":
        if registry is None:
            raise Incomplete("no cargo registry folder to take a crate's file from")
        path = registry / value / source.get("file", "LICENSE")
    elif kind == "common":
        path = COMMON_LICENCES / value
    elif kind == "debian":
        path = DEBIAN_DOCS / value / "copyright"
    elif kind == "repo":
        path = repo / value
    else:
        path = texts / f"{value}.txt"
    if not path.is_file():
        raise Incomplete(
            f"the fallback source {source} is not on this computer ({path})"
        )
    return path


# ---------------------------------------------------------------- the folder


def write_folder(
    out: Path,
    components: list[Component],
    unrecorded_libs: list[str],
    fallbacks: list[Fallback],
    repo: Path,
    registry: Path | None,
    texts: Path,
) -> list[str]:
    """Writes the folder; returns the index lines. Raises Incomplete with every gap."""
    problems: list[str] = []

    def fallback_for(
        ecosystem: str, name: str, version: str, within: str = ""
    ) -> Fallback | None:
        for entry in fallbacks:
            if (
                entry.ecosystem == ecosystem
                and entry.name == name
                and entry.version == version
                and entry.within == within
            ):
                entry.used = True
                return entry
        return None

    plan: list[tuple[Component, list[Path], Fallback | None]] = []
    for component in components:
        if own_rust(component) or (
            component.ecosystem == "python" and component.name == OWN_PYTHON
        ):
            continue
        entry = fallback_for(
            component.ecosystem, component.name, component.version, component.within
        )
        sources: list[Path] = []
        if entry is not None:
            try:
                sources = [
                    resolve_source(s, repo, registry, texts) for s in entry.sources
                ]
            except Incomplete as error:
                problems.append(f"{component.ecosystem} {component.key}: {error}")
                continue
            if not sources:
                problems.append(
                    f"{component.ecosystem} {component.key}: its entry names no source"
                )
                continue
        if not component.files and not sources:
            where = f" (inside {component.within})" if component.within else ""
            problems.append(
                f"{component.ecosystem} {component.key}{where}: no licence file in its package "
                f"and no entry in the fallback list (declared: {component.licence or 'nothing'})"
            )
            continue
        plan.append((component, sources, entry))
    for libs in unrecorded_libs:
        if fallback_for("libs", libs, "") is None:
            problems.append(
                f"python {libs}: carries libraries without a record of what they are, and the "
                "fallback list does not say which licence file covers them"
            )
    for entry in fallbacks:
        if not entry.used:
            where = f" inside {entry.within}" if entry.within else ""
            problems.append(
                f"fallback list: the [[{entry.ecosystem}]] entry {entry.name} {entry.version}"
                f"{where} matches nothing that is shipped; remove it"
            )
    if problems:
        raise Incomplete("\n".join(problems))

    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    for own in ("LICENSE", "NOTICE"):
        shutil.copyfile(repo / own, out / own)
    index = [
        "# Every component Hotend ships, one per line: where its files are in this folder,",
        "# the component, its version, and the licence its package declares.",
        "# Hotend's own code (the Rust crates and the Python package hotend_python) is under",
        "# LICENSE and NOTICE at the top of this folder.",
    ]
    for component, sources, entry in plan:
        if component.ecosystem == "bundled":
            target = out / "bundled" / safe(component.within) / safe(component.name)
        else:
            target = out / component.ecosystem / safe(component.key)
        target.mkdir(parents=True, exist_ok=True)
        for path in component.files:
            relative = (
                path.relative_to(component.folder)
                if component.folder
                else Path(path.name)
            )
            copy_into(path, target / relative)
        if entry is not None:
            for path in sources:
                copy_into(path, target / f"from-{source_label(path)}")
            (target / "WHERE-FROM.txt").write_text(
                f"{component.name} {component.version}".rstrip()
                + (
                    f", carried by the {component.within} wheel"
                    if component.within
                    else ""
                )
                + ".\n"
                + ("Its package holds no licence file. " if not component.files else "")
                + f"Hotend's payload builder added the files named from-*: {entry.note}\n",
                encoding="utf-8",
            )
        index.append(
            "\t".join(
                [
                    str(target.relative_to(out)),
                    component.name,
                    component.version or "-",
                    component.licence or "-",
                ]
            )
        )
    (out / "INDEX.txt").write_text("\n".join(index) + "\n", encoding="utf-8")
    for path in out.rglob("*"):
        path.chmod(0o755 if path.is_dir() else 0o644)
    return index


def safe(name: str) -> str:
    cleaned = re.sub(r"[^A-Za-z0-9._+-]", "_", name)
    if cleaned in ("", ".", ".."):
        raise Incomplete(f"a component name cannot be a folder name: {name!r}")
    return cleaned


def source_label(path: Path) -> str:
    if path.is_relative_to(DEBIAN_DOCS):
        return f"debian-{path.parent.name}-copyright"
    if path.is_relative_to(COMMON_LICENCES):
        return f"common-licence-{path.name}"
    return f"{path.parent.name}-{path.name}"


def copy_into(source: Path, target: Path) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)


# ---------------------------------------------------------------- command line


def run_json(command: list[str], cwd: Path) -> dict:
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        raise Incomplete(f"{' '.join(command)} failed: {done.stderr.strip()[-800:]}")
    return json.loads(done.stdout)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--python-env", type=Path, help="the shipped Python environment"
    )
    args = parser.parse_args(argv)
    repo = args.repo.resolve()
    here = repo / "scripts" / "installer"
    try:
        fallbacks = read_fallbacks(here / "licence-fallbacks.toml")
        metadata = run_json(
            [
                "cargo",
                "metadata",
                "--format-version",
                "1",
                "--locked",
                "--offline",
                "--filter-platform",
                TARGET,
            ],
            repo,
        )
        components = rust_components(metadata)
        registries = {
            c.folder.parent
            for c in components
            if c.folder is not None and "registry" in c.folder.parts
        }
        if len(registries) > 1:
            raise Incomplete(
                f"crates come from more than one registry folder: {registries}"
            )
        registry = registries.pop() if registries else None
        desktop = repo / "apps" / "desktop"
        listing = run_json(["pnpm", "licenses", "list", "--prod", "--json"], desktop)
        everything = run_json(["pnpm", "licenses", "list", "--json"], desktop)
        extras = tomllib.loads(
            (here / "licence-fallbacks.toml").read_text("utf-8")
        ).get("window_build", [])
        components += window_components(listing, extras, everything)
        unrecorded: list[str] = []
        if args.python_env:
            components += python_components(args.python_env)
            components += runtime_components(args.python_env)
            unrecorded = wheels_with_unrecorded_libraries(args.python_env)
        index = write_folder(
            args.out,
            components,
            unrecorded,
            fallbacks,
            repo,
            registry,
            here / "licence-texts",
        )
    except Incomplete as error:
        print("collect_licences: the licences folder is incomplete:", file=sys.stderr)
        print(str(error), file=sys.stderr)
        return 1
    print(f"collect_licences: {len(index) - 4} components in {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
