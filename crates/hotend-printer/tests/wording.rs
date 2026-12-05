//! No person-visible words advise switching Developer Mode or LAN Only mode on. Where a
//! person can read them (the window's strings, the command line's and the core's messages,
//! the printer profiles' messages), the terms appear only to say that this version of Hotend
//! does not use them, or that Hotend sends the printer no command. Comments and the printer
//! layer's README may keep the terms as facts.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// The repository's root, from this crate's folder.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every file under `dir` whose name ends with one of `ends`.
fn files(dir: &Path, ends: &[&str], found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if !matches!(name, "target" | "node_modules" | "tests" | "dist") {
                files(&path, ends, found);
            }
        } else if ends.iter().any(|end| name.ends_with(end)) {
            found.push(path);
        }
    }
}

/// A line a person never reads: a comment, or a profile's note of where a fact came from.
fn unread(line: &str) -> bool {
    let line = line.trim_start();
    ["//", "/*", "*", "{/*", "#", "source ="]
        .iter()
        .any(|start| line.starts_with(start))
}

/// Whether a line that names a term says only that Hotend does not use it.
fn not_advice(line: &str) -> bool {
    [
        "does not use",
        "sends the printer none",
        "sends the printer no",
    ]
    .iter()
    .any(|fact| line.contains(fact))
}

#[test]
fn no_person_visible_words_advise_switching_developer_mode_or_lan_only_mode_on() {
    let root = repo();
    let mut found = Vec::new();
    files(&root.join("apps/desktop/src"), &[".ts", ".tsx"], &mut found);
    files(
        &root.join("apps/desktop/src-tauri/src"),
        &[".rs"],
        &mut found,
    );
    files(&root.join("crates"), &[".rs"], &mut found);
    files(
        &root.join("crates/hotend-printer/profiles"),
        &[".toml"],
        &mut found,
    );
    assert!(
        found.iter().any(|p| p.ends_with("strings.ts"))
            && found.iter().any(|p| p.ends_with("bambu.toml")),
        "the walk found the window's strings and the profiles"
    );
    let mut advice = Vec::new();
    let mut named = 0;
    for path in &found {
        // This file names the terms to look for them.
        if path.ends_with("wording.rs") {
            continue;
        }
        let text = std::fs::read_to_string(path).unwrap();
        for (number, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            let names = ["developer mode", "lan only", "lan-only"]
                .iter()
                .any(|term| lower.contains(term));
            if !names || unread(line) {
                continue;
            }
            named += 1;
            if !not_advice(&lower) {
                advice.push(format!(
                    "{}:{}: {}",
                    path.display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        advice.is_empty(),
        "person-visible words that read as advice to switch Developer Mode or LAN Only mode on:\n{}",
        advice.join("\n")
    );
    // The delivery list still says, as a fact, what direct control would need.
    assert!(named > 0, "no person-visible line names the terms at all");
}
