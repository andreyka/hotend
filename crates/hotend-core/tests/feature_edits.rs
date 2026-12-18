//! Verify production feature operations through real confined jobs, including bad edits.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use hotend_core::{CoreConfig, EngineStatus, gateway::RunSession};
use serde_json::json;

const SCRIPT: &str = include_str!("../../../docs/examples/modular_cable_box.py");
const LID: &str = "def make_lid(p, outer, post, radius, bottom):";

#[tokio::test]
async fn a_lid_edit_preserves_the_body_and_slider_and_can_be_undone_in_isolation() {
    let Some(t) = common::open_core(
        "a_lid_edit_preserves_the_body_and_slider_and_can_be_undone_in_isolation",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Cable box").await.unwrap();
    let p = &project.id;
    let gateway = core.gateway();
    let run = RunSession::new("design", p, p);
    let built = gateway
        .call(&run, "write_model_code", json!({"code":SCRIPT}))
        .await;
    assert!(built.ok, "{:?}", built.error);
    let first = core.version_get(p, 1).await.unwrap();
    assert_eq!(first.result.status, EngineStatus::Ok);
    let list = gateway.call(&run, "list_features", json!({})).await;
    assert!(list.ok, "{:?}", list.error);
    let index = list.text_content();
    assert!(
        index.contains("Version 1")
            && index.contains("make_lid(")
            && index.contains("parameter width")
            && index.contains("requirement lid_snaps | checks parts box, lid")
            && index.contains("parameter cable | used by cut_cable_exit | may affect box, lid")
            && index.contains("preserve_parts")
            && !index.contains("Partial map"),
        "{index}"
    );
    assert!(!index.contains("return ") && !index.contains("build123d"));
    let lid = SCRIPT[SCRIPT.find(LID).unwrap()..]
        .split("\n\ndef join_pair")
        .next()
        .unwrap()
        .trim();
    let label = lid.replace(
        "return lid",
        "return lid - Pos(0, 0, p.height + LID - 0.5) * Box(30, 12, 1, align=bottom)",
    );
    let patch = |version: u32, replacement: &str, preserve: &str| {
        json!({
            "version":version, "preserve_parts":[preserve],
            "edits":[{"kind":"function","name":"make_lid","replacement":replacement}]
        })
    };
    let wide = core.parameter_set(p, None, "width", 127.0).await.unwrap();
    assert_eq!(wide.version.unwrap().number, 2);
    let edit = RunSession::new("add-label", p, p);
    let stale = gateway
        .call(&edit, "edit_features", patch(1, &label, "box"))
        .await;
    assert!(!stale.ok && stale.error.unwrap().code == "design_conflict");
    let other_depth = label.replace("LID - 0.5", "LID - 0.25");
    let pair = gateway
        .call(
            &edit,
            "compare_designs",
            json!({
                "version":2, "preserve_parts":["box"], "candidates":[
                    {"edits":patch(2,&label,"box")["edits"]},
                    {"edits":patch(2,&other_depth,"box")["edits"]}
                ]
            }),
        )
        .await;
    assert!(
        pair.ok && pair.text_content().contains("Comparison only"),
        "{:?} {}",
        pair.error,
        pair.text_content()
    );
    assert_eq!(
        core.project_get(p, None)
            .await
            .unwrap()
            .project
            .current_version,
        Some(2)
    );
    let changed = gateway
        .call(&edit, "edit_features", patch(2, &label, "box"))
        .await;
    assert!(
        changed.ok && changed.text_content().contains("status: ok"),
        "{:?} {}",
        changed.error,
        changed.text_content()
    );
    let after = core.version_get(p, 3).await.unwrap();
    assert_eq!(after.version.origin, "edit_features");
    assert_eq!(after.version.parent, Some(2));
    assert!(after.version.note.contains("make_lid"));
    assert_eq!(after.result.params["width"], 127.0);
    assert_eq!(after.result.param_specs["width"].provenance, "guessed");
    assert!(
        after
            .result
            .checks
            .iter()
            .any(|c| c.id == "preserved_part" && c.part.as_deref() == Some("box"))
    );
    assert_eq!(
        std::fs::read_to_string(after.dir.join("model.py")).unwrap(),
        SCRIPT.replace(lid, &label)
    );
    let volume = |parts: &[hotend_core::engine::PartSummary], name: &str| {
        parts.iter().find(|p| p.name == name).unwrap().volume
    };
    assert!(
        (volume(&wide.result.parts, "lid") - volume(&after.result.parts, "lid") - 180.).abs()
            < 1e-5
    );
    assert_eq!(
        volume(&wide.result.parts, "box"),
        volume(&after.result.parts, "box")
    );
    // A genuine change to a protected part and an interference each fail independently.
    let other = lid.replace(
        "return lid",
        "return lid + Pos(0, p.depth/2 + p.wall/2, p.height-5) * Box(10, p.wall, 6, align=bottom)",
    );
    for (candidate, keep, reason) in [
        (lid, "lid", "preserved_part"),
        (other.as_str(), "box", "parts_do_not_intersect"),
    ] {
        let failed = gateway
            .call(&edit, "edit_features", patch(3, candidate, keep))
            .await;
        assert!(
            failed.ok
                && failed.text_content().contains("status: check_error")
                && failed.text_content().contains(reason),
            "{:?} {}",
            failed.error,
            failed.text_content()
        );
        assert_eq!(
            core.project_get(p, None)
                .await
                .unwrap()
                .project
                .current_version,
            Some(3)
        );
    }
    let restored = gateway
        .call(
            &edit,
            "edit_features",
            json!({"version":3,"restore_from":1,
        "edits":[{"kind":"function","name":"make_lid"}],"preserve_parts":["box"]}),
        )
        .await;
    assert!(
        restored.ok && restored.text_content().contains("status: ok"),
        "{:?} {}",
        restored.error,
        restored.text_content()
    );
    let reverted = core.version_get(p, 4).await.unwrap();
    assert_eq!(reverted.result.params["width"], 127.0);
    assert_eq!(reverted.version.code_sha256, first.version.code_sha256);
    assert_eq!(reverted.result.parts, wide.result.parts);
    assert!(core.print_jobs(p).await.unwrap().is_empty());
}

#[tokio::test]
async fn linked_parameter_and_requirement_updates_are_atomic() {
    let Some(t) = common::open_core(
        "linked_parameter_and_requirement_updates_are_atomic",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let project = t.core.project_create("Measured cable slot").await.unwrap();
    let p = &project.id;
    let gateway = t.core.gateway();
    let run = RunSession::new("measure", p, p);
    assert!(
        gateway
            .call(&run, "write_model_code", json!({"code":SCRIPT}))
            .await
            .ok
    );
    let run = RunSession::new("enlarge-cable-path", p, p);
    let edits = json!([
        {"kind":"parameter","name":"cable","replacement":json!({"default":13.0,"unit":"mm","label":"Cable slot","provenance":"guessed"}).to_string()},
        {"kind":"requirement","name":"cables_pass","replacement":json!({"id":"cables_pass","kind":"keepout_box","part":"box","center":[0.0,0.0,10.5],"size":[220.0,13.0,13.0],"params":["cable"],"provenance":"guessed"}).to_string()}
    ]);
    let mut invalid = edits.clone();
    invalid[1]["name"] = json!("not_a_requirement");
    let outcome = gateway
        .call(&run, "edit_features", json!({"version":1,"edits":invalid}))
        .await;
    assert!(!outcome.ok);
    assert_eq!(
        t.core
            .project_get(p, None)
            .await
            .unwrap()
            .project
            .current_version,
        Some(1)
    );
    // Raising the target alone must fail on the actual walls. The aperture
    // is still 12 mm until the related parameter changes too.
    let blocked = gateway
        .call(
            &run,
            "edit_features",
            json!({"version":1, "edits":[edits[1]]}),
        )
        .await;
    assert!(
        !blocked.ok
            && blocked
                .error
                .as_ref()
                .is_some_and(|e| e.code == "design_conflict" && e.message.contains("cables_pass")),
        "{:?} {}",
        blocked.error,
        blocked.text_content()
    );
    assert_eq!(
        t.core
            .project_get(p, None)
            .await
            .unwrap()
            .project
            .current_version,
        Some(1)
    );
    let outcome = gateway
        .call(
            &run,
            "edit_features",
            json!({"version":1,"edits":edits,"preserve_parts":["lid"]}),
        )
        .await;
    assert!(
        outcome.ok && outcome.text_content().contains("status: ok"),
        "{:?} {}",
        outcome.error,
        outcome.text_content()
    );
    let saved = t.core.version_get(p, 2).await.unwrap();
    assert_eq!(saved.result.params["cable"], 13.0);
    let passage = saved
        .result
        .checks
        .iter()
        .find(|c| c.data["requirement"] == "cables_pass")
        .unwrap();
    assert_eq!(passage.data["met"], true);
    assert_eq!(passage.data["intrusion_mm3"].as_f64(), Some(0.0));
    assert!(saved.version.note.contains("cables_pass") && saved.version.note.contains("cable"));
    assert_eq!(
        t.core.version_get(p, 1).await.unwrap().result.params["cable"],
        12.0
    );
}

#[tokio::test]
async fn linked_offset_rechecks_both_parts_without_broadening_a_local_edit() {
    let Some(t) = common::open_core(
        "linked_offset_rechecks_both_parts_without_broadening_a_local_edit",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let project = t.core.project_create("Offset plates").await.unwrap();
    let gateway = t.core.gateway();
    let run = RunSession::new("plates", &project.id, &project.id);
    let code = r#"
from build123d import Box, Pos
PARAMS = {}
CONTRACT = {"name": "Plates", "parts": ["a", "b"], "requirements": [
    {"id": "span", "kind": "offset", "between": ["a", "b"], "axis": "z",
     "bounds": ["min", "max"], "value": 4, "provenance": "guessed"}]}
USE = {"kind": "other", "purpose": "Two plates in a common envelope", "characteristics": [
    {"id": "profile", "what": "Fits the vertical space", "feature": "plates",
     "proof": {"requirement": "span"}}]}
def blank(p):
    return Box(18, 18, 4)
def first(p):
    return blank(p)
def second(p):
    return Pos(25, 0, 0) * Box(16, 16, 4)
def build(p, ctx):
    return {"a": first(p), "b": second(p)}
"#;
    let built = gateway
        .call(&run, "write_model_code", json!({"code":code}))
        .await;
    assert!(built.ok, "{:?} {}", built.error, built.text_content());
    let list = gateway.call(&run, "list_features", json!({})).await;
    assert!(list.ok, "{:?}", list.error);
    let text = list.text_content();
    assert!(
        text.contains("requirement span | checks parts a, b"),
        "{text}"
    );
    assert!(
        text.contains("function blank(p) | used by first | may affect a | recheck span"),
        "{text}"
    );
    assert!(
        text.contains("function second(p) | may affect b | recheck span"),
        "{text}"
    );

    // The reviewer may request a geometric repair, never a new target or a restore.
    let fix = RunSession::new("plate-fix", &project.id, &project.id).with_fix(true);
    for edit in [
        json!({"version":1,"edits":[{"kind":"requirement","name":"span","replacement":"{}"}]}),
        json!({"version":1,"edits":[{"kind":"parameter","name":"height","replacement":"{}"}]}),
        json!({"version":1,"restore_from":1,"edits":[{"kind":"function","name":"first"}]}),
    ] {
        let reply = gateway.call(&fix, "edit_features", edit).await;
        assert!(
            !reply.ok
                && reply
                    .error
                    .unwrap()
                    .message
                    .contains("existing functions only")
        );
    }
}
