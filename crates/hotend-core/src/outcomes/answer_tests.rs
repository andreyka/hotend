//! A print report's answers about each characteristic of the use contract, through the core:
//! the question the form asks (the kind card's own, else a plain one), the answers taken and
//! refused, that the print is the ground truth for a version of the same shape, printer and
//! material only, that a newer answer decides, and the fix proposal's line for a no. The
//! version is the invented shell of `tests.rs` with a use contract of round words; nothing
//! here builds a model or starts an agent.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::tests::{Fixture, fixture, shell_result};
use super::*;
use crate::core::CoreError;
use crate::store::{NewVersion, VersionStatus};

/// The shell with a use contract: a row the model checked (`comes_out`), one Hotend cannot
/// check and the case card does not know (`flat`), and one proven by printing the camera's
/// test piece (`cam_ok`).
fn use_result(comes_out: &str) -> Value {
    let row = |id: &str, what: &str, proof: Value, state: &str| {
        json!({"id": id, "what": what, "what_cut": false, "feature": null,
               "feature_cut": false, "part": null, "proof": proof, "state": state,
               "by": null, "next": null})
    };
    let mut result = shell_result();
    result["use_brief"] = json!({
        "kind": "case", "purpose": "keeps the phone in", "purpose_cut": false,
        "holds": "sample_phone", "needs": [], "family": "PLA", "material": null,
        "families": [], "sources": [],
        "characteristics": [
            row("comes_out", comes_out,
                json!({"kind": "requirement", "ref": "camera_fit", "aspect": "way_out",
                       "why": null, "why_cut": false}),
                "checked"),
            row("flat", "Lies flat",
                json!({"kind": "cannot_check", "ref": null, "aspect": null,
                       "why": "nothing tests it", "why_cut": false}),
                "cannot_check"),
            row("cam_ok", "The camera is clear",
                json!({"kind": "test_piece", "ref": "camera", "aspect": null,
                       "why": null, "why_cut": false}),
                "to_test"),
        ],
        "caveats": []
    });
    result
}

const COMES_OUT: &str = "The phone comes out by hand";

/// A version of the shell with `result`, built for PLA, whose script hashes to `code`.
fn version_of(f: &Fixture, result: &Value, code: &str) -> u32 {
    let staged = f.data.jobs_dir().join(crate::util::new_id());
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::write(staged.join("model.py"), code).unwrap();
    std::fs::write(staged.join("result.json"), result.to_string()).unwrap();
    std::fs::write(
        staged.join("built_for.json"),
        json!({"printer_id": "bambu-x2d", "material_id": "pla-generic",
               "calibration_sha256": null})
        .to_string(),
    )
    .unwrap();
    let parent = f.store().project(&f.project).unwrap().current_version;
    f.store()
        .create_version(
            &f.data,
            &f.project,
            &f.project,
            &staged,
            NewVersion {
                parent,
                origin: "write_model_code".into(),
                note: "shell".into(),
                status: VersionStatus::Ok,
                code_sha256: code.into(),
                params: BTreeMap::new(),
            },
        )
        .unwrap()
        .number
}

fn said(reference: &str, answer: &str, measured: Option<f64>) -> OutcomeAnswer {
    OutcomeAnswer {
        reference: reference.into(),
        answer: answer.into(),
        measured,
        printed: None,
    }
}

async fn report(f: &Fixture, job: &str, rows: Vec<OutcomeAnswer>) -> Result<PrintJob, CoreError> {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    f.core
        .print_outcome_record(
            job,
            PrintOutcomeInput {
                outcome: "fine".into(),
                defects: vec![],
                rows,
                words: None,
            },
        )
        .await
}

async fn listed(f: &Fixture, job: &str) -> PrintJob {
    f.core
        .print_jobs(&f.project)
        .await
        .unwrap()
        .into_iter()
        .find(|one| one.id == job)
        .unwrap()
}

/// The use table's state of each row of version `number`, by id.
fn states(f: &Fixture, number: u32, result: &Value) -> BTreeMap<String, (String, String)> {
    let result: EngineResult = serde_json::from_value(result.clone()).unwrap();
    f.core
        .use_table_of(&f.project, number, &result, &[])
        .unwrap()
        .rows
        .into_iter()
        .map(|row| (row.id, (row.state, row.line)))
        .collect()
}

fn invalid(error: CoreError) -> String {
    match error {
        CoreError::InvalidInput(message) => message,
        other => panic!("not invalid_input: {other:?}"),
    }
}

/// The form asks about every characteristic of the whole part, with the kind card's own
/// question where the card knows the row and a plain question quoting the model's words where
/// it does not; a test piece's print asks only about the rows proven by printing that piece.
#[test]
fn the_report_asks_each_characteristic_by_its_cards_question() {
    let result: EngineResult = serde_json::from_value(use_result(COMES_OUT)).unwrap();
    let rows = use_rows(&result, None);
    let asked: Vec<(&str, &str, &str)> = rows
        .iter()
        .map(|used| {
            (
                used.row.reference.as_str(),
                used.row.kind.as_str(),
                used.row.label.as_str(),
            )
        })
        .collect();
    assert_eq!(
        asked,
        [
            (
                "use:comes_out",
                "use",
                "Could you take the device out by hand without forcing it?"
            ),
            ("use:flat", "use", "Did the part do this: \"Lies flat\"?"),
            (
                "use:cam_ok",
                "use",
                "Did the part do this: \"The camera is clear\"?"
            ),
        ]
    );
    assert_eq!(rows[0].facts.what, COMES_OUT);
    assert_eq!(rows[0].facts.state, "checked");
    let piece: Vec<String> = use_rows(&result, Some("camera"))
        .into_iter()
        .map(|used| used.row.reference)
        .collect();
    assert_eq!(piece, ["use:cam_ok"]);
    assert!(use_rows(&result, Some("lip")).is_empty());
    let bare: EngineResult = serde_json::from_value(shell_result()).unwrap();
    assert!(use_rows(&bare, None).is_empty());
}

