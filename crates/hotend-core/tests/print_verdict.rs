//! The print verdict a build carries is the plan `plan show` gives: with a plate chosen, that
//! plate's plan and nothing else (blocked or not); with none chosen, the first plate that plans.
//!
//! The equality over every sample model and every recipe that builds at its defaults is slow
//! (two builds and a preparation per model) and ignored: `cargo test -p hotend-core --test
//! print_verdict -- --ignored` (a step of scripts/test-all.sh). Needs `python/.venv`; no
//! model request, no slicer.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use hotend_core::engine::MaterialContext;
use hotend_core::modeling::{Printability, SlicerCheck, Supports, VerdictRow, VerdictStatus};
use hotend_core::{BuildReport, CoreConfig};
use serde_json::{Value, json};

/// A build of the plain block in `material` with `plate` chosen, and the plan `plan show`
/// gives for it: the verdict as the app gets it, and the plan of the same version.
async fn verdict_on(
    test: &str,
    material: MaterialContext,
    slot: &str,
    plate: &str,
) -> Option<(Printability, hotend_core::PrintPlanView)> {
    let t = common::open_core(test, CoreConfig::default()).await?;
    let core = &t.core;
    let mut settings = core.settings_get().await.unwrap();
    settings.material = material;
    settings.spool.slot = slot.into();
    settings.plate_type = Some(plate.into());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("block").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    core.prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    let shown = core
        .print_plan_get(&project.id, None, Some(1))
        .await
        .unwrap();
    Some((built.printability.unwrap(), shown))
}

fn tpu() -> MaterialContext {
    MaterialContext {
        id: "tpu-generic".into(),
        family: "TPU".into(),
        density_g_cm3: None,
        max_overhang_deg: None,
    }
}

fn pla() -> MaterialContext {
    MaterialContext {
        id: "pla-generic".into(),
        family: "PLA".into(),
        density_g_cm3: None,
        max_overhang_deg: None,
    }
}

/// A chosen plate that `plan show` blocks is the verdict's plate, blocked with the same code,
/// never another plate assumed; the plate that works is named.
async fn chosen_and_blocked(test: &str, plate: &str, code: &str) {
    let Some((verdict, shown)) = verdict_on(test, tpu(), "external_main", plate).await else {
        return;
    };
    assert_eq!(verdict.status, VerdictStatus::Blocked, "{verdict:?}");
    assert_eq!(verdict.plate_type.as_deref(), Some(plate));
    assert!(!verdict.assumed);
    assert_eq!(
        verdict.blocked.as_ref().map(|b| b.code.as_str()),
        Some(code)
    );
    assert_eq!(
        shown.blocked.as_ref().map(|b| b.code.as_str()),
        Some(code),
        "plan show"
    );
    assert_eq!(verdict.plan_sha256.as_deref(), Some(shown.sha256.as_str()));
    assert!(verdict.plate.is_none());
    assert_eq!(verdict.works_on.as_deref(), Some("textured-pei"));
}

#[tokio::test]
async fn generic_tpu_with_the_cool_plate_chosen_is_blocked_there() {
    chosen_and_blocked(
        "generic_tpu_with_the_cool_plate_chosen_is_blocked_there",
        "cool",
        "plate_material_conflict",
    )
    .await;
}

#[tokio::test]
async fn generic_tpu_with_the_high_temp_plate_chosen_is_blocked_there() {
    chosen_and_blocked(
        "generic_tpu_with_the_high_temp_plate_chosen_is_blocked_there",
        "high-temp",
        "plate_unmeasured_for_material",
    )
    .await;
}

#[tokio::test]
async fn a_chosen_plate_that_plans_is_the_verdicts_plate() {
    let test = "a_chosen_plate_that_plans_is_the_verdicts_plate";
    let Some((verdict, shown)) = verdict_on(test, pla(), "1", "cool").await else {
        return;
    };
    assert_eq!(verdict.status, VerdictStatus::Planned, "{verdict:?}");
    assert_eq!(verdict.plate_type.as_deref(), Some("cool"));
    assert!(!verdict.assumed);
    assert!(shown.blocked.is_none());
    assert_eq!(verdict.plan_sha256.as_deref(), Some(shown.sha256.as_str()));
    assert!(verdict.blocked.is_none() && verdict.works_on.is_none());
}

