//! External G-code can be inspected offline without ever initializing a project.
#![allow(clippy::unwrap_used)]

use std::{fs, path::Path, process::Command};

fn inspect(file: &Path, data: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_hotend"))
        .arg("--data-dir")
        .arg(data)
        .arg("inspect-gcode")
        .arg(file)
        .arg("--json")
        .output()
        .unwrap()
}

#[test]
fn inspection_is_read_only_and_leaves_unknown_dimensions_unset() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("sample.gcode");
    let data = dir.path().join("unused");
    let source = ";Generated with Cura_SteamEngine 5.13.0\nM83\n;LAYER:0\n;TYPE:WALL-OUTER\nG0 X1 Y2 Z0.2\nG1 X10 E1\n";
    fs::write(&input, source).unwrap();
    let output = inspect(&input, &data);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let row: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["dialect"], "cura");
    assert_eq!(row["layers"], 1);
    assert_eq!(
        row["centerline_bounds_mm"][0],
        serde_json::json!([1.0, 10.0])
    );
    assert!(row["spatial"].is_null());
    assert_eq!(fs::read_to_string(input).unwrap(), source);
    assert!(!data.exists());
}

#[test]
fn unrecognized_and_non_file_inputs_cannot_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("unknown.gcode");
    let data = dir.path().join("unused");
    fs::write(&input, "G1 X100 Y10 E2\n").unwrap();
    assert!(!inspect(&input, &data).status.success());
    // A real header and model moves do not excuse a discontinuous layer sequence.
    fs::write(&input, ";Generated with Cura_SteamEngine 5.13.0\nM83\n;LAYER:0\n;TYPE:WALL-OUTER\nG0 X1 Y2 Z0.2\nG1 X10 E1\n;LAYER:3\nG1 X15 E1\n").unwrap();
    assert!(!inspect(&input, &data).status.success());
    assert!(!inspect(dir.path(), &data).status.success());
    assert!(!data.exists());
}
