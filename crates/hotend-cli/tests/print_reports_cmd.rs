//! `hotend print history`, and what a person reports about prints from the command line.
//! The data folder is made here with the core's own store: an invented shell (100 x 60 x 10
//! mm, a guessed camera width of 60 mm under a slide fit), nothing built, nothing printed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn hotend(data: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hotend"));
    command.arg("--data-dir").arg(data).args(args);
    for name in ["HOTEND_DATA_DIR", "HOTEND_SECRETS", "HOTEND_BAMBU_STUDIO"] {
        command.env_remove(name);
    }
    command.output().expect("cannot run hotend")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn json(output: &Output) -> Value {
    assert!(output.status.success(), "{}", text(output));
    serde_json::from_slice(&output.stdout).unwrap()
}

const KEY: [&str; 6] = [
    "--printer",
    "bambu-x2d",
    "--plate",
    "textured-pei",
    "--material",
    "pla-generic",
];

/// The history is shown in fixed words and restarted; an id that is not plain is refused.
#[test]
fn the_sticking_history_is_shown_and_restarted() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let mut show = vec!["print", "history", "show"];
    show.extend(KEY);
    let shown = hotend(data, &show);
    assert!(shown.status.success(), "{}", text(&shown));
    let said = text(&shown);
    assert!(
        said.contains("Sticking history of bambu-x2d, textured-pei, pla-generic:")
            && said.contains("history sets no floor for the sticking level"),
        "{said}"
    );
    let mut reset = vec!["print", "history", "reset"];
    reset.extend(KEY);
    let restarted = hotend(data, &reset);
    assert!(restarted.status.success(), "{}", text(&restarted));
    assert!(
        text(&restarted).contains("starts again now"),
        "{}",
        text(&restarted)
    );
    show.push("--json");
    let history = json(&hotend(data, &show));
    assert_eq!(history["min_level"], 0);
    assert!(history["reset_day"].is_string(), "{history}");
    let refused = hotend(
        data,
        &[
            "print",
            "history",
            "show",
            "--printer",
            "Bambu X2D",
            "--plate",
            "textured-pei",
            "--material",
            "pla-generic",
        ],
    );
    assert!(!refused.status.success());
    assert!(text(&refused).contains("printer: "), "{}", text(&refused));
}
