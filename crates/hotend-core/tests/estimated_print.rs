//! A maker can request a first print without supplying dimensions. Exercise the
//! real sandbox and plate preparation. Only the slicer is a test double. The
//! proposal must stay pending, with its estimates still visible for review.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use futures_util::future::BoxFuture;
use hotend_core::gateway::{FilamentUse, RunSession, SlicerInfo};
use hotend_core::{CoreConfig, EngineStatus, SliceBackend, SliceError, SliceRequest, SliceSummary};
use serde_json::json;
use sha2::{Digest, Sha256};

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct OfflineSlicer;

impl SliceBackend for OfflineSlicer {
    fn slice(&self, request: SliceRequest) -> BoxFuture<'_, Result<SliceSummary, SliceError>> {
        Box::pin(async move {
            assert_eq!((request.version, request.plate), (1, 1));
            assert_eq!(request.pieces.len(), 2);
            assert!(request.print_settings.is_some());
            let plate = std::fs::read(&request.plate_file).unwrap();
            assert!(plate.starts_with(b"PK"));
            // A marker tied to this plate, intentionally no executable print data.
            let bytes = format!("; offline slice of {}\n", digest(&plate));
            let output = "plate.gcode.3mf";
            std::fs::write(request.output_dir.join(output), &bytes).unwrap();
            Ok(SliceSummary {
                status: "ok".into(),
                output: output.into(),
                sha256: digest(bytes.as_bytes()),
                time_s: 3600.0,
                filament: vec![FilamentUse {
                    slot: 1,
                    grams: 20.0,
                    metres: 6.7,
                    nozzle_id: 1,
                }],
                layers: 200,
                bed: None,
                warnings: vec![],
                slicer: SlicerInfo {
                    name: "offline".into(),
                    version: "1".into(),
                },
                toolpath: None,
                proof_ms: None,
            })
        })
    }
}

#[tokio::test]
async fn estimated_dimensions_reach_a_pending_print_without_another_answer() {
    let test = "estimated_dimensions_reach_a_pending_print_without_another_answer";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    core.set_slice_backend(Arc::new(OfflineSlicer));
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();

    let project = core
        .project_create("Prepare a desk cable box for printing")
        .await
        .unwrap();
    let id = &project.id;
    assert_eq!(project.current_version, None);
    let gateway = core.gateway();
    let run = RunSession::new("estimate", id, id);
    let wire = core.simulated_printer_wire_log();

    // No answers or supplied dimensions. All three estimates come from the
    // designer's script, including a snap joint using default calibration.
    let code = common::model("cable_box.py");
    let built = gateway
        .call(&run, "write_model_code", json!({"code":code}))
        .await;
    assert!(built.ok, "{:?}", built.error);
    let first = core.version_get(id, 1).await.unwrap();
    let result = &first.result;
    assert_eq!(result.status, EngineStatus::Ok, "{}", built.text_content());
    let questions = core.questions_list(id, None).await.unwrap();
    for (name, estimate) in [("width", 120.0), ("depth", 60.0), ("cable", 12.0)] {
        assert_eq!(result.params[name], estimate);
        assert_eq!(result.param_specs[name].provenance, "guessed");
        assert!(
            questions
                .iter()
                .any(|q| q.guessed_params.iter().any(|p| p == name))
        );
    }
    assert!(questions.iter().any(|q| q.requirement == "lid_snaps"));
    let requirements = &result.use_brief.as_ref().unwrap().characteristics;
    assert!(
        requirements
            .iter()
            .any(|r| r.id == "holds_strip" && r.state == "on_guess")
    );
    assert!(
        requirements
            .iter()
            .any(|r| r.id == "cables_pass" && r.state == "to_measure")
    );
    assert!(requirements.iter().all(|r| r.state != "not_met"));
    for name in ["holds_power_strip", "lid_snaps"] {
        assert!(
            result.checks.iter().any(|c| c.id == "contract"
                && c.data["requirement"] == name
                && c.data["met"] == true)
        );
    }

    // A single session prepares and slices the two parts, then proposes that exact file.
    let sliced = gateway
        .call(
            &run,
            "slice",
            json!({"profile":"0.20mm Standard", "plate":1}),
        )
        .await;
    assert!(sliced.ok, "{:?}", sliced.error);
    let slice = core.slice_get(id, None).await.unwrap().unwrap();
    assert_eq!(slice.preparation.plates.len(), 1);
    assert!(slice.preparation.unplaced.is_empty());
    assert!(slice.preparation.plate_file(1).unwrap().is_file());
    let proposed = gateway
        .call(
            &run,
            "propose_print",
            json!({"note":"Review estimated sizes and snap fit"}),
        )
        .await;
    assert!(proposed.ok, "{:?}", proposed.error);
    gateway.close_session(&run);
    let jobs = core.print_jobs(id).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].version, 1);
    assert_eq!(jobs[0].slice_sha256, slice.summary.sha256);
    assert_eq!(jobs[0].status, "pending");
    assert_eq!(jobs[0].delivery, None);
    assert_eq!(core.simulated_printer_wire_log(), wire);

    // Keeping an estimate never turns it into a measurement. A later edit
    // rebuilds a distinct version and cannot rewrite the earlier proposal.
    assert_eq!(core.questions_list(id, None).await.unwrap(), questions);
    let adjusted = core.parameter_set(id, None, "width", 126.0).await.unwrap();
    assert_eq!(adjusted.result.status, EngineStatus::Ok);
    assert_eq!(adjusted.version.unwrap().number, 2);
    assert_eq!(adjusted.result.params["width"], 126.0);
    assert_eq!(adjusted.result.param_specs["width"].provenance, "guessed");
    assert!(core.slice_get(id, None).await.unwrap().is_none());
    let old = core.version_get(id, 1).await.unwrap();
    assert_eq!(old.result.params["width"], 120.0);
    assert_eq!(old.result.param_specs["width"].provenance, "guessed");
    assert_eq!(
        std::fs::read_to_string(old.dir.join("model.py")).unwrap(),
        code
    );
    assert_eq!(core.questions_list(id, Some(1)).await.unwrap(), questions);
    assert_eq!(core.print_status(&jobs[0].id).await.unwrap().version, 1);
    assert_eq!(core.simulated_printer_wire_log(), wire);
}
