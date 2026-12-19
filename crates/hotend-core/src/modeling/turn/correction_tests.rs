use super::*;

// Build a compact, engine-shaped model of a measured slider driving a solid.
fn measured_extent(name: &str, label: &str, mm: f64, parts: &[&str], axis: &str) -> EngineResult {
    let mut model = tray("dimension", "measured");
    let mut spec = model.param_specs.remove("width").unwrap();
    spec.label = label.to_owned();
    spec.default = mm;
    model.param_specs.insert(name.to_owned(), spec);
    model.params = BTreeMap::from([(name.to_owned(), mm)]);
    let mut row = model.checks.pop().unwrap();
    for part in parts {
        row.part = Some((*part).to_owned());
        row.data = json!({
            "kind":"requirement","requirement":format!("{part}_{name}"),"requirement_kind":"dimension",
            "parts":[part],"params":[name],"met":true,"provenance":"measured",
            "target_sha256":format!("{mm}"),"axis":axis,"value":mm,"value_decimal":mm.to_string(),
            "tolerance":0.1,"tolerance_decimal":"0.1","actual_decimal":mm.to_string(),
        });
        model.checks.push(row.clone());
    }
    model
}

#[test]
fn a_specific_maker_edit_moves_the_input_and_all_verified_linked_extents_together() {
    let model = |mm| measured_extent("outer_width", "Outside width", mm, &["box", "lid"], "x");
    let before = model(90.0);
    let after = model(100.0);
    for command in [
        "Change the width to 120 mm.",
        "Make it 120mm wide.",
        "Adjust the outer width to 120 mm.",
    ] {
        let turn = DesignTurn::for_maker(command);
        check(1, &before, &model(120.0), None, Some(&turn)).unwrap();
    }
    let text = "Use the width slider to make the box 100 mm wide. The lid should follow. Keep the other sizes.";
    for msg in [
        text,
        "Change the outside width to 100mm.",
        "Set outer_width to 100 mm",
        "Make the width 100 mm.",
        "Set width to 100 mm",
    ] {
        let turn = DesignTurn::for_maker(msg);
        let delta = check(1, &before, &after, None, Some(&turn)).unwrap();
        let audit = json!(delta);
        assert_eq!(audit["parameters_mm"]["outer_width"], json!(100.0));
        assert_eq!(
            audit["requirements_mm"]["lid_outer_width"]["extent"],
            json!(100.0)
        );
        assert!(check(1, &before, &before, None, Some(&turn)).is_err());
        let mut stale = after.clone();
        stale.checks[1] = before.checks[1].clone();
        assert!(check(1, &before, &stale, None, Some(&turn)).is_err());
        for (field, value) in [
            ("actual_decimal", json!("100.11")),
            ("value_decimal", json!("99.9")),
            ("axis", json!("z")),
            ("tolerance_decimal", json!("1.0")),
            ("parts", json!(["other"])),
            ("params", json!([])),
            ("met", json!(false)),
            ("provenance", json!("guessed")),
        ] {
            let mut wrong = after.clone();
            wrong.checks[0].data[field] = value;
            assert!(
                check(1, &before, &wrong, None, Some(&turn)).is_err(),
                "{field}"
            );
        }
    }
    for msg in [
        "Do not make the box 100 mm wide.",
        "Make the box 100 mm wide?",
        "If needed, make the box 100 mm wide.",
        "> Make the box 100 mm wide.",
        "~~~\nMake the box 100 mm wide.\n~~~",
        "Example. \"Make the box 100 mm wide.\"",
        "Make the box 100 mm wide. Make the box 110 mm wide.",
        "Make the box 100 mm deep.",
        "Make the tray 100 mm wide.",
        "Make the box 100 cm wide.",
        "Keep the existing sizes.",
    ] {
        let turn = DesignTurn::for_maker(msg).with_pending(vec![text.to_owned()]);
        assert!(
            check(1, &before, &after, None, Some(&turn)).is_err(),
            "{msg}"
        );
    }
    rejects(&before, &after);
}

#[test]
fn only_a_named_measured_input_can_move_its_linked_signed_coordinate() {
    let model = |mm| {
        let mut result = measured_extent("base_z", "Base height", mm, &["tray"], "z");
        result.checks[0].data["requirement_kind"] = json!("position");
        result.checks[0].data["bound"] = json!("min");
        result.checks[0].data["actual"] = json!(mm);
        result
    };
    let before = model(-2.0);
    let after = model(-3.0);
    let turn = DesignTurn::for_maker("Set base_z to -3 mm");
    let changes = check(1, &before, &after, None, Some(&turn)).unwrap();
    assert_eq!(
        json!(changes)["requirements_mm"]["tray_base_z"]["position"],
        json!(-3.0)
    );
    rejects(&before, &after);
    for fields in [
        json!({"bound":"max"}),
        json!({"axis":"y"}),
        json!({"parts":["lid"]}),
        json!({"params":["base_z","offset"]}),
        json!({"requirement_kind":"dimension"}),
        json!({"tolerance":0.2,"tolerance_decimal":"0.2"}),
        json!({"tolerance_decimal":"0.1000001"}),
        json!({"actual_decimal":"-3.11"}),
        json!({"value_decimal":"-3.1"}),
        json!({"met":false}),
        json!({"provenance":"guessed"}),
    ] {
        let wrong = change(&after, fields.clone());
        assert!(
            check(1, &before, &wrong, None, Some(&turn)).is_err(),
            "{fields}"
        );
    }
    let inferred = DesignTurn::for_maker("Make the base height 3 mm.");
    assert!(check(1, &before, &model(3.0), None, Some(&inferred)).is_err());
}

