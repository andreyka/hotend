//! Regression cases for ordinary chat edits. Shape measurements come from the engine,
//! and the core retains the old targets even when the new solid passes its own checks.
#![allow(clippy::unwrap_used)]

use super::*;
use serde_json::json;

fn tray(kind: &str, provenance: &str) -> EngineResult {
    serde_json::from_value(json!({
        "protocol":0, "op":"build", "status":"ok",
        "params":{"width":45.0},
        "param_specs":{"width":{"default":45.0,"unit":"mm","label":"Width","provenance":"measured"}},
        "checks":[{
            "id":"contract", "part":"tray", "status":"pass", "severity":"error", "message":"met",
            "data":{"kind":"requirement","requirement":"room","requirement_kind":kind,
                "parts":["tray"],"params":["width"],"met":true,"provenance":provenance,
                "target_sha256":"old"}
        }]
    })).unwrap()
}

/// The new check passes, but its target or its evidence changed.
fn change(old: &EngineResult, fields: Value) -> EngineResult {
    let mut new = old.clone();
    let row = &mut new.checks[0].data;
    row["target_sha256"] = json!("new");
    row.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    new
}

fn rejects(old: &EngineResult, new: &EngineResult) {
    let failure = validate(4, old, new, None).unwrap_err();
    assert_eq!(failure.code(), "design_conflict");
    assert!(failure.to_string().contains("version 4"));
}

#[test]
fn cavity_and_envelope_limits_hold_axis_by_axis() {
    for source in ["guessed", "measured", "standard", "calibrated"] {
        let mut old = tray("cavity_min", source);
        old.checks[0].data["size"] = json!([14.5, 50.5, 8]);
        for weaker in [
            json!([14.5, 50.5, 5]),
            json!([50.5, 14.5, 8]),
            json!([14.5, 50.5]),
            json!([15, 51, null]),
        ] {
            rejects(&old, &change(&old, json!({"size":weaker})));
        }
        validate(4, &old, &change(&old, json!({"size":[15,51,8]})), None).unwrap();
    }
    let mut old = tray("outer_max", "measured");
    old.checks[0].data["size"] = json!([45, 40, 12]);
    rejects(&old, &change(&old, json!({"size":[44,40,13]})));
    validate(4, &old, &change(&old, json!({"size":[44,40,11]})), None).unwrap();
}

#[test]
fn a_pocket_may_get_deeper_or_wider_but_cannot_move_or_shrink() {
    let old = change(
        &tray("cylinder_min", "measured"),
        json!({
            "diameter":68,"depth":8,"center":[0,0,2],"axis":"+z"
        }),
    );
    for fields in [
        json!({"diameter":67,"depth":12}),
        json!({"depth":5}),
        json!({"center":[0,0,3]}),
        json!({"axis":"-z"}),
    ] {
        rejects(&old, &change(&old, fields));
    }
    validate(
        4,
        &old,
        &change(&old, json!({"diameter":70,"depth":9})),
        None,
    )
    .unwrap();
    let mut wall = tray("wall_min", "standard");
    wall.checks[0].data["value"] = json!(1.8);
    rejects(&wall, &change(&wall, json!({"value":1.6})));
    validate(4, &wall, &change(&wall, json!({"value":2.0})), None).unwrap();
}

#[test]
fn deletion_relabelling_and_loss_of_evidence_do_not_count_as_repairs() {
    let mut old = tray("cavity_min", "measured");
    old.checks[0].data["size"] = json!([45, 40, 12]);
    for fields in [
        json!({"requirement":"other"}),
        json!({"provenance":"guessed"}),
        json!({"provenance":"style"}),
        json!({"met":null}),
        json!({"met":false}),
        json!({"params":[]}),
        json!({"parts":["lid"]}),
        json!({"requirement_kind":"dimension"}),
    ] {
        rejects(&old, &change(&old, fields));
    }
    let mut next = old.clone();
    next.checks[0].status = CheckStatus::Warn;
    rejects(&old, &next);
    next.checks.clear();
    rejects(&old, &next);
    let mut style = old;
    style.checks[0].data["provenance"] = json!("style");
    validate(4, &style, &next, None).unwrap();
}

#[test]
fn targets_without_a_known_order_need_the_original_digest() {
    for kind in [
        "reference_fit",
        "stability",
        "keepout_box",
        "fit",
        "future_kind",
    ] {
        let old = tray(kind, "standard");
        validate(4, &old, &old, None).unwrap();
        rejects(&old, &change(&old, json!({"reference":"other"})));
    }
}

