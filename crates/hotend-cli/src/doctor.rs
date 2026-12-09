//! `hotend doctor`: what this machine has, what is missing and how to fix it.
//!
//! The report itself is made by [`hotend_core::doctor`], the same data the app shows. This
//! module adds the one thing only the command line has, the stand-in slicer next to the
//! program, and prints the report as a table or as JSON. Exit code 1 means a hard
//! requirement is missing: a usable sandbox, the Python environment, or a self-test (the
//! engine builds a part and a scripted agent calls a tool, both inside the sandbox).

use std::sync::Arc;

use hotend_core::{
    DoctorCheck, DoctorOptions, DoctorReport, DoctorStatus, SliceBackend, doctor as core_doctor,
};
use hotend_slicer::{CoreSliceBackend, SlicerConfig};

use crate::error::CliError;
use crate::{render, table};

fn word(status: DoctorStatus) -> &'static str {
    match status {
        DoctorStatus::Ok => "ok",
        DoctorStatus::Warn => "warn",
        DoctorStatus::Fail => "FAIL",
        DoctorStatus::Skipped => "skipped",
        DoctorStatus::Info => "-",
    }
}

/// The row for Hotend's own stand-in slicer, placed after the installed slicers.
///
/// It is a tool for building Hotend: an installed Hotend has none, and no row about it.
fn stand_in_row(
    found: Option<std::path::PathBuf>,
    installed_by_setup: bool,
) -> Option<DoctorCheck> {
    Some(match found {
        None if installed_by_setup => return None,
        Some(path) => DoctorCheck::new(
            "slicer.fake",
            "slicer: stand-in",
            DoctorStatus::Info,
            format!(
                "{} (used by `hotend demo` and `hotend slice --fake`; estimates only, \
                 output not printable)",
                path.display()
            ),
        ),
        None => DoctorCheck::new(
            "slicer.fake",
            "slicer: stand-in",
            DoctorStatus::Warn,
            "not found",
        )
        .fix("build it with `cargo build --workspace`; `hotend demo` needs it"),
    })
}

/// The row for the device folder of the data directory, read where it is; nothing is
/// created when there is none.
fn devices_row(data_dir: Option<&std::path::Path>) -> Option<DoctorCheck> {
    let root = hotend_core::paths::DataDir::locate(data_dir).ok()?;
    Some(hotend_core::devices::DeviceFolder::of_data_dir(&root).doctor_check())
}

pub async fn run(as_json: bool, data_dir: Option<std::path::PathBuf>) -> Result<(), CliError> {
    let slicers = SlicerConfig::new()
        .ok()
        .map(|config| Arc::new(CoreSliceBackend::from_config(config)) as Arc<dyn SliceBackend>);
    let mut report = core_doctor::report(DoctorOptions {
        slicers,
        skip_self_tests: false,
    })
    .await;
    let after_slicers = report
        .checks
        .iter()
        .rposition(|check| check.id.starts_with("slicer"))
        .map_or(report.checks.len(), |index| index + 1);
    let stand_in = stand_in_row(
        hotend_slicer::fake::locate(),
        hotend_core::runtime::installed_by_setup(),
    );
    if let Some(row) = stand_in {
        report.checks.insert(after_slicers, row);
    }
    report.checks.extend(devices_row(data_dir.as_deref()));

    if as_json {
        let text = serde_json::to_string_pretty(&report)
            .map_err(|error| CliError::failed(error.to_string()))?;
        println!("{text}");
    } else {
        print_report(&report);
    }
    if report.ok {
        Ok(())
    } else {
        Err(CliError::Reported)
    }
}

fn bullet(text: &str) {
    println!(
        "{}",
        render::indented(&render::clean(text), "    ").replacen("    ", "  - ", 1)
    );
}

/// `hotend demo` slices with the stand-in, so it is named only where that is.
fn demo_hint(report: &DoctorReport) -> &'static str {
    if report.checks.iter().any(|check| check.id == "slicer.fake") {
        " Try `hotend demo`."
    } else {
        ""
    }
}

fn print_report(report: &DoctorReport) {
    let build = if report.debug_build {
        "debug"
    } else {
        "release"
    };
    println!("hotend {} ({build} build)\n", report.hotend);
    let rows: Vec<Vec<String>> = report
        .checks
        .iter()
        .map(|check| {
            vec![
                check.label.clone(),
                word(check.status).to_owned(),
                render::clean(&check.detail),
            ]
        })
        .collect();
    print!(
        "{}",
        table::render_wrapped(&["check", "status", "detail"], &rows, render::WIDTH + 14)
    );

    if let Some(limitations) = report
        .sandbox
        .as_ref()
        .map(|probe| &probe.limitations)
        .filter(|l| !l.is_empty())
    {
        println!("\nSandbox limitations on this machine:");
        for limitation in limitations {
            bullet(limitation);
        }
    }
    let hard = |check: &&DoctorCheck| check.required && check.status == DoctorStatus::Fail;
    let advice: Vec<&DoctorCheck> = report
        .checks
        .iter()
        .filter(|check| check.fix.is_some() && !hard(check))
        .collect();
    if !advice.is_empty() {
        println!("\nOptional, to get more:");
        for check in advice {
            bullet(&format!(
                "{}: {}",
                check.label.trim(),
                check.fix.as_deref().unwrap_or("")
            ));
        }
    }
    let missing: Vec<&DoctorCheck> = report.checks.iter().filter(hard).collect();
    if missing.is_empty() {
        println!("\nAll hard requirements are met.{}", demo_hint(report));
    } else {
        println!("\n{} hard requirement(s) missing:", missing.len());
        for check in missing {
            let fix = check.fix.as_deref().unwrap_or("see the detail above");
            bullet(&format!("{}: {fix}", check.label.trim()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_required_check_is_shown_as_a_hard_failure() {
        assert_eq!(word(DoctorStatus::Fail), "FAIL");
        assert_eq!(word(DoctorStatus::Info), "-");
        // A checkout hears how to build the stand-in; an installed Hotend hears nothing.
        let row = stand_in_row(None, false);
        assert!(
            row.is_some_and(|row| {
                row.id == "slicer.fake" && !row.required && row.fix.is_some()
            })
        );
        assert!(stand_in_row(None, true).is_none());
        assert!(stand_in_row(Some("/x/hotend-fake-slicer".into()), true).is_some());
    }
}