/// A slicer backend whose only skill is the dry run: nothing read until `read_installed`,
/// which takes `delay`, then every check passes. It slices nothing.
struct DelayedReader {
    delay: std::time::Duration,
    read: std::sync::atomic::AtomicBool,
}

impl hotend_core::SliceBackend for DelayedReader {
    fn slice(
        &self,
        _request: hotend_core::SliceRequest,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<hotend_core::SliceSummary, hotend_core::SliceError>,
    > {
        Box::pin(async { Err(hotend_core::SliceError::NotConfigured) })
    }

    fn check_settings(
        &self,
        _request: hotend_core::SettingsCheck,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<hotend_core::SettingsAnswer, hotend_core::SliceError>,
    > {
        Box::pin(async {
            Ok(if self.read.load(std::sync::atomic::Ordering::SeqCst) {
                hotend_core::SettingsAnswer::Checked {
                    refused: Vec::new(),
                }
            } else {
                hotend_core::SettingsAnswer::NotRead
            })
        })
    }

    fn read_installed(
        &self,
        _request: hotend_core::SettingsCheck,
    ) -> futures_util::future::BoxFuture<'_, Result<bool, hotend_core::SliceError>> {
        Box::pin(async {
            tokio::time::sleep(self.delay).await;
            self.read.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(true)
        })
    }
}

/// Two builds of the plain block with `delay` for the reading and `wait` for the verdict's
/// wait: the slicer checks of both, and whether the timeline holds the reading's step.
async fn two_builds(
    test: &str,
    delay_ms: u64,
    wait_ms: u64,
) -> Option<(SlicerCheck, SlicerCheck, bool)> {
    let config = CoreConfig {
        verdict: hotend_core::modeling::VerdictOptions {
            settings_read_wait: std::time::Duration::from_millis(wait_ms),
            ..Default::default()
        },
        ..CoreConfig::default()
    };
    let t = common::open_core(test, config).await?;
    let core = &t.core;
    core.set_slice_backend(std::sync::Arc::new(DelayedReader {
        delay: std::time::Duration::from_millis(delay_ms),
        read: std::sync::atomic::AtomicBool::new(false),
    }));
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("block").await.unwrap();
    let check = || async {
        let built = core
            .model_build(
                &project.id,
                None,
                &common::model("plain_block.py"),
                Default::default(),
                "",
            )
            .await
            .unwrap();
        let verdict = built.printability.unwrap();
        assert_eq!(verdict.status, VerdictStatus::Planned, "{verdict:?}");
        verdict.slicer_check
    };
    let first = check().await;
    // The reading carries on after a verdict that did not wait for it: its step is awaited
    // (at most 30 s), so that the second build finds it read.
    let mut step = false;
    for _ in 0..600 {
        let timeline = core.timeline_get(&project.id).await.unwrap();
        step = timeline.rows.iter().any(|row| {
            row.kind == hotend_core::store::StepKind::Plan && row.name == "settings_read" && row.ok
        });
        if step {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let second = check().await;
    Some((first, second, step))
}

/// The product waits 300 ms; the tests below set their own wait, so the machine's load never
/// decides them.
#[test]
fn the_verdict_waits_300_ms_for_a_reading_by_default() {
    assert_eq!(
        CoreConfig::default().verdict.settings_read_wait,
        std::time::Duration::from_millis(300)
    );
    assert_eq!(
        hotend_core::modeling::VerdictOptions::default(),
        CoreConfig::default().verdict
    );
}

#[tokio::test]
async fn a_reading_within_the_wait_makes_the_first_verdict_checked() {
    let Some((first, second, step)) = two_builds(
        "a_reading_within_the_wait_makes_the_first_verdict_checked",
        40,
        30_000,
    )
    .await
    else {
        return;
    };
    assert_eq!(
        first,
        SlicerCheck::Checked {
            refused: Vec::new()
        }
    );
    assert_eq!(
        second,
        SlicerCheck::Checked {
            refused: Vec::new()
        }
    );
    assert!(step, "the timeline keeps the reading's step");
}

#[tokio::test]
async fn a_reading_slower_than_the_wait_checks_the_next_build() {
    let Some((first, second, step)) = two_builds(
        "a_reading_slower_than_the_wait_checks_the_next_build",
        3_000,
        20,
    )
    .await
    else {
        return;
    };
    assert_eq!(first, SlicerCheck::NotChecked);
    assert!(step, "the timeline keeps the reading's step");
    assert_eq!(
        second,
        SlicerCheck::Checked {
            refused: Vec::new()
        }
    );
}

/// The models the equality test leaves out, by name: the broken ones and the fit failures
/// (they fail on purpose) and the three that need reference files that are not in the
/// repository.
const LEFT_OUT: [&str; 13] = [
    "broken_contract",
    "broken_exception",
    "broken_nondeterministic",
    "broken_not_solid",
    "broken_params",
    "broken_syntax",
    "broken_thin_wall",
    "broken_too_big",
    "fit_planted_failure",
    "fit_wrong_clearance",
    "ref_basket",
    "ref_basket_contract",
    "dumpling-steamer",
];

/// How many models the equality test judges: every other test model, the other scenario and
/// every recipe.
// Includes the bevel pair and spur train alongside the motion gate and threaded pair.
const JUDGED: usize = 45;

/// Every model of the test models, the scenarios and the recipes, with whether the
/// equality test leaves it out.
fn all_models() -> Vec<(String, PathBuf, bool)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../python");
    let listed = |dir: PathBuf| {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        paths
    };
    let mut out = Vec::new();
    for path in listed(root.join("tests/models")) {
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if path.extension().is_some_and(|e| e == "py") {
            let left_out = LEFT_OUT.contains(&stem.as_str());
            out.push((stem, path, left_out));
        }
    }
    for dir in listed(root.join("tests/models/scenarios")) {
        let name = dir.file_name().unwrap().to_str().unwrap().to_owned();
        let left_out = LEFT_OUT.contains(&name.as_str());
        out.push((name, dir.join("model.py"), left_out));
    }
    for path in listed(root.join("hotend_fit/recipes")) {
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if path.extension().is_some_and(|e| e == "py") && stem != "__init__" {
            out.push((stem, path, false));
        }
    }
    out
}

/// The sample set of the equality test, after checking that exactly the pinned models are
/// left out and exactly [`JUDGED`] remain.
fn samples() -> Vec<(String, PathBuf)> {
    let all = all_models();
    let left_out: Vec<&str> = all
        .iter()
        .filter(|(_, _, out)| *out)
        .map(|(name, _, _)| name.as_str())
        .collect();
    let mut pinned = LEFT_OUT.to_vec();
    pinned.sort_unstable();
    let mut found = left_out.clone();
    found.sort_unstable();
    assert_eq!(found, pinned, "the models left out");
    let taken: Vec<(String, PathBuf)> = all
        .into_iter()
        .filter(|(_, _, out)| !out)
        .map(|(name, path, _)| (name, path))
        .collect();
    assert_eq!(
        taken.len(),
        JUDGED,
        "a model was added or removed: pin it here"
    );
    taken
}

fn rank(supports: Supports) -> u8 {
    match supports {
        Supports::Off => 0,
        Supports::Offered => 1,
        Supports::Needed => 2,
    }
}

/// No part line states a refusal, a supports value or an adhesion level the plate's plan
/// lacks. A part line explains; it never says more than the plate decides.
fn part_lines_within_the_plate(name: &str, verdict: &Printability) {
    for line in &verdict.parts {
        if let Some(blocked) = &line.blocked {
            let plate = verdict.blocked.as_ref().map(|b| b.code.as_str());
            assert_eq!(
                plate,
                Some(blocked.code.as_str()),
                "{name}: part {}",
                line.part
            );
        }
        if let Some(part) = &line.judged {
            let plate = verdict
                .plate
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: part {} judged, plate not", line.part));
            assert!(
                rank(part.supports) <= rank(plate.supports),
                "{name}: part {} supports {:?}, plate {:?}",
                line.part,
                part.supports,
                plate.supports
            );
            assert!(
                part.level <= plate.level,
                "{name}: part {} level {}, plate {}",
                line.part,
                part.level,
                plate.level
            );
        }
    }
}

/// The `allowed` list of an envelope as the plan view serializes it, wherever it sits.
fn allowed(envelope: &Value) -> Vec<Value> {
    match envelope {
        Value::Object(map) => map
            .iter()
            .flat_map(|(key, value)| match (key.as_str(), value) {
                ("allowed", Value::Array(list)) => list.clone(),
                _ => allowed(value),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The plate verdict read again, independently, from the decisions `plan show` lists.
fn plate_as_shown(name: &str, verdict: &Printability, shown: &hotend_core::PrintPlanView) {
    let decision = |field: &str| {
        shown
            .decisions
            .iter()
            .find(|d| d.field == field)
            .unwrap_or_else(|| panic!("{name}: no {field}"))
    };
    let Some(plate) = &verdict.plate else {
        assert!(
            shown.blocked.is_some(),
            "{name}: plate not judged, plan not blocked"
        );
        return;
    };
    let supports = decision("supports.enabled");
    let expected = if supports.value == json!(true) {
        Supports::Needed
    } else if allowed(&supports.envelope).contains(&json!(true)) {
        Supports::Offered
    } else {
        Supports::Off
    };
    assert_eq!(plate.supports, expected, "{name}");
    assert_eq!(
        json!(plate.level),
        decision("adhesion.level").value,
        "{name}"
    );
    assert_eq!(
        json!(plate.brim.kind),
        decision("adhesion.brim_kind").value,
        "{name}"
    );
    assert_eq!(
        plate.brim.width_mm,
        decision("adhesion.brim_width_mm").value.as_f64().unwrap(),
        "{name}"
    );
    let mut rules: Vec<String> = Vec::new();
    for field in ["supports.enabled", "adhesion.brim_kind", "adhesion.level"] {
        let rule = decision(field).rule.clone();
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    assert_eq!(plate.rules, rules, "{name}");
}

/// Each part line is about that part's own pieces: its copies and its longest bridge, read
/// again from the preparation's orientations, and its supports, brim and level those of the
/// plan of that part's pieces alone, computed here from the preparation's facts of the part
/// (the family from the plate's facts that `plan show` lists).
fn part_lines_are_their_parts(
    name: &str,
    verdict: &Printability,
    preparation: &hotend_core::Preparation,
    shown: &hotend_core::PrintPlanView,
    settings: &hotend_core::Settings,
) {
    use hotend_settings::facts::{PieceFacts, PlateFacts};
    use hotend_settings::model::Field;
    let family = PlateFacts::from_value(shown.facts.clone().unwrap())
        .unwrap()
        .family();
    for (line, orientation) in verdict.parts.iter().zip(&preparation.orientations) {
        let Some(judged) = &line.judged else {
            continue;
        };
        let piece: PieceFacts = serde_json::from_value(orientation.facts.clone().unwrap()).unwrap();
        let pieces = vec![piece; orientation.copies as usize];
        let facts = serde_json::to_value(PlateFacts::new(family, pieces).unwrap()).unwrap();
        let alone =
            hotend_core::modeling::PlanBasis::new(settings, facts, orientation.copies as usize)
                .plan()
                .unwrap()
                .plan;
        let supports = alone.decision(Field::SupportsEnabled).unwrap();
        let on = supports.value.flag() == Some(true);
        let offered = serde_json::to_value(&supports.envelope)
            .map(|envelope| allowed(&envelope).contains(&json!(true)))
            .unwrap();
        let expected = match (on, offered) {
            (true, _) => Supports::Needed,
            (false, true) => Supports::Offered,
            (false, false) => Supports::Off,
        };
        assert_eq!(judged.supports, expected, "{name}: {}", line.part);
        assert_eq!(
            Some(judged.level),
            alone.decision(Field::Level).unwrap().value.whole(),
            "{name}: {}",
            line.part
        );
        assert_eq!(
            Some(judged.brim.kind.as_str()),
            alone.decision(Field::BrimKind).unwrap().value.token(),
            "{name}: {}",
            line.part
        );
    }
    part_lines_name_their_parts(name, verdict, preparation);
}

fn part_lines_name_their_parts(
    name: &str,
    verdict: &Printability,
    preparation: &hotend_core::Preparation,
) {
    let parts: Vec<&str> = verdict.parts.iter().map(|l| l.part.as_str()).collect();
    let prepared: Vec<&str> = preparation
        .orientations
        .iter()
        .map(|o| o.part.as_str())
        .collect();
    assert_eq!(parts, prepared, "{name}");
    for (line, orientation) in verdict.parts.iter().zip(&preparation.orientations) {
        assert_eq!(line.copies, orientation.copies, "{name}: {}", line.part);
        let Some(judged) = &line.judged else {
            continue;
        };
        let bridge = orientation.facts.as_ref().and_then(|facts| {
            facts["overhang_regions"]
                .as_array()?
                .iter()
                .filter(|region| region["kind"] == "bridge")
                .filter_map(|region| region["span_mm"].as_f64())
                .reduce(f64::max)
        });
        assert_eq!(judged.bridges_mm, bridge, "{name}: {}", line.part);
    }
}

/// A snake_case token (a code or a slicer key) or a rule id (`SUP-2`) in a text.
fn machine_token(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .find(|word| {
            let snake = word.contains('_')
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let rule = word.split_once('-').is_some_and(|(head, tail)| {
                (2..=4).contains(&head.len())
                    && head.chars().all(|c| c.is_ascii_uppercase())
                    && !tail.is_empty()
                    && tail.chars().all(|c| c.is_ascii_digit())
            });
            snake || rule
        })
        .map(str::to_owned)
}

/// The rows a build carries are the core's rendering of its verdict, with a `question` row
/// for each guess a requirement of the model rests on (`with_guesses`), and none names a
/// code, a slicer key or a rule id (a part's own name aside, which the person gave).
/// Returns how many guess rows the build carries.
fn rows_people_read(name: &str, report: &BuildReport) -> usize {
    use hotend_core::modeling::verdict_text::{rows, with_guesses};
    let verdict = report.printability.as_ref().unwrap();
    let guesses = hotend_core::guesses::guesses(&report.result);
    assert_eq!(
        report.verdict_rows,
        with_guesses(rows(verdict).unwrap(), &guesses),
        "{name}"
    );
    let asked = report
        .verdict_rows
        .iter()
        .filter(|row| row.key.starts_with("guess:"))
        .count();
    assert_eq!(
        asked,
        guesses
            .iter()
            .filter(|guess| guess.requirement.is_some())
            .count()
            .min(7),
        "{name}"
    );
    assert!(!report.verdict_rows.is_empty(), "{name}");
    for row in &report.verdict_rows {
        let mut text = row.text.clone();
        for line in &verdict.parts {
            text = text.replace(&line.part, "");
        }
        assert_eq!(machine_token(&text), None, "{name}: {row:?}");
    }
    asked
}

/// A stored verdict is shown while the settings still give what it was made for; a change of
/// printer, material, plate or spool (one at a time) shows the one row that says it was made
/// for other settings, and going back shows the verdict again.
#[tokio::test]
async fn a_stored_verdict_is_shown_only_for_the_settings_it_was_made_for() {
    let test = "a_stored_verdict_is_shown_only_for_the_settings_it_was_made_for";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let mut made = core.settings_get().await.unwrap();
    made.material = pla();
    made.spool.slot = "1".into();
    made.plate_type = Some("cool".into());
    core.settings_set(made.clone()).await.unwrap();
    let project = core.project_create("block").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    let number = built.version.as_ref().unwrap().number;
    let verdict_rows = built.verdict_rows.clone();
    assert_eq!(verdict_rows.first().map(|r| r.key.as_str()), Some("plate"));
    let other = hotend_core::modeling::verdict_text::other_settings_rows().unwrap();
    assert_eq!(other.len(), 1);

    let shown = core.version_get(&project.id, number).await.unwrap();
    assert_eq!(shown.verdict_rows, verdict_rows, "unchanged settings");

    let mut printer = made.clone();
    printer.printer_id = "prusa-mk4s".into();
    let mut material = made.clone();
    material.material = tpu();
    let mut plate = made.clone();
    plate.plate_type = Some("textured-pei".into());
    let mut no_plate = made.clone();
    no_plate.plate_type = None;
    let mut spool = made.clone();
    spool.spool.slot = "2".into();
    for (change, settings) in [
        ("printer", printer),
        ("material", material),
        ("plate", plate),
        ("no plate", no_plate),
        ("spool", spool),
    ] {
        core.settings_set(settings).await.unwrap();
        let shown = core.version_get(&project.id, number).await.unwrap();
        assert_eq!(shown.verdict_rows, other, "{change}");
        // The stored verdict itself is unchanged; only what is shown follows the settings.
        let stored = shown.printability.as_ref().unwrap();
        let made_now = built.printability.as_ref().unwrap();
        assert_eq!(
            (&stored.made_for, &stored.status),
            (&made_now.made_for, &made_now.status),
            "{change}"
        );
        core.settings_set(made.clone()).await.unwrap();
        let shown = core.version_get(&project.id, number).await.unwrap();
        assert_eq!(shown.verdict_rows, verdict_rows, "{change}, then back");
    }
}

/// A built plain block (PLA on the Cool Plate): its project, version number, the verdict's
/// rows, and the stored verdict file.
async fn stored_block(core: &hotend_core::Core) -> (String, u32, Vec<VerdictRow>, PathBuf) {
    let mut settings = core.settings_get().await.unwrap();
    settings.material = pla();
    settings.spool.slot = "1".into();
    settings.plate_type = Some("cool".into());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("block").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    let number = built.version.as_ref().unwrap().number;
    let shown = core.version_get(&project.id, number).await.unwrap();
    assert_eq!(shown.verdict_rows, built.verdict_rows);
    assert!(!built.verdict_rows.is_empty());
    (
        project.id,
        number,
        built.verdict_rows,
        shown.dir.join("printability.json"),
    )
}

/// Writes a version's file, which the store keeps read-only, and keeps it read-only.
fn put(path: &Path, bytes: &[u8]) {
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions.clone()).unwrap();
    std::fs::write(path, bytes).unwrap();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn edit_json(path: &Path, edit: impl FnOnce(&mut Value)) {
    let mut value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    edit(&mut value);
    put(path, &serde_json::to_vec(&value).unwrap());
}

/// What a stored verdict was made for holds the revisions of the data files: one revision
/// other than now gives the one other-settings row; the same gives its rows.
#[tokio::test]
async fn a_stored_verdict_of_other_data_revisions_is_made_for_other_settings() {
    let test = "a_stored_verdict_of_other_data_revisions_is_made_for_other_settings";
    // The dry run's data revision as the product configures it.
    let keymap = |revision: &str| CoreConfig {
        verdict: hotend_core::modeling::VerdictOptions {
            data_revisions: std::collections::BTreeMap::from([(
                "keymap".to_owned(),
                revision.to_owned(),
            )]),
            ..Default::default()
        },
        ..CoreConfig::default()
    };
    let Some(t) = common::open_core(test, keymap("k1")).await else {
        return;
    };
    let core = &t.core;
    let (project, number, rows, file) = stored_block(core).await;
    let original = std::fs::read(&file).unwrap();
    let stored: Value = serde_json::from_slice(&original).unwrap();
    let revisions = stored["made_for"]["revisions"].as_object().unwrap().clone();
    let names: Vec<&str> = revisions.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "intents",
            "keymap",
            "print_cards",
            "print_rules",
            "printer_data",
            "sentences"
        ]
    );
    let other = hotend_core::modeling::verdict_text::other_settings_rows().unwrap();
    for name in names {
        edit_json(&file, |value| {
            value["made_for"]["revisions"][name] = json!("other-revision");
        });
        let shown = core.version_get(&project, number).await.unwrap();
        assert_eq!(shown.verdict_rows, other, "{name}");
        put(&file, &original);
        let shown = core.version_get(&project, number).await.unwrap();
        assert_eq!(shown.verdict_rows, rows, "{name}, as stored");
    }

    // The configured keymap revision changes (another build of Hotend on the same data): the
    // verdict was made for other settings. The same revision again gives its rows.
    let common::TestCore { core, tmp, .. } = t;
    drop(core);
    let reopen = async |revision: &str| {
        let runtime = common::sandboxed_python(test).await.unwrap();
        hotend_core::Core::open(CoreConfig {
            data_dir: Some(tmp.path().to_path_buf()),
            agent: Some(common::fake_agent(&runtime)),
            runtime: Some(runtime),
            secrets: hotend_core::SecretBackend::Custom(std::sync::Arc::new(
                hotend_core::MemorySecretStore::default(),
            )),
            ..keymap(revision)
        })
        .await
        .unwrap()
    };
    let core = reopen("k2").await;
    let shown = core.version_get(&project, number).await.unwrap();
    assert_eq!(shown.verdict_rows, other, "another keymap revision");
    drop(core);
    let core = reopen("k1").await;
    let shown = core.version_get(&project, number).await.unwrap();
    assert_eq!(shown.verdict_rows, rows, "the same keymap revision");
}

/// A stored verdict is read back only within what a build writes: one field over a bound,
/// and the version has no verdict, as with a file that does not parse.
#[tokio::test]
async fn a_stored_verdict_over_any_bound_is_no_verdict() {
    let test = "a_stored_verdict_over_any_bound_is_no_verdict";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let (project, number, rows, file) = stored_block(core).await;
    let original = std::fs::read(&file).unwrap();
    let stored: Value = serde_json::from_slice(&original).unwrap();
    let line = stored["parts"][0].clone();
    let refusal = |code: &str, key: &str, setting: &str| json!({"code": code, "key": key, "setting": setting});
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        (
            "a block sentence over the cap",
            Box::new(|v| {
                v["blocked"] = json!({"code": "tall_part_unmeasured", "sentence": "a".repeat(1001)})
            }),
        ),
        (
            "a part's block sentence over the cap",
            Box::new(|v| {
                v["parts"][0]["blocked"] =
                    json!({"code": "tall_part_unmeasured", "sentence": "é".repeat(501)})
            }),
        ),
        (
            "a block code that is not plain",
            Box::new(|v| v["blocked"] = json!({"code": "Tall part!", "sentence": "s"})),
        ),
        (
            "a blocked part that is not a model name",
            Box::new(|v| {
                v["blocked"] =
                    json!({"code": "tall_part_unmeasured", "part": "Tower 1", "sentence": "s"})
            }),
        ),
        (
            "a part name that is not a model name",
            Box::new(|v| v["parts"][0]["part"] = json!("../block")),
        ),
        (
            "more parts than a result holds",
            Box::new(move |v| {
                v["parts"] = Value::Array(
                    (0..65)
                        .map(|index| {
                            let mut one = line.clone();
                            one["part"] = json!(format!("p{index}"));
                            one
                        })
                        .collect(),
                )
            }),
        ),
        (
            "a refusal that is not plain",
            Box::new(move |v| {
                v["slicer_check"] = json!({"state": "checked",
                    "refused": [refusal("setting_unmeasured", "Outer Wall", "outer wall")]})
            }),
        ),
        (
            "refused words over 160 characters",
            Box::new(move |v| {
                v["slicer_check"] = json!({"state": "checked",
                    "refused": [refusal("setting_unmeasured", "outer_wall_speed", &"w".repeat(161))]})
            }),
        ),
        (
            "more refusals than a verdict keeps",
            Box::new(move |v| {
                let many: Vec<Value> = (0..257)
                    .map(|_| refusal("setting_unmeasured", "outer_wall_speed", "outer wall"))
                    .collect();
                v["slicer_check"] = json!({"state": "checked", "refused": many})
            }),
        ),
        (
            "an unknown plate type",
            Box::new(|v| v["plate_type"] = json!("glass")),
        ),
        (
            "an unknown plate that works",
            Box::new(|v| v["works_on"] = json!("glass")),
        ),
    ];
    for (case, edit) in &cases {
        edit_json(&file, |value| edit(value));
        let shown = core.version_get(&project, number).await.unwrap();
        assert_eq!(shown.printability, None, "{case}");
        assert!(shown.verdict_rows.is_empty(), "{case}");
        put(&file, &original);
    }
    // At the bounds, read back.
    edit_json(&file, |value| {
        value["parts"] = Value::Array(
            (0..64)
                .map(|index| {
                    let mut one = stored["parts"][0].clone();
                    one["part"] = json!(format!("p{index}"));
                    one
                })
                .collect(),
        );
    });
    let shown = core.version_get(&project, number).await.unwrap();
    assert!(shown.printability.is_some(), "64 parts");
    put(&file, &original);
    let shown = core.version_get(&project, number).await.unwrap();
    assert_eq!(shown.verdict_rows, rows);
}

async fn build(core: &hotend_core::Core, project: &str, code: &str) -> BuildReport {
    core.model_build(project, None, code, Default::default(), "")
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "slow: two builds and a preparation of every sample model"]
async fn the_build_verdict_is_the_plan_of_plan_show() {
    let test = "the_build_verdict_is_the_plan_of_plan_show";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let (mut judged, mut multi_plate, mut failed) = (0, Vec::new(), Vec::new());
    // `HOTEND_VERDICT_ONLY=a,b` runs those samples only (for the mutation runs).
    let only: Option<Vec<String>> = std::env::var("HOTEND_VERDICT_ONLY")
        .ok()
        .map(|list| list.split(',').map(str::to_owned).collect());
    let samples: Vec<_> = samples()
        .into_iter()
        .filter(|(name, _)| only.as_ref().is_none_or(|only| only.contains(name)))
        .collect();
    let expected = only.as_ref().map_or(JUDGED, Vec::len);
    for (name, path) in samples {
        let code = std::fs::read_to_string(&path).unwrap();
        let project = core.project_create(&name).await.unwrap();

        // No plate type chosen: the verdict assumes the first that gives a plan.
        let mut settings = core.settings_get().await.unwrap();
        settings.plate_type = None;
        core.settings_set(settings.clone()).await.unwrap();
        let unset = build(core, &project.id, &code).await;
        let Some(unset_verdict) = unset.printability.clone() else {
            assert!(unset.version.is_none(), "{name}");
            failed.push(name);
            continue;
        };
        assert_ne!(unset_verdict.status, VerdictStatus::NotJudged, "{name}");
        assert!(unset_verdict.assumed, "{name}");
        part_lines_within_the_plate(&name, &unset_verdict);
        let asked = rows_people_read(&name, &unset);
        if asked > 0 {
            // The kinds of the list, in its order (a: no size behind it, s: a size a
            // requirement rests on, u: a size no requirement lists): past six, which rows
            // are shown depends on them.
            let kinds: String = hotend_core::guesses::guesses(&unset.result)
                .iter()
                .map(|guess| match (&guess.value, &guess.requirement) {
                    (None, _) => 'a',
                    (Some(_), Some(_)) => 's',
                    (Some(_), None) => 'u',
                })
                .collect();
            eprintln!("{name}: {asked} guess row(s) in the verdict ({kinds})");
        }

        // The plate type chosen: the one the unset verdict assumed.
        settings.plate_type = unset_verdict.plate_type.clone();
        core.settings_set(settings.clone()).await.unwrap();
        let set = build(core, &project.id, &code).await;
        let set_verdict = set.printability.clone().unwrap();
        assert!(!set_verdict.assumed, "{name}");
        part_lines_within_the_plate(&name, &set_verdict);
        rows_people_read(&name, &set);

        let preparation = core
            .prepare_run(&project.id, None, Default::default())
            .await
            .unwrap();
        if preparation.plates.len() != 1 {
            multi_plate.push(name);
            continue;
        }
        let shown = core
            .print_plan_get(&project.id, None, Some(1))
            .await
            .unwrap();
        // One plan: the same hash, the same block, with and without the plate chosen.
        assert_eq!(
            set_verdict.plan_sha256.as_deref(),
            Some(shown.sha256.as_str()),
            "{name}"
        );
        assert_eq!(unset_verdict.plan_sha256, set_verdict.plan_sha256, "{name}");
        assert_eq!(
            set_verdict.blocked.as_ref().map(|b| b.code.as_str()),
            shown.blocked.as_ref().map(|b| b.code.as_str()),
            "{name}"
        );
        plate_as_shown(&name, &set_verdict, &shown);
        part_lines_are_their_parts(&name, &set_verdict, &preparation, &shown, &settings);
        judged += 1;
        eprintln!(
            "{name}: {:?} on {:?}, {} part line(s)",
            set_verdict.status,
            set_verdict.plate_type,
            set_verdict.parts.len()
        );
    }
    eprintln!("judged {judged}; more than one plate {multi_plate:?}; no version {failed:?}");
    assert!(multi_plate.is_empty(), "{multi_plate:?}");
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(judged, expected, "judged");
}