#[test]
fn the_declaration_and_the_value_in_use_are_both_protected() {
    for source in ["measured", "calibrated", "standard", "web"] {
        let mut old = tray("cavity_min", "style");
        old.param_specs.get_mut("width").unwrap().provenance = source.into();
        let mut next = old.clone();
        next.params.insert("width".into(), 40.0);
        rejects(&old, &next);
        assert!(validate(4, &old, &next, Some("width")).is_err());
        next.params.clear();
        rejects(&old, &next);
        for change in ["label", "unit", "default", "provenance", "source"] {
            let mut next = old.clone();
            let spec = next.param_specs.get_mut("width").unwrap();
            match change {
                "label" => spec.label = "Depth".into(),
                "unit" => spec.unit = "cm".into(),
                "default" => spec.default = 40.0,
                "provenance" => spec.provenance = "style".into(),
                _ => spec.source = Some("r1".into()),
            }
            rejects(&old, &next);
        }
        let mut next = old.clone();
        next.param_specs.get_mut("width").unwrap().min = Some(42.0);
        validate(4, &old, &next, None).unwrap();
        next.param_specs.clear();
        rejects(&old, &next);
    }
}

#[test]
fn only_an_explicit_slider_edit_may_reset_a_saved_style_value() {
    let mut defaults = tray("cavity_min", "style");
    defaults.param_specs.get_mut("width").unwrap().provenance = "style".into();
    let mut adjusted = defaults.clone();
    adjusted.params.insert("width".into(), 50.0);
    validate(4, &defaults, &adjusted, Some("width")).unwrap();
    rejects(&adjusted, &defaults);
    assert!(validate(4, &adjusted, &defaults, Some("height")).is_err());
    validate(4, &adjusted, &defaults, Some("width")).unwrap();
}

#[test]
fn a_guess_can_be_tuned_but_cannot_be_disguised_as_a_measurement() {
    let mut old = tray("cavity_min", "style");
    old.param_specs.get_mut("width").unwrap().provenance = "guessed".into();
    let mut next = old.clone();
    next.params.insert("width".into(), 43.0);
    validate(4, &old, &next, Some("width")).unwrap();
    for tag in ["measured", "calibrated", "style", "standard"] {
        let mut mislabeled = old.clone();
        mislabeled.param_specs.get_mut("width").unwrap().provenance = tag.into();
        rejects(&old, &mislabeled);
    }
    next.param_specs.clear();
    rejects(&old, &next);
}

fn fitted(kind: &str) -> EngineResult {
    let mut old = tray(kind, "measured");
    old.checks[0].data["reference"] = json!("block");
    old.components.push(serde_json::from_value(json!({
        "id":"block","name":"Block","kind":"block","frame":"xyz","size":[45,60,8],
        "provenance":"guessed","sources":{"width":{"kind":"parameter"}},
        "numbers":3,"features":[],"used_features":[],"proven":false,"unverified":[],
        "questions":[],"body":{"source":{"declared":true},"size":[45,60,8],"provenance":"guessed"}
    })).unwrap());
    old.checks.push(
        serde_json::from_value(json!({
            "id":"reference_fit","status":"pass","severity":"error","message":"fits",
            "data":{"kind":"pocket","reference":"block","pocket":"seat","fit_class":"slide",
            "path_clear":true,"reference_provenance":"guessed","direction":[0,0,1]}
        }))
        .unwrap(),
    );
    old
}

#[test]
fn a_matching_hash_does_not_authorize_a_different_body_or_missing_pocket() {
    for kind in ["reference_fit", "stability"] {
        let old = fitted(kind);
        let mut moved = old.clone();
        moved.checks[1].data["direction"] = json!([0, 1, 0]);
        moved.checks[1].data["offset"] = json!(0.35);
        validate(4, &old, &moved, None).unwrap();
        assert!(crate::review_cycle::regression(&old, &moved).is_none());

        let mut next = old.clone();
        next.components[0].size.swap(0, 1);
        rejects(&old, &next);
        assert!(crate::review_cycle::regression(&old, &next).is_some());
        next.components.clear();
        rejects(&old, &next);

        let mut next = old.clone();
        next.components[0].sources = json!({"other":{"kind":"parameter"}});
        rejects(&old, &next);
        let mut next = old.clone();
        next.components[0].provenance = "measured".into();
        rejects(&old, &next);
        let mut next = old.clone();
        next.checks[1].data["path_clear"] = json!(false);
        rejects(&old, &next);
        let mut next = old.clone();
        next.checks[1].status = CheckStatus::Warn;
        rejects(&old, &next);
        next.checks.pop();
        rejects(&old, &next);
    }
}