#[test]
fn an_end_height_correction_cannot_move_the_other_end_or_lower_a_standard() {
    let model = |mm| {
        let mut result = measured_extent("high_height", "High end height", mm, &["ramp"], "z");
        let other = measured_extent("low_height", "Low end height", 2.0, &["ramp"], "z");
        result.params.extend(other.params);
        result.param_specs.extend(other.param_specs);
        result
    };
    let turn = DesignTurn::for_maker(
        "The tall end needs to be 14 mm high instead. Keep the thin end, footprint and straight ramp.",
    );
    let before = model(10.0);
    let mut after = model(14.0);
    check(1, &before, &after, None, Some(&turn)).unwrap();
    let ambiguous = DesignTurn::for_maker("Change the height to 14 mm.");
    assert!(check(1, &before, &after, None, Some(&ambiguous)).is_err());
    after.params.insert("low_height".into(), 3.0);
    assert!(check(1, &before, &after, None, Some(&turn)).is_err());
    let mut standard = model(10.0);
    standard
        .param_specs
        .get_mut("high_height")
        .unwrap()
        .provenance = "standard".into();
    assert!(check(1, &standard, &model(14.0), None, Some(&turn)).is_err());
}

#[test]
fn a_radial_clearance_correction_drives_the_diameter_but_cannot_move_the_bore() {
    let model = |gap: f64| {
        let mut result = measured_extent(
            "radial_clearance",
            "Ring radial clearance",
            gap,
            &["ring"],
            "x",
        );
        let shaft = measured_extent("shaft_diameter", "Shaft diameter", 12.0, &["shaft"], "x");
        result.params.extend(shaft.params);
        result.param_specs.extend(shaft.param_specs);
        result.checks[0].data = json!({
            "kind":"requirement","requirement":"ring_bore","requirement_kind":"through_bore","parts":["ring"],
            "params":["shaft_diameter","radial_clearance"],"met":true,"provenance":"measured",
            "target_sha256":format!("{gap}"),"axis":"z","center":[0,0,9],"diameter":12.0+2.0*gap,"length":8,
            "min_wall":2,"tolerance":0.01,"position_tolerance":0.01,"through":true,"wall_complete":true
        });
        result
    };
    let turn = DesignTurn::for_maker(
        "I'd like more room to lift the ring off. Change the radial clearance to 0.6 mm by opening up the ring bore only. Keep the stand and the ring's outside unchanged.",
    );
    let old = model(0.3);
    let new = model(0.6);
    for command in [
        "Set the radial clearance to 0.45 mm.",
        "Adjust the ring radial clearance to 0.45mm.",
        "Change radial clearance to 0.45 mm by widening the ring bore.",
    ] {
        let turn = DesignTurn::for_maker(command);
        check(1, &old, &model(0.45), None, Some(&turn)).unwrap();
    }
    check(1, &old, &new, None, Some(&turn)).unwrap();
    rejects(&old, &new);
    for change_data in [
        json!({"diameter":13.0}),
        json!({"center":[1,0,9]}),
        json!({"axis":"x"}),
        json!({"min_wall":1}),
        json!({"position_tolerance":0.1}),
        json!({"length":7}),
        json!({"wall_complete":false}),
    ] {
        assert!(check(1, &old, &change(&new, change_data), None, Some(&turn)).is_err());
    }
    let shared = |mut m: EngineResult| {
        let mut second = m.checks[0].clone();
        second.part = Some("sleeve".into());
        second.data["parts"] = json!(["sleeve"]);
        second.data["requirement"] = json!("sleeve_bore");
        m.checks.push(second);
        m
    };
    assert!(
        check(
            1,
            &shared(old.clone()),
            &shared(new.clone()),
            None,
            Some(&turn)
        )
        .is_err()
    );
    let mut unrelated = new;
    unrelated.params.insert("shaft_diameter".into(), 11.0);
    assert!(check(1, &old, &unrelated, None, Some(&turn)).is_err());
}

fn stock(parts: &[&str], minimum: f64, thinnest: f64, linked: bool) -> EngineResult {
    let mut result = measured_extent("thickness", "Plate thickness", 5.0, parts, "z");
    for row in &mut result.checks {
        if !linked {
            row.data["params"] = json!([]);
        }
    }
    for part in parts {
        let mut wall = result.checks[0].clone();
        wall.part = Some((*part).to_owned());
        wall.data = json!({
            "kind":"requirement","requirement":format!("{part}_wall"),"requirement_kind":"wall_min",
            "parts":[part],"params":result.checks[0].data["params"],"met":true,"provenance":"measured",
            "target_sha256":format!("wall{minimum}"), "value":minimum, "min_wall":minimum,
            "thinnest":thinnest,"measured":100,"thinnest_at":[9.0,1.0,0.0],
        });
        result.checks.push(wall);
    }
    result
}

