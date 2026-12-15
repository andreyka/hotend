"""scripts/installer/collect_licences.py on made-up packages.

What is checked: which Rust crates count as shipped (normal dependencies of the programs,
not build scripts, development dependencies or procedural macros and what only they use);
that a component without a licence file and without an entry in the fallback list fails the
run, and so does an entry that matches nothing; that a fallback's text lands beside a note
saying where it came from; that a library inside a wheel needs a licence of its own; and
that the fallback list cannot name a path.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "installer" / "collect_licences.py"
spec = importlib.util.spec_from_file_location("collect_licences", SCRIPT)
assert spec and spec.loader
collect = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = collect
spec.loader.exec_module(collect)


def crate(
    tmp: Path, name: str, *, files=("LICENSE",), own=False, macro=False, licence="MIT"
):
    folder = tmp / ("ws" if own else "registry") / f"{name}-1.0.0"
    folder.mkdir(parents=True)
    (folder / "Cargo.toml").write_text("[package]\n")
    for file in files:
        (folder / file).write_text(f"{name} licence\n")
    return {
        "id": name,
        "name": name,
        "version": "1.0.0",
        "license": licence,
        "source": None
        if own
        else "registry+https://github.com/rust-lang/crates.io-index",
        "manifest_path": str(folder / "Cargo.toml"),
        "targets": [{"kind": ["proc-macro" if macro else "lib"]}],
    }


def dep(name: str, kind=None):
    return {"pkg": name, "dep_kinds": [{"kind": kind}]}


def metadata(packages, edges):
    return {
        "packages": packages,
        "resolve": {
            "nodes": [{"id": p["id"], "deps": edges.get(p["id"], [])} for p in packages]
        },
    }


def repo_with_licence(tmp: Path) -> Path:
    repo = tmp / "repo"
    repo.mkdir()
    (repo / "LICENSE").write_text("Apache-2.0\n")
    (repo / "NOTICE").write_text("Hotend\n")
    return repo


def roots(tmp):
    return [
        crate(tmp, "hotend-cli", own=True, files=()),
        crate(tmp, "hotend-desktop", own=True, files=()),
        crate(tmp, "hotend-sandbox", own=True, files=()),
        crate(tmp, "hotend-decode", own=True, files=()),
        crate(tmp, "hotend-slicer", own=True, files=()),
    ]


def test_only_crates_linked_into_the_programs_count(tmp_path):
    packages = roots(tmp_path) + [
        crate(tmp_path, "linked"),
        crate(tmp_path, "macro", macro=True),
        crate(tmp_path, "only-the-macro-uses-me"),
        crate(tmp_path, "build-only"),
        crate(tmp_path, "test-only"),
        crate(tmp_path, "linked-through-linked"),
    ]
    edges = {
        "hotend-cli": [
            dep("linked"),
            dep("macro"),
            dep("build-only", "build"),
            dep("test-only", "dev"),
        ],
        "macro": [dep("only-the-macro-uses-me")],
        "linked": [dep("linked-through-linked")],
    }
    names = [c.name for c in collect.rust_components(metadata(packages, edges))]
    assert names == [
        "hotend-cli",
        "hotend-decode",
        "hotend-desktop",
        "hotend-sandbox",
        "hotend-slicer",
        "linked",
        "linked-through-linked",
    ]


def test_the_decode_helper_is_a_shipped_program_whose_crates_count(tmp_path):
    packages = roots(tmp_path) + [
        crate(tmp_path, "decoder-binding"),
        crate(tmp_path, "unrelated"),
    ]
    edges = {"hotend-decode": [dep("decoder-binding")]}
    names = [c.name for c in collect.rust_components(metadata(packages, edges))]
    assert "hotend-decode" in collect.RUST_ROOTS
    assert "decoder-binding" in names and "unrelated" not in names


def test_a_crate_without_a_licence_file_and_without_an_entry_fails_the_run(tmp_path):
    packages = roots(tmp_path) + [crate(tmp_path, "bare", files=(), licence="MIT")]
    components = collect.rust_components(
        metadata(packages, {"hotend-cli": [dep("bare")]})
    )
    out = tmp_path / "out"
    with pytest.raises(
        collect.Incomplete, match=r"rust bare-1\.0\.0: no licence file .*declared: MIT"
    ):
        collect.write_folder(
            out, components, [], [], repo_with_licence(tmp_path), None, tmp_path
        )
    assert not out.exists()


def test_an_entry_that_matches_nothing_fails_the_run(tmp_path):
    components = collect.rust_components(metadata(roots(tmp_path), {}))
    stale = collect.Fallback(
        "rust", "gone", "0.1.0", [{"repo": "LICENSE"}], "was needed once"
    )
    with pytest.raises(collect.Incomplete, match="gone 0.1.0 matches nothing"):
        collect.write_folder(
            tmp_path / "out",
            components,
            [],
            [stale],
            repo_with_licence(tmp_path),
            None,
            tmp_path,
        )


def test_a_fallback_text_lands_with_a_note_saying_where_it_came_from(tmp_path):
    packages = roots(tmp_path) + [
        crate(tmp_path, "bare", files=()),
        crate(tmp_path, "sibling", files=("LICENSE",)),
        crate(tmp_path, "plain", files=("LICENSE-MIT", "COPYRIGHT", "README.md")),
    ]
    edges = {"hotend-cli": [dep("bare"), dep("plain")]}
    components = collect.rust_components(metadata(packages, edges))
    entry = collect.Fallback(
        "rust",
        "bare",
        "1.0.0",
        [{"crate": "sibling-1.0.0"}],
        "same repository and author",
    )
    out = tmp_path / "out"
    repo = repo_with_licence(tmp_path)
    index = collect.write_folder(
        out, components, [], [entry], repo, tmp_path / "registry", tmp_path
    )
    assert (out / "LICENSE").read_text() == "Apache-2.0\n"
    assert (
        out / "rust/bare-1.0.0/from-sibling-1.0.0-LICENSE"
    ).read_text() == "sibling licence\n"
    note = (out / "rust/bare-1.0.0/WHERE-FROM.txt").read_text()
    assert "holds no licence file" in note and "same repository and author" in note
    assert sorted(p.name for p in (out / "rust/plain-1.0.0").iterdir()) == [
        "COPYRIGHT",
        "LICENSE-MIT",
    ]
    # Hotend's own crates are covered by LICENSE and NOTICE at the top and get no line.
    assert [line.split("\t")[1] for line in index if not line.startswith("#")] == [
        "bare",
        "plain",
    ]
    assert all(
        oct(p.stat().st_mode & 0o777) in ("0o644", "0o755") for p in out.rglob("*")
    )


def test_a_fallback_cannot_name_a_path(tmp_path):
    with pytest.raises(collect.Incomplete, match="names a path"):
        collect.resolve_source({"repo": "../secrets"}, tmp_path, None, tmp_path)
    with pytest.raises(collect.Incomplete, match="malformed"):
        collect.resolve_source(
            {"repo": "LICENSE", "common": "MIT"}, tmp_path, None, tmp_path
        )


def wheel(site: Path, name: str, *, licence_file: bool, bundled=(), libs=False):
    info = site / f"{name}-1.0.dist-info"
    info.mkdir(parents=True)
    (info / "METADATA").write_text(
        f"Metadata-Version: 2.4\nName: {name}\nVersion: 1.0\nLicense: MIT\n\nbody\n"
    )
    if licence_file:
        (info / "licenses").mkdir()
        (info / "licenses" / "LICENSE.txt").write_text(f"{name} licence\n")
    record = []
    if bundled:
        (info / "sboms").mkdir()
        components = [{"name": name, "purl": f"pkg:pypi/{name}@1.0"}] + [
            {"name": b, "purl": f"pkg:rpm/almalinux/{b}@1"} for b in bundled
        ]
        (info / "sboms" / "auditwheel.cdx.json").write_text(
            json.dumps({"components": components})
        )
        record.append(f"{name}.libs/lib.so,sha256=x,1")
    if libs:
        (site / f"{name}.libs").mkdir()
    (info / "RECORD").write_text("\n".join(record) + "\n")


def test_a_library_inside_a_wheel_needs_a_licence_of_its_own(tmp_path):
    env = tmp_path / "env"
    site = env / "lib" / "python3.13" / "site-packages"
    wheel(site, "pictures", licence_file=True, bundled=["libpng"], libs=True)
    wheel(site, "numbers", licence_file=True, libs=True)
    components = collect.python_components(env)
    unrecorded = collect.wheels_with_unrecorded_libraries(env)
    assert unrecorded == ["numbers.libs"]
    repo = repo_with_licence(tmp_path)
    with pytest.raises(collect.Incomplete) as caught:
        collect.write_folder(
            tmp_path / "out", components, unrecorded, [], repo, None, tmp_path
        )
    assert "bundled libpng (inside pictures)" in str(caught.value)
    assert "python numbers.libs" in str(caught.value)

    texts = tmp_path / "texts"
    texts.mkdir()
    (texts / "Libpng.txt").write_text("libpng licence\n")
    entries = [
        collect.Fallback(
            "bundled",
            "libpng",
            "",
            [{"text": "Libpng"}],
            "libpng's licence",
            "pictures",
        ),
        collect.Fallback(
            "libs", "numbers.libs", "", [], "numbers' own licence file covers them"
        ),
    ]
    collect.write_folder(
        tmp_path / "out", components, unrecorded, entries, repo, None, texts
    )
    assert (tmp_path / "out/bundled/pictures/libpng/from-texts-Libpng.txt").is_file()
    assert (tmp_path / "out/python/pictures-1.0/licenses/LICENSE.txt").is_file()


def test_the_interpreter_names_the_libraries_built_into_it(tmp_path):
    env = tmp_path / "env"
    (env / "bin").mkdir(parents=True)
    (env / "bin" / "python").symlink_to(sys.executable)
    stdlib = env / "lib" / "python3.13"
    stdlib.mkdir(parents=True)
    (stdlib / "LICENSE.txt").write_text("PSF\n")
    found = {c.name: c for c in collect.runtime_components(env)}
    assert found["CPython"].files == [stdlib / "LICENSE.txt"]
    assert {"OpenSSL", "zlib", "expat"} <= set(found)
    assert all(
        c.ecosystem == "runtime" and not c.files
        for n, c in found.items()
        if n != "CPython"
    )

def test_z3_fallback_matches_the_lock_and_ships_the_upstream_notice(tmp_path):
    import hashlib
    import tomllib

    repo = SCRIPT.parents[2]
    lock = tomllib.loads((repo / "python/uv.lock").read_text("utf-8"))
    (version,) = [p["version"] for p in lock["package"] if p["name"] == "z3-solver"]
    entries = collect.read_fallbacks(SCRIPT.parent / "licence-fallbacks.toml")
    (entry,) = [e for e in entries if e.ecosystem == "python" and e.name == "z3-solver"]
    component = collect.Component("python", "z3-solver", version, "MIT License", None)
    out = tmp_path / "out"
    collect.write_folder(
        out, [component], [], [entry], repo, None, SCRIPT.parent / "licence-texts"
    )
    folder = out / "python" / component.key
    (notice,) = folder.glob("from-*")
    assert "core/LICENSE.txt" in (folder / "WHERE-FROM.txt").read_text("utf-8")
    assert hashlib.sha256(notice.read_bytes()).hexdigest() == (
        "cb070dd81b491334c5df7558731fe5cc8158ffcc757336e579ae4c155cc882fe"
    )
