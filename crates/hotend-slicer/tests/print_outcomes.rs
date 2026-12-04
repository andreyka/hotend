//! What a print job keeps from its confirmation, through the core's facade with the
//! stand-in slicer: the sticking settings of the plan its file was sliced with, and the
//! guesses the person was shown. A setting changed afterwards changes nothing of it. The
//! model is the invented region case (a shell 100 x 60 x 10 mm with a 2 mm wall and a guessed
//! camera width of 60 mm). Nothing here talks to a printer or to the network.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::{Arc, OnceLock};

use common::*;
use hotend_core::{
    ConfirmationAuthority, Core, CoreConfig, DeliveryChoice, MemorySecretStore, PrintOutcomeInput,
    SecretBackend, Settings,
};
use hotend_slicer::Programs;
use serde_json::Value;

const REGION_CASE: &str = include_str!("../../../python/tests/models/region_case.py");

/// The fields of the sticking settings a decision keeps, as a proven baseline holds them.
const STICKING: [&str; 11] = [
    "adhesion.level",
    "adhesion.brim_kind",
    "adhesion.brim_width_mm",
    "first_layer.wall_speed_mm_s",
    "first_layer.infill_speed_mm_s",
    "first_layer.bed_c",
    "layers.bed_c",
    "cooling.part_fan_off_layers",
    "cooling.aux_fan_first_layers_pct",
    "cooling.aux_fan_max_pct",
    "shell.wall_loops",
];

fn authority() -> &'static ConfirmationAuthority {
    static AUTHORITY: OnceLock<ConfirmationAuthority> = OnceLock::new();
    AUTHORITY.get_or_init(|| ConfirmationAuthority::take().expect("taken once"))
}

/// A core with the stand-in slicer and nothing in it.
async fn opened(test: &str) -> Option<(tempfile::TempDir, Core)> {
    if !sandbox_ready(test) {
        return None;
    }
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => {
            let problem = format!("no Python environment ({error})");
            if std::env::var_os("HOTEND_TEST_ALLOW_SKIP").is_some_and(|v| v == "1") {
                println!("SKIPPED {test}: {problem}");
                return None;
            }
            panic!("{test} cannot run: {problem} (set HOTEND_TEST_ALLOW_SKIP=1 to skip instead)");
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    Some((tmp, core))
}

/// An exported job keeps the eleven sticking settings of the plan record its file was sliced
/// with, and the guesses the person was shown. A proven baseline recorded after the
/// confirmation changes the plate's plan, not the job's decision.
#[tokio::test]
async fn a_confirmed_job_keeps_the_sticking_settings_it_was_sliced_with() {
    let test = "a_confirmed_job_keeps_the_sticking_settings_it_was_sliced_with";
    let Some((_tmp, core)) = opened(test).await else {
        return;
    };
    core.settings_set(Settings {
        plate_type: Some("textured-pei".to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("Shell").await.unwrap();
    let built = core
        .model_build(&project.id, REGION_CASE, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let sliced = core
        .slice_run(&project.id, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let plan_sha256 = sliced.record.job["plan_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let record_path = sliced.preparation.dir.join("plan").join("1.json");
    let record: Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert_eq!(record["sha256"], plan_sha256.as_str());
    let fields = &record["plan"]["settings"]["fields"];
    let expected: serde_json::Map<String, Value> = STICKING
        .iter()
        .map(|field| ((*field).to_owned(), fields[*field].clone()))
        .collect();
    assert!(
        expected.values().all(|value| !value.is_null()),
        "{expected:?}"
    );

    let out = tempfile::tempdir().unwrap();
    let job = core.print_propose(&project.id, "", None).await.unwrap();
    assert_eq!(core.print_decision(&job.id).await.unwrap(), None);
    let review = core
        .print_review(
            &job.id,
            DeliveryChoice::ExportToFolder {
                folder: out.path().to_path_buf(),
            },
        )
        .await
        .unwrap();
    let exported = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    assert_eq!(exported.status, "exported");
    assert!(exported.reportable);
    assert!(
        exported
            .report_rows
            .iter()
            .any(|row| row.reference == "size:cam_w" && row.value == Some(60.0)),
        "{:?}",
        exported.report_rows
    );
    let decision = core.print_decision(&job.id).await.unwrap().expect("kept");
    let sticking = decision
        .sticking
        .clone()
        .expect("the plan's sticking settings");
    assert_eq!(
        serde_json::to_value(&sticking).unwrap(),
        Value::Object(expected.clone())
    );
    assert_eq!(decision.test_piece, None);
    assert_eq!(review.guesses.len(), decision.guesses.len());

    // A proven baseline recorded after the confirmation changes the plate's plan.
    let settings = core.settings_get().await.unwrap();
    let mut values = hotend_core::BaselineFields {
        level: 2,
        brim_kind: "outer".to_owned(),
        brim_width_mm: 8,
        first_layer_wall_speed_mm_s: 15,
        first_layer_infill_speed_mm_s: 25,
        first_layer_bed_c: 65,
        layers_bed_c: 60,
        part_fan_off_layers: 3,
        aux_fan_first_layers_pct: 0,
        aux_fan_max_pct: 30,
        wall_loops: 3,
    };
    values.brim_width_mm += 1;
    core.baseline_set(hotend_core::ProvenBaseline {
        printer_id: settings.printer_id.clone(),
        plate_type: "textured-pei".to_owned(),
        material_id: settings.material.id.clone(),
        printed_on: "2026-12-01".to_owned(),
        source: "a print reported good".to_owned(),
        values,
        recorded_at_ms: 0,
    })
    .await
    .unwrap();
    assert!(
        !core
            .gateway()
            .plan_is_current(&project.id, 1, 1, &plan_sha256)
            .unwrap()
    );
    // The job's decision is the one it was confirmed with.
    assert_eq!(
        core.print_decision(&job.id).await.unwrap(),
        Some(decision.clone())
    );
    // And its report is taken against it.
    let reported = core
        .print_outcome_record(
            &job.id,
            PrintOutcomeInput {
                outcome: "fine".to_owned(),
                defects: Vec::new(),
                rows: Vec::new(),
                words: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(reported.outcome.unwrap().outcome, "fine");
    assert_eq!(core.print_decision(&job.id).await.unwrap(), Some(decision));
}
