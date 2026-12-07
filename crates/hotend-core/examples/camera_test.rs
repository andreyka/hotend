//! The camera test: a receive-only look at the camera ports of the printer linked in
//! Hotend's data folder (`hotend_core::camera_test`). Run by hand, by the person whose
//! printer it is, in the shell Hotend starts from (the same `HOTEND_DATA_DIR`,
//! `HOTEND_CONFIG_DIR`, `HOTEND_SECRETS` and `HOTEND_SECRETS_FILE`):
//!
//! ```text
//! cargo run -p hotend-core --features camera-test --example camera_test -- [--keep DIR]
//! ```
//!
//! It prints plain lines; they name no address, serial, access code or fingerprint.

use std::path::PathBuf;
use std::process::ExitCode;

use hotend_core::SecretBackend;
use hotend_core::camera_test::{CameraTestOptions, run};

const USAGE: &str = "usage: camera_test [--keep DIR] [--data-dir DIR] [--config-dir DIR]";

fn main() -> ExitCode {
    let mut options = CameraTestOptions {
        secrets: SecretBackend::from_env(),
        ..CameraTestOptions::default()
    };
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let slot = match arg.to_str() {
            Some("--keep") => &mut options.keep_dir,
            Some("--data-dir") => &mut options.data_dir,
            Some("--config-dir") => &mut options.config_dir,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        };
        let Some(value) = args.next() else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        *slot = Some(PathBuf::from(value));
    }
    match run(options) {
        Ok(report) => {
            for line in report.lines() {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("camera test: {why}");
            ExitCode::FAILURE
        }
    }
}