/// A yes shows that the print of that day agrees, and a no that it is NOT met by that print,
/// whatever the row's state on the model, for every version of the same code and parameters
/// built for the same printer and material; another code, another material or other words
/// for the row take nothing from it. A newer answer decides. A no gets a fix proposal whose
/// line quotes the row and says when the check on the model had passed. Answers of the wrong
/// kind and a measured value on a characteristic are refused by their field.
#[tokio::test]
async fn a_print_answers_its_characteristics_for_the_same_shape_only() {
    let f = fixture().await;
    let result = use_result(COMES_OUT);
    let v1 = version_of(&f, &result, "aa");
    assert!(
        listed(
            &f,
            &f.job(
                v1,
                "exported",
                Some("export_to_folder"),
                "pla-generic",
                None
            )
        )
        .await
        .report_rows
        .iter()
        .any(|row| row.reference == "use:comes_out" && row.kind == "use")
    );

    // Refused: a fit's answer on a characteristic, a characteristic's on a fit, a measured
    // value on a characteristic.
    let job = f.job(
        v1,
        "exported",
        Some("export_to_folder"),
        "pla-generic",
        None,
    );
    let refused = invalid(
        report(&f, &job, vec![said("use:comes_out", "fits", None)])
            .await
            .unwrap_err(),
    );
    assert_eq!(
        refused,
        "rows: an answer about a characteristic must be one of yes, no, not_tried"
    );
    let refused = invalid(
        report(&f, &job, vec![said("fit:camera_fit", "yes", None)])
            .await
            .unwrap_err(),
    );
    assert!(
        refused.starts_with("rows: an answer must be one of"),
        "{refused}"
    );
    let refused = invalid(
        report(&f, &job, vec![said("use:flat", "yes", Some(10.0))])
            .await
            .unwrap_err(),
    );
    assert_eq!(
        refused,
        "rows: a measured value goes only with a guessed size"
    );

    // The print of v1: it comes out (checked on the model), it does not lie flat.
    report(
        &f,
        &job,
        vec![
            said("use:comes_out", "yes", None),
            said("use:flat", "no", None),
            said("use:cam_ok", "not_tried", None),
        ],
    )
    .await
    .unwrap();
    let shown = listed(&f, &job).await;
    let kept = &shown.outcome.as_ref().unwrap().rows;
    assert_eq!(kept[0].printed.as_ref().unwrap().what, COMES_OUT);
    let fix = shown.fix_request.expect("a no gets a fix proposal");
    assert!(
        fix.message.contains("use flat \"Lies flat\" answered no")
            && fix
                .message
                .contains("use comes_out \"The phone comes out by hand\" answered yes"),
        "{}",
        fix.message
    );
    assert!(!fix.message.contains("the check on the model had passed"));

    // The same shape: the print decides, not the model.
    let v2 = version_of(&f, &result, "aa");
    let table = states(&f, v2, &result);
    let (state, line) = &table["comes_out"];
    assert_eq!(state, "proven_by_print");
    assert!(
        line.contains("your print of ") && line.contains(" agrees"),
        "{line}"
    );
    let (state, line) = &table["flat"];
    assert_eq!(state, "not_met_by_print");
    assert!(line.contains("NOT met by your print of "), "{line}");
    assert_eq!(table["cam_ok"].0, "to_test");

    // Another code, or other words for the row: nothing from that print.
    let other = version_of(&f, &result, "bb");
    let table = states(&f, other, &result);
    assert_eq!(table["comes_out"].0, "checked");
    assert_eq!(table["flat"].0, "cannot_check");
    let reworded = use_result("The phone slides out");
    let v3 = version_of(&f, &reworded, "aa");
    let table = states(&f, v3, &reworded);
    assert_eq!(table["comes_out"].0, "checked");
    assert_eq!(table["flat"].0, "not_met_by_print");

    // A newer print says it does not come out: a no on a row the model checked.
    let again = f.job(
        v2,
        "exported",
        Some("export_to_folder"),
        "pla-generic",
        None,
    );
    report(&f, &again, vec![said("use:comes_out", "no", None)])
        .await
        .unwrap();
    let fix = listed(&f, &again).await.fix_request.unwrap();
    assert!(
        fix.message.contains(
            "use comes_out \"The phone comes out by hand\" answered no (the check on the model had passed)"
        ),
        "{}",
        fix.message
    );
    let table = states(&f, v2, &result);
    assert_eq!(table["comes_out"].0, "not_met_by_print");
    assert_eq!(table["flat"].0, "not_met_by_print");

    // PETG chosen now: the PLA prints prove nothing.
    let mut settings = f.core.settings_get().await.unwrap();
    settings.material.id = "petg-generic".into();
    settings.material.family = "PETG".into();
    f.core.settings_set(settings).await.unwrap();
    let table = states(&f, v2, &result);
    assert_eq!(table["comes_out"].0, "checked");
    assert_eq!(table["flat"].0, "cannot_check");
}
