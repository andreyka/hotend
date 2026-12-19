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
fn a_position_pins_the_side_and_frame_in_addition_to_the_value() {
    let old = change(
        &tray("position", "measured"),
        json!({"axis":"x","bound":"min","value":-9,"tolerance":0.1}),
    );
    assert!(validate(4, &old, &old, None).is_ok());
    for field in [
        json!({"bound":"max"}),
        json!({"axis":"y"}),
        json!({"requirement_kind":"dimension"}),
    ] {
        let replacement = change(&old, field);
        let replacement = change(&replacement, json!({"target_sha256":"different"}));
        assert!(validate(4, &old, &replacement, None).is_err());
    }
}

#[test]
fn a_new_brief_can_use_estimates_without_overwriting_a_working_path_with_a_known_collision() {
    let brief = DesignTurn::for_maker("Widen the cable exit a little");
    for kind in [
        "keepout_box",
        "through_bore",
        "position",
        "d_shaft",
        "interface",
        "thread_pair",
        "cavity_min",
        "cylinder_min",
        "outer_max",
    ] {
        let mut old = tray(kind, "guessed");
        old.param_specs.get_mut("width").unwrap().provenance = "guessed".into();
        old.checks[0].status = CheckStatus::Warn;
        let mut blocked = change(&old, json!({"met":false}));
        blocked.checks[0].message = format!(
            "{}\nblocked at z=49.5 mm\n{}",
            "x".repeat(130),
            "y".repeat(500)
        );
        let failure = check(1, &old, &blocked, None, Some(&brief)).unwrap_err();
        assert_eq!(failure.code(), "design_conflict");
        assert!(failure.to_string().contains("room"));
        assert!(failure.to_string().contains("blocked at z=49.5 mm"));
        assert!(!failure.to_string().contains('\n'));
        assert!(!failure.to_string().contains(&"y".repeat(290)));
        let unknown = change(&old, json!({"met":null}));
        check(1, &old, &unknown, None, Some(&brief)).unwrap();
        check(1, &old, &blocked, Some("width"), Some(&brief)).unwrap();
        check(
            1,
            &old,
            &change(&old, json!({"met":true})),
            None,
            Some(&brief),
        )
        .unwrap();
    }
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

#[test]
fn only_a_matching_maker_correction_releases_a_measured_parameter() {
    let old = tray("wall_min", "style");
    let mut next = old.clone();
    next.params.insert("width".into(), 47.0);
    for line in [
        "set width to 47 mm",
        "Please change the width to 47mm.",
        "other notes\nlock width=47 mm",
    ] {
        let maker = DesignTurn::for_maker(line);
        maker.explicit(&next).unwrap();
        check(2, &old, &next, None, Some(&maker)).unwrap();
        assert!(check(2, &old, &next, None, None).is_err());
    }
    for line in [
        "make it rounder",
        "I meant 47 mm",
        "do not set width to 47 mm",
        "change width to 47 mm?",
        "set depth to 47 mm",
        "set width to 45 mm",
        "set width to 47 g",
        "set width to nan mm",
        "> set width to 47 mm",
    ] {
        let maker = DesignTurn::for_maker(line);
        assert!(check(2, &old, &next, None, Some(&maker)).is_err(), "{line}");
    }
    let correction = DesignTurn::for_maker("Set width to 47 mm");
    assert!(check(2, &old, &old, None, Some(&correction)).is_err());
    next.param_specs.get_mut("width").unwrap().label = "Height".to_owned();
    assert!(check(2, &old, &next, None, Some(&correction)).is_err());
}

#[test]
fn explicit_targets_are_independent_of_the_first_generated_declaration() {
    let good = change(&tray("cavity_min", "measured"), json!({"size":[45,40,10]}));
    let request =
        DesignTurn::for_maker("lock width = 45 mm\nlock cavity_min room tray = 45 x 40 x 10 mm");
    request.explicit(&good).unwrap();
    for fields in [
        json!({"provenance":"style"}),
        json!({"met":false}),
        json!({"size":[40,45,10]}),
        json!({"size":[45,40,9]}),
    ] {
        assert!(request.explicit(&change(&good, fields)).is_err());
    }
    let mut missing = good.clone();
    missing.checks.clear();
    assert!(request.explicit(&missing).is_err());
    let record = record(
        &good,
        None,
        Some("r1"),
        Some(Edit {
            design: &request,
            parameter: None,
        }),
    );
    assert_eq!(record["requirements"][0]["size"], json!([45, 40, 10]));
    assert_eq!(record["maker_instructions"]["width"]["lock"]["value"], 45.0);
    assert!(
        DesignTurn::for_maker("lock width=45 mm\nlock width=46 mm")
            .explicit(&good)
            .is_err()
    );
}

#[test]
fn an_authorized_envelope_change_preserves_part_kind_and_other_inputs() {
    let old = change(&tray("cavity_min", "measured"), json!({"size":[45,40,12]}));
    let next = change(&old, json!({"size":[45,40,10]}));
    let correction = DesignTurn::for_maker("lock cavity_min room tray = 45 × 40 × 10 mm");
    correction.explicit(&next).unwrap();
    check(1, &old, &next, None, Some(&correction)).unwrap();
    assert!(check(1, &old, &next, None, None).is_err());
    let mut unrelated = next.clone();
    unrelated.params.insert("width".into(), 40.);
    assert!(check(1, &old, &unrelated, None, Some(&correction)).is_err());
    let mut wrong_part = next.clone();
    wrong_part.checks[0].part = Some("lid".into());
    assert!(correction.explicit(&wrong_part).is_err());
    let wrong_kind = change(&next, json!({"requirement_kind":"outer_max"}));
    assert!(correction.explicit(&wrong_kind).is_err());
}

#[test]
fn a_bore_cannot_be_weakened_when_the_diameter_did_not_change() {
    for provenance in ["measured", "guessed"] {
        let mut base = tray("through_bore", provenance);
        base.checks[0].data["diameter"] = json!(5.);
        rejects(&base, &change(&base, json!({"center":[5,1,0]})));
        rejects(&base, &change(&base, json!({"position_tolerance":2.})));
    }
}

#[test]
fn conflicts_show_the_original_target_without_claiming_it_was_verified() {
    let mut named = tray("dimension", "measured");
    let row = &mut named.checks[0];
    assert_eq!(target_summary(row), r#""measured dimension""#);
    row.data["value"] = json!(45.0);
    row.data["tolerance"] = json!(0.05);
    row.data["note"] = json!("private text");
    row.data["met"] = Value::Null;
    let changed = change(&named, json!({"value": 44.5}));
    let error = validate(2, &named, &changed, None).unwrap_err().to_string();
    assert!(error.contains("target 45.0 +/-0.05 mm (unverified)"));
    assert!(error.contains(r#"on "tray""#));
    assert!(!error.contains("private text") && !error.contains("44.5"));
}

#[test]
fn a_bore_summary_keeps_both_tolerances_and_the_minimum_wall() {
    let base = change(
        &tray("through_bore", "calibrated"),
        json!({"diameter":4.632,"length":2.0,"center":[1.0,-25.0,9.0],"axis":"x",
            "tolerance":0.01,"position_tolerance":0.02,"min_wall":1.25}),
    );
    let target = target_summary(&base.checks[0]);
    assert!(target.contains("[1.0,-25.0,9.0]"));
    assert!(target.contains("+/-0.01 pos tol 0.02 min wall 1.25 mm"));
}

#[test]
fn a_legacy_reference_can_gain_its_name_only_when_the_target_matches() {
    for kind in ["reference_fit", "stability"] {
        let old = tray(kind, "measured");
        let mut named = old.clone();
        named.checks[0].data["reference"] = json!("phone");
        validate(2, &old, &named, None).unwrap();
        assert!(crate::review_cycle::regression(&old, &named).is_none());
        rejects(&named, &old);
        assert!(crate::review_cycle::regression(&named, &old).is_some());
        named.checks[0].data["target_sha256"] = json!("another");
        rejects(&old, &named);
        assert!(crate::review_cycle::regression(&old, &named).is_some());
    }
}

#[test]
fn only_explicit_unbuilt_locks_survive_a_clarification() {
    let plate = tray("dimension", "style");
    let pending = vec![
        "Please lock width = 45 mm\nset depth to 7 mm".to_owned(),
        "lock width = 42 mm\n~~~\nlock depth = 1 mm\n~~~".to_owned(),
    ];
    let old = DesignTurn::for_maker("A tray.").with_pending(pending.clone());
    old.explicit(&plate).unwrap();
    assert_eq!(old.directives.len(), 1);
    for message in [
        "Lock width = 47 mm",
        "Set width to 47 mm",
        "Set width to 45 g",
    ] {
        let new = DesignTurn::for_maker(message).with_pending(pending.clone());
        assert!(new.explicit(&plate).is_err());
    }
    let quoted = DesignTurn::for_maker(
        "\x60\x60\x60txt\nset width to 48 mm\n\x60\x60\x60\n> lock width = 48 mm",
    );
    assert!(quoted.directives.is_empty());
}

#[test]
fn export_compatibility_is_selected_by_the_maker_not_source_examples() {
    let directive = "Allowed builtins: abs, sum";
    assert!(DesignTurn::target(directive).is_some());
    assert!(DesignTurn::target(&format!("> {directive}")).is_none());
    assert!(DesignTurn::target(&format!("~~~\n{directive}\n~~~")).is_none());
    assert!(DesignTurn::target("design a tray with builtins").is_none());
}

#[test]
fn dimension_rules_survive_rewrites_and_need_fresh_named_maker_permission() {
    let mut old = tray("outer_max", "measured");
    let row = &mut old.checks[0];
    row.id = "design_laws".to_owned();
    row.data = json!({"law":"room", "params":["width"], "range":"holds",
        "current_met":true, "target_sha256":"original"});
    let audit = record(&old, None, None, None);
    assert_eq!(audit["dimension_rules"][0]["law"], "room");
    let mut slider = old.clone();
    let spec = slider.param_specs.get_mut("width").unwrap();
    spec.provenance = "style".into();
    spec.min = Some(40.);
    spec.max = Some(55.);
    let mut narrower = slider.clone();
    narrower.param_specs.get_mut("width").unwrap().min = Some(43.);
    rejects(&slider, &narrower);
    let mut linked = slider.clone();
    let mut other = linked.checks[0].clone();
    other.data["law"] = json!("depth");
    linked.checks.push(other);
    let reason = validate(4, &linked, &narrower, None)
        .unwrap_err()
        .to_string();
    assert!(reason.contains(r#""room" (restore "width" to 40..55"#));
    assert!(reason.contains(r#""depth" (restore missing rule)"#));
    assert!(!reason.contains("ask the maker"));
    let mut removed = old.clone();
    removed.checks.clear();
    let weaker = change(&old, json!({}));
    validate(4, &old, &old, None).unwrap();
    rejects(&old, &removed);
    rejects(&old, &weaker);
    assert!(
        validate(4, &old, &weaker, None)
            .unwrap_err()
            .to_string()
            .contains("original formula")
    );
    let edit = |new: &EngineResult, msg: &str| {
        let turn = DesignTurn::for_maker(msg).with_pending(vec!["remove law room".into()]);
        check(4, &old, new, None, Some(&turn))
    };
    for msg in [
        "",
        "remove law other",
        "change law room",
        "> remove law room",
        "~~~\nremove law room\n~~~",
        "remove law room\nchange law room",
    ] {
        assert!(edit(&removed, msg).is_err());
    }
    edit(&removed, "remove law room").unwrap();
    assert!(edit(&weaker, "remove law room").is_err());
    edit(&weaker, "change law room").unwrap();
    let mut changed = old.clone();
    changed.params.insert("width".into(), 36.);
    assert!(edit(&changed, "change law room").is_err());
}

#[test]
fn maker_extent_requires_the_right_solid_axis_and_measurement_even_on_the_first_write() {
    let lock = "lock dimension room tray x = 45 +/- 0.1 mm";
    let turn = DesignTurn::for_maker("Proceed").with_pending(vec![lock.into()]);
    let mut model = tray("dimension", "measured");
    assert!(turn.explicit(&model).is_err());
    let data = &mut model.checks[0].data;
    data["axis"] = json!("x");
    data["value_decimal"] = json!("45.0");
    data["tolerance_decimal"] = json!("0.1");
    data["actual_decimal"] = json!("44.95");
    turn.explicit(&model).unwrap();
    let mut earlier = model.checks[0].clone();
    earlier.data["axis"] = Value::Null;
    earlier.data["met"] = Value::Null;
    assert!(turn.replaces_requirement(&earlier, &model.checks[0]));
    earlier.data["axis"] = json!("y");
    assert!(!turn.replaces_requirement(&earlier, &model.checks[0]));
    for endpoint in ["44.9", "45.1"] {
        model.checks[0].data["actual_decimal"] = json!(endpoint);
        turn.explicit(&model).unwrap();
    }
    for (k, v) in [
        ("axis", "z"),
        ("value_decimal", "44.9"),
        ("tolerance_decimal", "0.2"),
        ("actual_decimal", "45.10001"),
    ] {
        let mut bypass = model.clone();
        bypass.checks[0].data[k] = json!(v);
        assert!(turn.explicit(&bypass).is_err(), "{k}");
    }
}

#[test]
fn a_repair_cannot_drop_a_loaded_stand_check_or_skip_the_tap() {
    let mut old = tray("stability", "guessed");
    old.checks[0].data["stability"] = json!({
        "holds_at":["0.2","1"],"fills":{"0.2":{"tap_checked":true},"1":{"tap_checked":true}}
    });
    let mut revised = old.clone();
    revised.checks[0].data["stability"]["fills"]["1"]["inside_mm"] = json!(12);
    validate(4, &old, &revised, None).unwrap();
    assert!(crate::review_cycle::regression(&old, &revised).is_none());
    for weakened in ["fill", "tap", "drop"] {
        let mut next = revised.clone();
        match weakened {
            "fill" => next.checks[0].data["stability"]["holds_at"] = json!(["1"]),
            "tap" => next.checks[0].data["stability"]["fills"]["1"]["tap_checked"] = json!(false),
            _ => next.checks.clear(),
        }
        rejects(&old, &next);
        assert!(crate::review_cycle::regression(&old, &next).is_some());
        // A fresh maker turn can choose a different use. A direct slider edit
        // also stays available without weakening any measured locks.
        check(4, &old, &next, None, Some(&DesignTurn::default())).unwrap();
        validate(4, &old, &next, Some("angle")).unwrap();
    }
}

#[test]
fn a_rewrite_keeps_the_proof_for_an_estimated_fit() {
    let mut old = tray("reference_fit", "guessed");
    old.use_brief = Some(
        serde_json::from_value(json!({
            "kind":"stand","purpose":null,"purpose_cut":false,"holds":"device","needs":[],
            "family":"PLA","families":[],"sources":[],"material":null,
            "characteristics":[{"id":"goes_in","what":"Fits","what_cut":false,"feature":"opening",
                "feature_cut":false,"part":"tray","state":"on_guess","by":"contract:room/insertion",
                "proof":{"kind":"requirement","ref":"room","aspect":"insertion","why":null,
                         "why_cut":false},"next":null}]
        }))
        .unwrap(),
    );
    let mut next = old.clone();
    next.use_brief.as_mut().unwrap().characteristics[0].state = "checked".into();
    validate(4, &old, &next, None).unwrap();
    assert!(crate::review_cycle::regression(&old, &next).is_none());
    rejects(&next, &old);
    next.use_brief.as_mut().unwrap().characteristics[0].state = "not_checked".into();
    rejects(&old, &next);
    assert!(crate::review_cycle::regression(&old, &next).is_some());
    next.use_brief = None;
    rejects(&old, &next);
}

#[test]
fn mechanical_fit_keeps_the_complete_target_and_stores_motion_limits() {
    for (kind, fields, snippet) in [
        (
            "d_shaft",
            json!({"diameter":4,"flat":1.5,"flat_angle_deg":90,"max_play_deg":10, "center":[0,0,4]}),
            "play <= 10 deg",
        ),
        (
            "interface",
            json!({"behavior":"drive","axis":"y","origin":[1,2,3],"max_play_deg":4}),
            "max_play_deg=4",
        ),
        (
            "thread_pair",
            json!({ "centers":[[0,0,4],[0,0,8]],"pitch":1.35,"starts":2,"hand":"right","phase_deg":30}),
            "pitch 1.35",
        ),
    ] {
        for source in ["guessed", "measured", "standard"] {
            let mut model = change(&tray(kind, source), fields.clone());
            let row = &mut model.checks[0].data;
            row["target_sha256"] = json!("original");
            row["min_gap"] = json!(0.02);
            row["max_gap"] = json!(0.15);
            let audit = record(&model, None, None, None);
            let saved = &audit["requirements"][0];
            for (field, value) in fields.as_object().unwrap() {
                assert_eq!(saved[field], *value);
            }
            assert_eq!(saved["max_gap"], json!(0.15));
            assert!(target_summary(&model.checks[0]).contains(snippet));
            rejects(&model, &change(&model, json!({"max_gap":0.4})));
            if source != "guessed" {
                let maker = DesignTurn::for_maker("Change the radial clearance to 0.4 mm");
                assert!(
                    check(
                        1,
                        &model,
                        &change(&model, json!({"max_gap":0.4})),
                        None,
                        Some(&maker)
                    )
                    .is_err()
                );
            }
        }
    }
}

#[test]
fn automatic_edits_keep_interface_targets_even_if_the_original_was_an_estimate() {
    let mut old = tray("interface", "guessed");
    old.checks[0].status = CheckStatus::Warn;
    old.checks[0].data["behavior"] = json!("slide");
    old.checks[0].data["travel_mm"] = json!(14);
    old.checks[0].data["parts"] = json!(["tray", "rail"]);
    for met in [json!(false), Value::Null] {
        let mut weaker = old.clone();
        weaker.checks[0].data["met"] = met;
        rejects(&old, &weaker);
        assert!(crate::review_cycle::regression(&old, &weaker).is_some());
    }
    let shorter = change(&old, json!({"travel_mm":2}));
    rejects(&old, &shorter);
    assert!(crate::review_cycle::regression(&old, &shorter).is_some());
    let mut missing = old.clone();
    missing.checks.clear();
    rejects(&old, &missing);
    // A guessed goal can be revised by the maker. A positive inferred
    // observation alone never locks the design to a particular construction.
    check(4, &old, &shorter, None, Some(&DesignTurn::default())).unwrap();
    old.checks[0].id = "fit_pairs".into();
    old.checks[0].data = json!({"kind":"functional_probe", "behavior":"drive",
        "parts":["tray","rail"], "met":true});
    validate(4, &old, &missing, None).unwrap();
    assert!(crate::review_cycle::regression(&old, &missing).is_none());
}

#[test]
fn clear_motion_keeps_its_geometric_shaft_evidence_across_automatic_rewrites() {
    let mut old = tray("interface", "measured");
    let row = &mut old.checks[0];
    row.id = "motion".into();
    row.part = None;
    row.data = json!({"scope":"sampled_rigid_motion", "path":"rotate",
        "steps":2, "samples":3, "poses_checked":3, "pairs_per_pose":1, "pairs_checked":3,
        "links":[{"kind":"shaft","parts":["pin","gear"],"engagement":{
            "method":"locked_shaft_v1","status":"blocked","max_play_deg":10,
            "play_upper_deg":2}}]});
    let mut revised = old.clone();
    revised.checks[0].data["links"][0]["engagement"]["play_upper_deg"] = json!(3);
    validate(4, &old, &revised, None).unwrap();
    for status in ["free_at_samples", "one_sided", "inconclusive", "separated"] {
        let mut weaker = old.clone();
        let row = &mut weaker.checks[0];
        row.data["links"][0]["engagement"]["status"] = json!(status);
        if status != "separated" {
            row.status = CheckStatus::Warn;
            row.severity = crate::engine::CheckSeverity::Warning;
        }
        assert!(crate::review::measured_travel(row));
        rejects(&old, &weaker);
        assert!(crate::review_cycle::regression(&old, &weaker).is_some());
        validate(4, &weaker, &old, None).unwrap();
        weaker.checks[0].data["poses_checked"] = json!(2);
        if status != "separated" {
            assert!(!crate::review::measured_travel(&weaker.checks[0]));
        }
    }
    let mut missing = old.clone();
    missing.checks[0].data["links"] = Value::Null;
    rejects(&old, &missing);
    revised.checks[0].data["links"][0]["parts"] = json!(["pin", "spare"]);
    rejects(&old, &revised);
}

#[path = "turn/correction_tests.rs"]
mod correction_tests;

#[test]
fn a_maker_can_widen_a_verified_opening_without_weakening_its_position_or_depth() {
    let mut old = tray("keepout_box", "measured");
    old.checks[0].data["center"] = json!([44, 0, 22]);
    old.checks[0].data["size"] = json!([2, 10, 12]);
    old.parts.push(
        serde_json::from_value(json!({
            "name":"tray","volume":12500.0,"area":13000.0,"mass_estimate_g":null,
            "bbox":{"min":[-45,-22.5,0],"max":[45,22.5,28]},"solids":1,"faces":16,
            "is_valid":true,"is_manifold":true,"color":"#999999"
        }))
        .unwrap(),
    );
    let brief =
        DesignTurn::for_maker("Widen just the centered opening on the positive X end to 14 mm.");
    let accepts = |new: &EngineResult| check(1, &old, new, None, Some(&brief)).is_ok();
    let wider = change(&old, json!({"size":[2,14,12]}));
    assert!(accepts(&wider));
    rejects(&old, &wider); // No automatic relaxation during a reviewer correction.
    for fields in [
        json!({"size":[2,14,11]}),
        json!({"size":[2,9,12]}),
        json!({"size":[2,14]}),
        json!({"center":[43,0,22]}),
        json!({"parts":["lid"]}),
        json!({"met":null}),
        json!({"params":[]}),
        json!({"provenance":"style"}),
    ] {
        assert!(!accepts(&change(&wider, fields)));
    }
    let mut moved = wider.clone();
    moved.parts[0].bbox.max[0] = 40.0;
    assert!(!accepts(&moved));
    let mut skipped = wider;
    skipped.checks[0].status = CheckStatus::Skipped;
    assert!(!accepts(&skipped));
}

#[test]
fn a_first_failed_interface_retains_the_goals_and_the_passes_within_the_repair_turn() {
    let mut miss = tray("interface", "measured");
    miss.status = crate::engine::EngineStatus::CheckError;
    miss.checks[0].status = CheckStatus::Fail;
    miss.checks[0].data["met"] = json!(false);
    let mut other = tray("dimension", "guessed").checks.remove(0);
    other.data["requirement"] = json!("keep");
    miss.checks.push(other);
    let turn = DesignTurn::default();
    turn.remember(4, &miss);
    assert_eq!(turn.baseline(), Some(4));
    assert!(DesignTurn::default().baseline().is_none());
    let mut fixed = miss.clone();
    fixed.status = crate::engine::EngineStatus::Ok;
    fixed.checks[0].status = CheckStatus::Pass;
    fixed.checks[0].data["met"] = json!(true);
    validate(4, &miss, &fixed, None).unwrap();
    for field in ["target_sha256", "provenance", "met"] {
        let mut replacement = fixed.clone();
        replacement.checks[0].data[field] = Value::Null;
        rejects(&miss, &replacement);
    }
    for index in [0, 1] {
        let mut missing = fixed.clone();
        missing.checks.remove(index);
        rejects(&miss, &missing);
    }
}
