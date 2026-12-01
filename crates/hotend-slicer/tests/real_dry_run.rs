//! The dry run of a plan's settings against the profiles of a real Bambu Studio installation:
//! it refuses exactly what the profile reader refuses, key by key and in order, and what the
//! cold reading of the installed values costs.
//!
//! The installation is found as the product finds it: its version is read once with `--help`
//! in the sandbox. After that only the sandboxed profile reader (`hotend-profile-flatten`)
//! runs; the slicer never slices. Marked `ignore`; run with
//!
//! ```text
//! HOTEND_BAMBU_STUDIO=<program> cargo test -p hotend-slicer --test real_dry_run -- --ignored --nocapture --test-threads 1
//! ```
//!
//! A test that finds no Bambu Studio fails. What it prints names codes and keys only, never an
//! installed value.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Instant;

use common::*;
use hotend_settings::model::{Field, Intent, PlateType, Value};
use hotend_settings::{Changes, PrintSettings, RuleBook};
use hotend_slicer::settings_check::SettingsOutcome;
use hotend_slicer::{SYSTEM_PROFILES_ENV, Slicer, SlicerConfig, SlicerKind};

const PRINTER: &str = "bambu-x2d";

/// A slicer configured from the environment, as the application's backend is, with the
/// installed Bambu Studio found. Without one the test fails.
fn slicer() -> Option<Slicer> {
    if !sandbox_ready("real_dry_run") {
        return None;
    }
    let mut config = SlicerConfig::new().unwrap();
    config.system_profiles = std::env::var_os(SYSTEM_PROFILES_ENV)
        .filter(|value| !value.is_empty())
        .map(Into::into);
    let slicer = Slicer::new(config).unwrap();
    let found = slicer
        .detect_kind(SlicerKind::BambuStudio)
        .unwrap()
        .into_iter()
        .any(|installation| !installation.fake);
    assert!(
        found,
        "real_dry_run cannot run: no Bambu Studio was found (set HOTEND_BAMBU_STUDIO)"
    );
    Some(slicer)
}

/// The recipe's piece of PLA on Textured PEI with an intent or as a gauge: the outer wall
/// limit of 60 mm/s.
fn pla_with(intent: Option<Intent>, gauge: bool) -> PrintSettings {
    let mut inputs = inputs_on(
        piece_facts(400.0, 400.0, 60.0, 10.0),
        Changes::none(),
        hotend_settings::inputs::Capabilities::none(),
        PlateType::TexturedPei,
    );
    inputs.intent = intent.map(|value| hotend_settings::inputs::Asked {
        value,
        by: hotend_settings::inputs::Asker::Person,
    });
    inputs.gauge = gauge;
    RuleBook::builtin()
        .unwrap()
        .plan(&inputs)
        .unwrap()
        .settings
        .expect("not blocked")
}

/// The plans: some a real slice takes, some it refuses by construction (normal supports,
/// another angle, motion limits off their plate, an outer wall limit never sliced with).
fn plans() -> Vec<(&'static str, PrintSettings)> {
    vec![
        ("recipe", recipe_settings()),
        ("stock", stock_settings()),
        ("supports", supported_settings()),
        (
            "normal supports",
            supported_settings_asking(Field::SupportsKind, Value::Token("normal")),
        ),
        (
            "angle 40",
            supported_settings_asking(Field::SupportsThreshold, Value::Whole(40)),
        ),
        ("slender textured", slender_settings()),
        ("slender cool", slender_settings_on(PlateType::Cool)),
        (
            "slender high temp",
            slender_settings_on(PlateType::HighTemp),
        ),
        (
            "slender engineering",
            slender_settings_on(PlateType::Engineering),
        ),
        ("best surface", pla_with(Some(Intent::BestSurface), false)),
        ("gauge", pla_with(None, true)),
        ("generic tpu", tpu_settings()),
    ]
}

#[test]
#[ignore = "needs a real Bambu Studio installation"]
fn the_dry_run_refuses_what_the_reader_refuses_on_the_installed_profiles() {
    let Some(slicer) = slicer() else {
        return;
    };
    for (name, settings) in plans() {
        // Unread values are never a check; a profile set read before (another plan on the
        // same profiles) is.
        let before = slicer.check_settings(PRINTER, &settings).unwrap();
        let read = slicer.read_installed(PRINTER, &settings).unwrap();
        assert_eq!(read, before == Some(SettingsOutcome::NotRead), "{name}");
        let Some(SettingsOutcome::Checked { refused, .. }) =
            slicer.check_settings(PRINTER, &settings).unwrap()
        else {
            panic!("{name}: not checked after the reading");
        };
        let real = slicer.reader_refusals(PRINTER, &settings).unwrap().unwrap();
        let dry: Vec<(String, String)> = refused
            .iter()
            .map(|(code, key)| ((*code).to_owned(), key.clone()))
            .collect();
        println!("{name}: refused {dry:?}");
        assert_eq!(dry, real, "{name}");
    }
}

#[test]
#[ignore = "needs a real Bambu Studio installation"]
fn what_the_cold_reading_and_the_warm_check_cost() {
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    for run in 0..3 {
        // A new slicer holds no installed values: every reading is cold.
        let Some(slicer) = slicer() else {
            return;
        };
        for (name, settings) in plans() {
            let started = Instant::now();
            let read = slicer.read_installed(PRINTER, &settings).unwrap();
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            if read {
                cold.push(elapsed);
                println!("run {run} {name}: cold reading {elapsed:.0} ms");
            }
            let started = Instant::now();
            let outcome = slicer.check_settings(PRINTER, &settings).unwrap();
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            assert!(
                matches!(outcome, Some(SettingsOutcome::Checked { .. })),
                "{name}"
            );
            warm.push(elapsed);
        }
    }
    let stats = |list: &mut Vec<f64>| {
        list.sort_by(f64::total_cmp);
        (list[list.len() / 2], list[list.len() - 1], list.len())
    };
    let (cold_median, cold_max, cold_n) = stats(&mut cold);
    let (warm_median, warm_max, warm_n) = stats(&mut warm);
    println!(
        "cold reading: median {cold_median:.0} ms, max {cold_max:.0} ms over {cold_n}; \
         warm check: median {warm_median:.2} ms, max {warm_max:.2} ms over {warm_n}"
    );
}
