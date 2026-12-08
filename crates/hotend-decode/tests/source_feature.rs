//! The openh264-sys2 package carries the codec's source; Hotend never compiles it. Its
//! feature `source` adds the build tools `cc`, `nasm-rs` and `walkdir` to the package's
//! dependencies, so the lock file shows at once whether anything in the workspace turned it
//! on.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

/// The dependency names of each `[[package]]` named `name` in the lock file.
fn locked_dependencies(lock: &str, name: &str) -> Vec<Vec<String>> {
    lock.split("[[package]]")
        .filter(|block| {
            block
                .lines()
                .any(|l| l.trim() == format!("name = \"{name}\""))
        })
        .map(|block| {
            block
                .split_once("dependencies = [")
                .map(|(_, rest)| {
                    rest.split(']')
                        .next()
                        .unwrap_or("")
                        .lines()
                        .map(|l| l.trim().trim_end_matches(',').trim_matches('"'))
                        .filter(|l| !l.is_empty())
                        .map(|l| l.split(' ').next().unwrap_or("").to_owned())
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn the_codec_source_is_never_compiled() {
    let lock =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"))
            .unwrap();
    let packages = locked_dependencies(&lock, "openh264-sys2");
    assert_eq!(packages.len(), 1, "one openh264-sys2 in the lock file");
    let deps = &packages[0];
    for tool in ["cc", "nasm-rs", "walkdir"] {
        assert!(
            !deps.iter().any(|d| d == tool),
            "openh264-sys2 depends on {tool}: its feature `source` is on, which compiles \
             Cisco's codec source; Hotend loads Cisco's own build only"
        );
    }
    assert!(
        deps.iter().any(|d| d == "libloading"),
        "openh264-sys2 loads the library file: {deps:?}"
    );
}

#[test]
fn the_reader_sees_build_tools_when_they_are_there() {
    let lock = "[[package]]\nname = \"openh264-sys2\"\nversion = \"0.9.10\"\n\
                dependencies = [\n \"cc\",\n \"libloading 0.8.9\",\n]\n";
    assert_eq!(
        locked_dependencies(lock, "openh264-sys2"),
        vec![vec!["cc".to_owned(), "libloading".to_owned()]]
    );
}