#[test]
fn a_local_cut_cannot_lower_a_part_wide_minimum_even_if_the_stock_looks_flat() {
    for linked in [false, true] {
        for (msg, parts, mm) in [
            (
                "Cut a 1.25 mm deep pocket in the panel.",
                vec!["panel"],
                3.75,
            ),
            (
                "Add a circular flat-bottom recess in the top center of both coasters, 55 mm across and 1 mm deep, with straight walls. No other changes.",
                vec!["coaster_small", "coaster_large"],
                4.0,
            ),
            (
                "Add a centered 30 by 12 mm label recess, 0.5 mm deep, to the top of the lid. Keep the corners square.",
                vec!["lid"],
                4.5,
            ),
        ] {
            let turn = DesignTurn::for_maker(msg);
            let old = stock(&parts, 5.0, 5.0, linked);
            // A groove elsewhere or a cut from the wrong side gives the same global minimum.
            let changed = stock(&parts, mm, mm, linked);
            let err = check(1, &old, &changed, None, Some(&turn)).unwrap_err();
            assert!(err.to_string().contains("part-wide minimum"));
            rejects(&old, &changed);
            // A shallower cut meeting the actual saved floor needs no permission.
            let saved = stock(&parts, 2.0, 5.0, linked);
            let revised = stock(&parts, 2.0, mm, linked);
            assert!(
                check(1, &saved, &revised, None, Some(&turn))
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[test]
fn a_minimum_wall_correction_requires_the_exact_part_value_and_passing_evidence() {
    let model = |floor, measured| stock(&["top_panel"], floor, measured, true);
    let old = model(5.0, 5.0);
    let new = model(3.0, 3.75);
    let explicit = "Set the minimum wall for the top panel to 3 mm.";
    for msg in [
        explicit,
        "Adjust the minimum wall thickness of top_panel to 3mm.",
        "Change the top panel minimum wall to 3 mm.",
    ] {
        let turn = DesignTurn::for_maker(msg);
        let delta = check(1, &old, &new, None, Some(&turn)).unwrap();
        assert_eq!(
            json!(delta)["requirements_mm"]["top_panel_wall"]["minimum_wall"],
            json!(3.0)
        );
        assert!(check(1, &old, &model(2.99, 3.75), None, Some(&turn)).is_err());
        assert!(check(1, &old, &model(3.0, 2.9), None, Some(&turn)).is_err());
        for (field, value) in [
            ("measured", json!(0)),
            ("min_wall", json!(2.0)),
            ("params", json!([])),
            ("met", json!(false)),
            ("parts", json!(["base"])),
            ("provenance", json!("guessed")),
        ] {
            let mut changed = new.clone();
            changed.checks[1].data[field] = value;
            assert!(
                check(1, &old, &changed, None, Some(&turn)).is_err(),
                "{field}"
            );
        }
    }
    for msg in [
        "Set the minimum wall for the panel to 3 mm.",
        "Set the top panel minimum wall to 3 mm?",
        "Set the minimum wall to 3 mm.",
        "Do not change the top panel minimum wall to 3 mm.",
        "Set the minimum wall for the top panel to 3 mm. Set the minimum wall for the top panel to 4 mm.",
        "> Set the minimum wall for the top panel to 3 mm.",
        "Keep the other parts unchanged.",
    ] {
        let turn = DesignTurn::for_maker(msg).with_pending(vec![explicit.into()]);
        assert!(check(1, &old, &new, None, Some(&turn)).is_err(), "{msg}");
    }
    let turn = DesignTurn::for_maker(explicit);
    let both = |mm| stock(&["top_panel", "bottom_panel"], mm, mm, true);
    assert!(check(1, &both(5.0), &both(3.0), None, Some(&turn)).is_err());
    let mut standard = old.clone();
    standard.checks[1].data["provenance"] = json!("standard");
    assert!(check(1, &standard, &new, None, Some(&turn)).is_err());
    rejects(&old, &new);
}

#[test]
fn corrections_preserve_decimal_points_and_reject_conflicting_targets() {
    let model = |mm| measured_extent("width", "Width", mm, &["plate"], "x");
    let before = model(10.0);
    let decimal = DesignTurn::for_maker("Make the plate .5 mm wide.");
    check(1, &before, &model(0.5), None, Some(&decimal)).unwrap();
    for message in [
        "Make the plate .5 mm wide.",
        "Set width to 5 mm.\nCancel that.",
        "Set width to 5 mm.\nDo not apply that change.",
        "Make the plate 5 mm wide. Never mind.",
        "For example.\nSet width to 5 mm.",
        "Make the plate -5 mm wide.",
        "Set width to 5 mm.\nMake it 11 mm wide.",
    ] {
        let turn = DesignTurn::for_maker(message);
        assert!(
            check(1, &before, &model(5.0), None, Some(&turn)).is_err(),
            "{message}"
        );
    }
}

#[test]
fn an_explicit_height_can_name_an_unlinked_vertical_extent_by_its_saved_feature_or_part() {
    let model = |part: &str, id: &str, mm: f64, axis: &str| {
        let mut out = measured_extent("height", "Stock", mm, &[part], axis);
        out.params.clear();
        out.param_specs.clear();
        out.checks[0].data["requirement"] = json!(id);
        out.checks[0].data["params"] = json!([]);
        out
    };
    for (part, id, request) in [
        (
            "wedge",
            "high_end",
            "The tall end needs to be 14 mm high instead.",
        ),
        ("left_post", "span", "Make the left post 14 mm tall."),
        ("spacer", "rear_boss", "Set the rear boss height to 14 mm."),
    ] {
        let turn = DesignTurn::for_maker(request);
        let check_edit =
            |a: &EngineResult, b: &EngineResult| check(1, a, b, None, Some(&turn)).is_ok();
        let before = model(part, id, 10.0, "z");
        let after = model(part, id, 14.0, "z");
        assert!(check_edit(&before, &after), "{request}");
        assert!(!check_edit(&before, &model(part, id, 15.0, "z")));
        assert!(!check_edit(
            &model(part, id, 10.0, "x"),
            &model(part, id, 14.0, "x")
        ));
        assert!(!check_edit(
            &model(part, id, 10.0, "y"),
            &model(part, id, 14.0, "y")
        ));
        let mut two = before.clone();
        two.checks
            .extend(model(part, &format!("{id}_second"), 10.0, "z").checks);
        let mut both = two.clone();
        both.checks[0] = after.checks[0].clone();
        assert!(!check_edit(&two, &both));
        let mut unverified = after.clone();
        unverified.checks[0].data["actual_decimal"] = json!("12.5");
        assert!(!check_edit(&before, &unverified));
        let mut standard = before.clone();
        standard.checks[0].data["provenance"] = json!("standard");
        assert!(!check_edit(&standard, &after));
        assert!(!check_edit(
            &model("unrelated", "outer_span", 10.0, "z"),
            &after
        ));
        for message in [
            "Make it 14 mm tall.",
            "Set the height to 14 mm.",
            "Do not change the height to 14 mm.",
        ] {
            assert!(
                check(
                    1,
                    &before,
                    &after,
                    None,
                    Some(&DesignTurn::for_maker(message))
                )
                .is_err()
            );
        }
    }
}

#[test]
fn a_named_slider_is_scoped_to_the_saved_control_and_all_its_dependents() {
    let model = |mm| {
        let mut m = measured_extent(
            "front_to_back",
            "Overall depth",
            mm,
            &["caddy", "cover"],
            "y",
        );
        let other = measured_extent("inset", "Inset depth", 4.0, &["handle"], "y");
        m.params.extend(other.params);
        m.param_specs.extend(other.param_specs);
        m.checks.extend(other.checks);
        m
    };
    let before = model(68.);
    let after = model(76.);
    let command = "Use the depth slider to make the caddy 76 mm deep. Its cover should follow. Keep all other sizes.";
    let apply = |text: &str, old: &EngineResult, next: &EngineResult| {
        check(
            1,
            old,
            next,
            Some("front_to_back"),
            Some(&DesignTurn::for_maker(text)),
        )
    };
    for text in [
        command,
        "Please use the overall depth slider to make the caddy 76mm deep. Keep the handle.",
        "Use the depth slider to make the caddy 76 mm deep. Do not change anything else.",
        "Set the overall depth slider to 76 mm.",
    ] {
        let audit = json!(apply(text, &before, &after).unwrap());
        assert_eq!(audit["parameters_mm"], json!({"front_to_back":76.}));
        assert_eq!(
            audit["requirements_mm"]["cover_front_to_back"],
            json!({"extent":76.})
        );
    }
    let mut wrong = after.clone();
    wrong.checks[1] = before.checks[1].clone();
    assert!(apply(command, &before, &wrong).is_err());
    let mut wrong = after.clone();
    wrong.params.insert("inset".into(), 3.);
    assert!(apply(command, &before, &wrong).is_err());
    for text in [
        "Use the inset depth slider to make the caddy 76 mm deep.",
        "Use the width slider to make the caddy 76 mm deep.",
        "Use the depth slider to make the shelf 76 mm deep.",
        "Use the depth slider to make it 76 mm deep.",
        "If possible, use the depth slider to make the caddy 76 mm deep.",
        "Use the depth slider to make the caddy 76 mm deep?",
        "Do not use the depth slider to make the caddy 76 mm deep.",
        "For example. Use the depth slider to make the caddy 76 mm deep.",
        "Use the depth slider to make the caddy 76 mm deep. Do not apply that change.",
        "Use the depth slider to make the caddy 76 mm deep. Don't do that.",
        "Use the depth slider to make the caddy 76 mm deep. Cancel that.",
        "Use the depth slider to make the caddy 76 mm deep. Only if the cover fits.",
        "Use the depth slider to make the caddy 76 mm deep. Set the depth to 72 mm.",
    ] {
        assert!(apply(text, &before, &after).is_err(), "{text}");
    }
    let mut no_control = before.clone();
    no_control.param_specs.clear();
    no_control.params.clear();
    no_control.checks[0].data["params"] = json!([]);
    no_control.checks[0].data["requirement"] = json!("caddy_depth");
    assert!(Corrections::resolve(&DesignTurn::for_maker(command), &no_control).is_empty());
}

#[test]
fn the_saved_maximum_identifies_a_high_end_only_on_the_vertical_axis() {
    let model = |part: &str, mm: f64, linked: bool| {
        let mut m = measured_extent("rise", "Rise", mm, &[part], "z");
        m.checks[0].data["requirement"] = json!(format!("{part}_max_height"));
        if !linked {
            m.param_specs.clear();
            m.params.clear();
            m.checks[0].data["params"] = json!([]);
        }
        m
    };
    let text = "The high end needs to be 19 mm high instead. Keep the low end and footprint.";
    let apply = |msg: &str, old: &EngineResult, new: &EngineResult| {
        check(1, old, new, None, Some(&DesignTurn::for_maker(msg)))
    };
    for linked in [true, false] {
        let before = model("shoe", 12., linked);
        let after = model("shoe", 19., linked);
        apply(text, &before, &after).unwrap();
        assert!(apply(text, &before, &model("shoe", 18., linked)).is_err());
        assert!(
            apply(
                "The low end needs to be 19 mm high instead.",
                &before,
                &after
            )
            .is_err()
        );
        for msg in [
            "The high end needs to be at most 19 mm high.",
            "The high end needs to be 19 mm high or less.",
            "The high end needs to be under 19 mm high.",
            "The high end needs to be 19 mm high instead. Only if the base stays stable.",
        ] {
            assert!(apply(msg, &before, &after).is_err(), "{msg}");
        }
        let limit = |value| {
            let mut m = model("shoe", value, linked);
            m.checks[0].data["requirement_kind"] = json!("outer_max");
            m.checks[0].data["size"] = json!([32, 60, value]);
            m
        };
        assert!(apply(text, &limit(12.), &limit(19.)).is_err());
        let mut wrong = before.clone();
        wrong.checks[0].data["axis"] = json!("x");
        let mut wrong_new = after.clone();
        wrong_new.checks[0].data["axis"] = json!("x");
        assert!(apply(text, &wrong, &wrong_new).is_err());
        let mut ambiguous = before.clone();
        ambiguous.checks.extend(model("heel", 17., false).checks);
        let mut revised = after.clone();
        revised.checks.push(ambiguous.checks[1].clone());
        assert!(apply(text, &ambiguous, &revised).is_err());
        apply("Make the shoe high end 19 mm tall.", &ambiguous, &revised).unwrap();
        let mut no_match = before.clone();
        no_match.checks[0].data["requirement"] = json!("span");
        assert!(Corrections::resolve(&DesignTurn::for_maker(text), &no_match).is_empty());
    }
}

fn roller(diameter: f64, linked: bool) -> EngineResult {
    let mut m = measured_extent("bore_dia", "Inner diameter", diameter, &["roller"], "z");
    m.checks[0].data = json!({
        "kind":"requirement","requirement":"roller_hole","requirement_kind":"through_bore",
        "parts":["roller"],"params":["bore_dia"],"met":true,"provenance":"measured",
        "target_sha256":format!("{diameter}"), "axis":"z", "center":[0,0,6], "measured_center":[0,0,6],
        "diameter":diameter, "measured_diameter":diameter, "length":12, "through":true,
        "wall_complete":true, "min_wall":1.5, "tolerance":0.01, "position_tolerance":0.02,
        "mating_shaft":{"part":"pin", "diameter":8.}
    });
    if !linked {
        m.params.clear();
        m.param_specs.clear();
        m.checks[0].data["params"] = json!([]);
    }
    for (name, r, inner) in [("roller", 12., diameter / 2.), ("pin", 4., 0.)] {
        let ends = 2. * std::f64::consts::PI * (r * r - inner * inner);
        m.parts.push(serde_json::from_value(json!({
                "name": name, "volume":ends*6., "area":ends+24.*std::f64::consts::PI*(r+inner),
                "bbox":{"min":[-r,-r,0],"max":[r,r,12]}, "solids":1,"faces":if inner > 0. {4} else {3},
                "is_valid":true, "is_manifold":true, "color":"#aaaaaa"
            })).unwrap());
    }
    m
}

#[test]
fn a_bore_edit_only_recomputes_the_full_radial_stock_on_a_plain_sleeve() {
    let msg = "Change the radial clearance to 0.45 mm by widening the roller bore only. Keep the pin and outer size.";
    let apply = |text: &str, old: &EngineResult, new: &EngineResult| {
        check(1, old, new, None, Some(&DesignTurn::for_maker(text)))
    };
    for linked in [true, false] {
        let before = roller(8.4, linked);
        // The measured bore consumes the entire declared radial stock only
        // on a plain sleeve. A separately specified floor still wins.
        let sleeve = |diameter| {
            change(
                &roller(diameter, linked),
                json!({"min_wall":(24. - diameter) / 2.}),
            )
        };
        let source = "A roller of 24 mm outside diameter with 0.2 mm radial clearance.";
        let initial = sleeve(8.4);
        let revised = sleeve(8.9);
        let edit = |message: &str, history: &[&str], old: &EngineResult, new: &EngineResult| {
            check_with_history(
                1,
                old,
                new,
                None,
                Some(&DesignTurn::for_maker(message)),
                history,
            )
        };
        let apply_wall = |a: &EngineResult, b: &EngineResult| edit(msg, &[source], a, b);
        let audit = json!(apply_wall(&initial, &revised).unwrap());
        assert_eq!(audit["derived_bore_walls_mm"]["roller_hole"], json!(7.55));
        assert!(apply(msg, &initial, &revised).is_err()); // missing maker history
        for other in [
            "Keep a 7.8 mm wall.",
            "Minimum rim 7.7 mm.",
            "Leave 7.8 mm.",
            "Use at least 7.6 mm of material.",
        ] {
            assert!(
                edit(msg, &[source, other], &initial, &revised).is_err(),
                "{other}"
            );
        }
        assert!(
            edit(
                &format!("{msg} Keep the wall."),
                &[source],
                &initial,
                &revised
            )
            .is_err()
        );
        for source in [
            "Use a 24 mm diameter.",
            "Use 0.2 mm radial clearance.",
            "Use a 26 mm outside diameter with 0.2 mm radial clearance.",
            "Use a 24 mm long pin. Use 26 mm OD with 0.2 mm radial clearance.",
        ] {
            assert!(edit(msg, &[source], &initial, &revised).is_err());
        }
        for old in [&initial, &before] {
            assert!(apply_wall(old, &change(&revised, json!({"min_wall":7.54}))).is_err());
            let mut lip = old.clone();
            lip.parts[0].faces += 2;
            lip.parts[0].volume += 5.;
            assert!(apply_wall(&lip, &revised).is_err());
            let mut short_run = revised.clone();
            short_run.parts[0].bbox.max[2] += 2.;
            let mut short_old = old.clone();
            short_old.parts[0].bbox.max[2] += 2.;
            assert!(apply_wall(&short_old, &short_run).is_err());
        }
        assert!(apply_wall(&before, &revised).is_err()); // old 1.5 mm was independent
        let independent = |mut model: EngineResult| {
            let spec = measured_extent("rim", "Rim", 7.8, &["roller"], "x");
            model.params.extend(spec.params);
            model.param_specs.extend(spec.param_specs);
            model.checks[0].data["params"]
                .as_array_mut()
                .unwrap()
                .push(json!("rim"));
            model
        };
        assert!(apply_wall(&independent(initial.clone()), &independent(revised.clone())).is_err());
        let mut reduced = revised.clone();
        reduced.parts[0].volume -= 1.;
        assert!(apply_wall(&initial, &reduced).is_err());
        let mut unrelated = initial.clone();
        unrelated
            .checks
            .extend(measured_extent("width", "Width", 20., &["holder"], "x").checks);
        assert!(apply_wall(&unrelated, &revised).is_err());
    }
}

#[test]
fn an_explicit_bore_change_uses_only_the_saved_concentric_shaft() {
    let msg = "Change the radial clearance to 0.45 mm by widening the roller bore only. Keep the pin and outer size.";
    let apply = |text: &str, old: &EngineResult, new: &EngineResult| {
        check(1, old, new, None, Some(&DesignTurn::for_maker(text)))
    };
    for linked in [true, false] {
        let before = roller(8.4, linked);
        let after = roller(8.9, linked);
        if linked {
            let case = |diameter| {
                let mut m = roller(diameter, true);
                m.checks[0].data["mating_shaft"]["diameter"] = json!(6.1);
                m.parts[1].bbox.min[0] = -3.05;
                m.parts[1].bbox.max[0] = 3.05;
                m.parts[1].bbox.min[1] = -3.05;
                m.parts[1].bbox.max[1] = 3.05;
                m
            };
            let resize = msg.replace("0.45", "0.3");
            // Decimal input 6.7 and the binary sum 6.1 + 2 * 0.3 differ by one ULP.
            assert!(apply(&resize, &case(6.5), &case(6.7)).is_ok());
            let mut wrong = case(6.7);
            wrong.params.insert("bore_dia".into(), 6.7 + 1e-10);
            assert!(apply(&resize, &case(6.5), &wrong).is_err());
        }
        let audit = json!(apply(msg, &before, &after).unwrap());
        assert_eq!(
            record(&before, None, None, None)["requirements"][0]["mating_shaft"],
            json!({"part":"pin","diameter":8.})
        );
        assert_eq!(
            audit["requirements_mm"]["roller_hole"],
            json!({"bore_diameter":8.9})
        );
        assert!(apply(msg, &before, &roller(8.45, linked)).is_err());
        for text in [
            "Change the radial clearance to 0.45 mm by widening the pin bore.",
            "Change the diametral clearance to 0.45 mm by widening the roller bore.",
            "Change the radial clearance to 0.45 mm by widening the roller bore?",
            "If needed, change the radial clearance to 0.45 mm by widening the roller bore.",
            "Change the radial clearance to 0.45 mm by decreasing the pin diameter.",
            "Change the radial clearance to 0.1 mm by widening the roller bore.",
        ] {
            assert!(apply(text, &before, &after).is_err(), "{text}");
        }
        for bad in [
            json!({"mating_shaft":null}),
            json!({"mating_shaft":{"part":"pin","diameter":7.9}}),
            json!({"mating_shaft":{"part":"roller","diameter":8.}}),
            json!({"measured_center":[0.001,0,6]}),
            json!({"measured_diameter":8.7}),
            json!({"wall_complete":false}),
        ] {
            assert!(
                apply(msg, &change(&before, bad.clone()), &after).is_err(),
                "{bad}"
            );
            assert!(
                apply(msg, &before, &change(&after, bad.clone())).is_err(),
                "{bad}"
            );
        }
        for part in 0..2 {
            let mut changed = after.clone();
            changed.parts[part].bbox.min[0] -= 1.;
            assert!(apply(msg, &before, &changed).is_err());
        }
        let mut moved = after.clone();
        moved.checks[0].data["center"] = json!([0.001, 0, 6]);
        moved.checks[0].data["measured_center"] = json!([0.001, 0, 6]);
        assert!(apply(msg, &before, &moved).is_err());
        let mut resized = after.clone();
        resized.parts[1].volume -= 5.;
        assert!(apply(msg, &before, &resized).is_err());
        let duplicate = |mut m: EngineResult| {
            let mut second = m.checks[0].clone();
            second.data["requirement"] = json!("other_hole");
            m.checks.push(second);
            m
        };
        assert!(apply(msg, &duplicate(before.clone()), &duplicate(after.clone())).is_err());
        rejects(&before, &after);
    }
}

#[test]
fn a_direct_control_can_prove_its_scope_with_a_unique_measured_span() {
    let rack = |length: f64| {
        let mut m = measured_extent("length", "Overall length", length, &["rail"], "y");
        m.checks.clear();
        m.parts.push(
            serde_json::from_value(json!({
                "name":"rail", "volume":220.*length, "area":65.*length,
                "bbox":{"min":[-12.,-2.,4.],"max":[8.,length-2.,15.]}, "solids":1,
                "faces":6,"is_valid":true,"is_manifold":true,"color":"#aaaabb"
            }))
            .unwrap(),
        );
        m
    };
    let mut before = rack(69.);
    let mut after = rack(74.);
    after.param_specs = before.param_specs.clone();
    let request = DesignTurn::for_maker("Use the length slider to make the rail 74 mm long.");
    let adjust =
        |a: &EngineResult, b: &EngineResult| check(1, a, b, Some("length"), Some(&request));
    assert!(adjust(&before, &after).is_ok());
    assert!(check(1, &before, &after, None, Some(&request)).is_err());
    assert!(check(1, &before, &after, Some("other"), Some(&request)).is_err());
    for message in [
        "Use the length slider to make the axle 74 mm long.",
        "Use the length slider to make the rail 71 mm long.",
        "Use the thickness slider to make the rail 74 mm long.",
    ] {
        let other = DesignTurn::for_maker(message);
        assert!(check(1, &before, &after, Some("length"), Some(&other)).is_err());
    }
    for (axis, wrong) in [(0, 9.), (1, 71.), (2, 14.)] {
        let mut bad = after.clone();
        bad.parts[0].bbox.max[axis] = wrong;
        assert!(adjust(&before, &bad).is_err());
    }
    let mut bad = after.clone();
    bad.parts[0].is_valid = false;
    assert!(adjust(&before, &bad).is_err());
    let scoped = |mut m: EngineResult, resized: &str| {
        let mut spec = m.param_specs.remove("length").unwrap();
        spec.label = "Rear length".to_owned();
        m.param_specs.insert("rear_length".to_owned(), spec);
        let n = m.params.remove("length").unwrap();
        m.params.insert("rear_length".to_owned(), n);
        let mut rear = m.parts[0].clone();
        rear.name = "rear_rail".into();
        m.parts.push(rear);
        for p in &mut m.parts {
            if p.name != resized {
                p.bbox.max[1] = 67.;
            }
        }
        m
    };
    let specific = DesignTurn::for_maker("Use the length slider to make the rear rail 74 mm long.");
    let run = |b: &EngineResult| {
        check(
            1,
            &scoped(before.clone(), ""),
            b,
            Some("rear_length"),
            Some(&specific),
        )
    };
    assert!(run(&scoped(after.clone(), "rail")).is_err());
    assert!(run(&scoped(after.clone(), "rear_rail")).is_ok());
    before.parts[0].bbox.max[0] = 57.;
    after.parts[0].bbox.max[0] = 57.;
    assert!(adjust(&before, &after).is_err());
}

#[test]
fn a_straight_slope_identifies_the_high_end_while_protecting_its_other_dimensions() {
    let model = |mm, linked: bool| {
        let mut part = measured_extent("rise", "Rise", mm, &["shim"], "z");
        let data = &mut part.checks[0].data;
        data["requirement"] = json!("span");
        data["sloped_top"] = json!({"axis":"y","high":"min","base":7.0,"low":9.25,
            "x":[3,16],"y":[-25,15]});
        if !linked {
            part.param_specs.clear();
            part.params.clear();
            data["params"] = json!([]);
        }
        part
    };
    let request = DesignTurn::for_maker("Make the higher end 17 mm tall.");
    let apply = |a: &EngineResult, b: &EngineResult| check(2, a, b, None, Some(&request));
    for linked in [false, true] {
        let old = model(9., linked);
        let new = model(17., linked);
        apply(&old, &new).unwrap();
        for text in [
            "Make the taller end 17mm.",
            "The high end needs to be 17 mm instead.",
        ] {
            check(2, &old, &new, None, Some(&DesignTurn::for_maker(text))).unwrap();
        }
        assert!(
            check(
                2,
                &old,
                &new,
                None,
                Some(&DesignTurn::for_maker("Set the upper end to 17 mm."))
            )
            .is_err()
        );
        rejects(&old, &new);
        assert!(apply(&old, &model(18., linked)).is_err());
        let absent = json!({"sloped_top":null});
        assert!(apply(&change(&old, absent.clone()), &new).is_err());
        assert!(apply(&old, &change(&new, absent)).is_err());
        for (key, value) in [
            ("low", json!(10.)),
            ("axis", json!("x")),
            ("high", json!("max")),
            ("base", json!(6.)),
            ("x", json!([3, 17])),
            ("y", json!([-24, 16])),
        ] {
            let mut changed = new.clone();
            changed.checks[0].data["sloped_top"][key] = value;
            assert!(apply(&old, &changed).is_err(), "{key}");
        }
        let mut ambiguous = old.clone();
        ambiguous.checks.extend(model(11., false).checks);
        assert!(apply(&ambiguous, &new).is_err());
    }
}

#[test]
fn a_widening_command_requires_one_measured_mate_and_preserves_seating() {
    let model = |diameter| {
        let mut m = roller(diameter, false);
        let mut seat = m.checks[0].clone();
        seat.id = "fit_pairs".into();
        seat.part = None;
        seat.data = json!({"kind":"assembly", "parts":["pin","roller"],
            "target_sha256":"same_contact", "gap_mm":0., "engagement_mm":12.});
        m.checks.push(seat);
        m
    };
    let before = model(8.4);
    let after = model(8.9);
    let cmd = "Open up the hole to give me 0.45 mm radial clearance. Keep the pin and seat.";
    let apply = |text: &str, next: &EngineResult| {
        check(1, &before, next, None, Some(&DesignTurn::for_maker(text)))
    };
    for text in [
        cmd,
        "Please enlarge the roller bore for 0.45 mm of radial clearance.",
        "Widen the hole to allow 0.45mm radial clearance.",
        "Change the radial clearance to 0.45 mm by widening the bore.",
    ] {
        apply(text, &after).unwrap();
    }
    for text in [
        "Open up the pin hole for 0.45 mm radial clearance.",
        "Open up the hole by 0.45 mm.",
        "Enlarge the hole for 0.45 mm diametral clearance.",
        "Widen the hole for 0.45 mm radial clearance?",
        "If needed. Widen the hole for 0.45 mm radial clearance.",
        "Widen the hole for 0.45 mm radial clearance. Scratch that.",
        "> Widen the hole for 0.45 mm radial clearance.",
        "Widen the bore for 0.45 mm radial clearance. Set the height to 6 mm.",
    ] {
        assert!(apply(text, &after).is_err(), "{text}");
    }
    for text in [
        "Widen the hole for 0.2 mm radial clearance.",
        "Widen the hole for 0.15 mm radial clearance.",
    ] {
        assert!(Corrections::resolve(&DesignTurn::for_maker(text), &before).is_empty());
    }
    let mut two = before.clone();
    let mut second = two.checks[0].clone();
    second.part = Some("other".into());
    second.data["requirement"] = json!("other_bore");
    second.data["provenance"] = json!("guessed");
    two.checks.push(second);
    let turn = DesignTurn::for_maker(cmd);
    assert!(Corrections::resolve(&turn, &two).is_empty());
    let mut no_shaft = before.clone();
    no_shaft.checks[0].data["mating_shaft"] = Value::Null;
    assert!(Corrections::resolve(&turn, &no_shaft).is_empty());
    let mut lost = after.clone();
    lost.checks.pop();
    assert!(apply(cmd, &lost).is_err());
    let mut moved = after.clone();
    moved.checks[1].data["target_sha256"] = json!("another_seat");
    assert!(apply(cmd, &moved).is_err());
    let mut failed = after.clone();
    failed.checks[1].status = CheckStatus::Fail;
    assert!(apply(cmd, &failed).is_err());
    assert!(apply(cmd, &model(8.65)).is_err());
}

#[test]
fn clearance_edits_update_only_the_matching_journal_target() {
    let model = |diameter: f64| {
        let mut m = roller(diameter, false);
        let mut join = m.checks[0].clone();
        join.id = "fit_pairs".into();
        join.part = None;
        join.data = json!({"kind":"assembly","parts":["pin","roller"],
            "target_sha256":format!("gap-{diameter}"),"placement_sha256":"same placement",
            "expected_radial_gap_mm": (diameter-8.)/2., "pin_at":[0,0,6],
            "bore_diameter_mm":diameter, "pin_diameter_mm":8., "tolerance_mm":0.01});
        m.checks.push(join);
        m
    };
    let before = model(8.4);
    let after = model(8.9);
    let edit = DesignTurn::for_maker("Enlarge the roller bore for 0.45 mm radial clearance.");
    let apply = |a: &EngineResult, b: &EngineResult| check(1, a, b, None, Some(&edit));
    apply(&before, &after).unwrap();
    // Even an adjustment smaller than the allowed manufacturing tolerance
    // must leave the requested target on the saved model.
    let small = DesignTurn::for_maker("Enlarge the roller bore for 0.205 mm radial clearance.");
    let mut subtle = model(8.41);
    check(1, &before, &subtle, None, Some(&small)).unwrap();
    for key in ["target_sha256", "expected_radial_gap_mm"] {
        subtle.checks[1].data[key] = before.checks[1].data[key].clone();
    }
    assert!(check(1, &before, &subtle, None, Some(&small)).is_err());

    // An older saved mate has no radial target. Its digest covers all
    // the same placement fields as a new mate without the radial field.
    let mut legacy = before.clone();
    let data = legacy.checks[1].data.as_object_mut().unwrap();
    data.remove("expected_radial_gap_mm");
    let placement = data.remove("placement_sha256").unwrap();
    data.insert("target_sha256".into(), placement);
    apply(&legacy, &after).unwrap();
    let mut missing = before.clone();
    missing.checks[1]
        .data
        .as_object_mut()
        .unwrap()
        .remove("placement_sha256");
    assert!(apply(&missing, &after).is_err());
    for (key, value) in [
        ("expected_radial_gap_mm", json!(0.44)),
        ("placement_sha256", json!("moved")),
        ("pin_at", json!([0, 0, 13])),
        ("pin_at", json!([3, 0, 6])),
        ("bore_diameter_mm", json!(9.)),
        ("pin_diameter_mm", json!(7.)),
        ("parts", json!(["other", "roller"])),
    ] {
        let mut revised = after.clone();
        revised.checks[1].data[key] = value;
        assert!(apply(&legacy, &revised).is_err(), "legacy {key}");
        assert!(apply(&before, &revised).is_err(), "{key}");
    }
    let mut off = before.clone();
    off.checks[1].data["pin_at"] = json!([0, 0, -1]);
    assert!(apply(&off, &after).is_err());
}

#[test]
fn a_maker_can_revise_a_signed_offset_but_not_switch_its_datums() {
    let model = |mm| {
        let mut result = measured_extent("seat_gap", "Seat gap", mm, &["tray"], "z");
        let row = &mut result.checks[0];
        row.part = None;
        row.data["requirement_kind"] = json!("offset");
        row.data["parts"] = json!(["tray", "cap"]);
        row.data["bounds"] = json!(["max", "min"]);
        row.data["actual"] = json!(mm);
        result
    };
    let before = model(4.);
    let after = model(-2.);
    let turn = DesignTurn::for_maker("Set seat_gap to -2 mm");
    let allowed = check(1, &before, &after, None, Some(&turn)).unwrap();
    assert_eq!(
        json!(allowed)["requirements_mm"]["tray_seat_gap"]["offset"],
        json!(-2.0)
    );
    rejects(&before, &after);
    for fields in [
        json!({"parts":["cap","tray"]}),
        json!({"bounds":["min","max"]}),
        json!({"bounds":["max","center"]}),
        json!({"axis":"x"}),
        json!({"params":[]}),
        json!({"actual_decimal":"-1.89"}),
        json!({"tolerance_decimal":"0.10001"}),
        json!({"met":false}),
        json!({"provenance":"guessed"}),
    ] {
        assert!(
            check(
                1,
                &before,
                &change(&after, fields.clone()),
                None,
                Some(&turn)
            )
            .is_err(),
            "{fields}"
        );
    }
}

#[test]
fn a_resize_preview_tracks_both_rails_but_never_replays_an_old_measurement() {
    let rails = |n| measured_extent("span", "Rail length", n, &["inner_rail", "outer_rail"], "x");
    let mut before = rails(86.0);
    let mut after = rails(93.5);
    // Equal values on another part do not give it a dependency on span.
    let stop = measured_extent("stop_size", "Stop width", 86.0, &["stop"], "y");
    for model in [&mut before, &mut after] {
        model.params.extend(stop.params.clone());
        model.param_specs.extend(stop.param_specs.clone());
        model.checks.extend(stop.checks.clone());
    }
    let edit = DesignTurn::for_maker("Set span to 93.5 mm");
    let data: Value = serde_json::from_str(&edit.linked_targets(&before).unwrap()).unwrap();
    assert_eq!(
        data,
        json!({
            "parameters_mm": {"span": 93.5},
            "requirements_mm": {"inner_rail_span":{"extent":93.5}, "outer_rail_span":{"extent":93.5}}
        })
    );
    let mut missed = after.clone();
    missed.checks[1] = before.checks[1].clone();
    assert!(check(2, &before, &missed, None, Some(&edit)).is_err());
    check(2, &before, &after, None, Some(&edit)).unwrap();
    edit.remember(3, &after);
    assert!(edit.linked_targets(&after).is_none());
    let next = DesignTurn::for_maker("Round the corners of the stop.");
    assert!(next.linked_targets(&after).is_none());
    assert!(check(3, &after, &before, None, Some(&next)).is_err());
}

#[test]
fn a_resize_preview_requires_a_clear_maker_edit_and_measured_evidence() {
    let mut model = measured_extent("strut", "Strut length", 78.0, &["brace"], "x");
    for message in [
        "Keep the strut at its current length.",
        "If needed, set strut to 88 mm.",
        "Set strut to 88 mm. Do not proceed.",
        "> set strut to 88 mm",
        "Set strut to 88 mm
Set strut to 86 mm",
        "Set strut to 88 mm
Make the brace 91 mm long.",
    ] {
        assert!(
            DesignTurn::for_maker(message)
                .linked_targets(&model)
                .is_none(),
            "{message}"
        );
    }
    let edit = DesignTurn::for_maker("Set strut to 88 mm");
    assert!(edit.linked_targets(&model).is_some());
    model.checks[0].data["provenance"] = json!("guessed");
    assert!(edit.linked_targets(&model).is_none());
    model.param_specs.get_mut("strut").unwrap().provenance = "guessed".into();
    assert!(edit.linked_targets(&model).is_none());
}
