//! The proof on hand-written G-code streams: the marker words, fan words and keys are
//! Hotend's own tables, every value is made up here, and no text of a real file is copied.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use hotend_settings::PrintSettings;
use hotend_slicer::SystemProfiles;
use hotend_slicer::keymap::Keymap;
use hotend_slicer::output::gcode::ScanLimits;
use hotend_slicer::proof::{self, Expected, GcodeFacts, ProofReport, ProofStatus};

/// A whole stream: header, settings, a start routine that sets the bed and the fans, and four
/// layers. `body` replaces the commands after the settings block when given.
fn stream(settings: &PrintSettings, edit: impl FnOnce(&mut Vec<(String, String)>)) -> String {
    let mut lines = echo_lines(settings);
    edit(&mut lines);
    let mut text = String::from(
        "; HEADER_BLOCK_START\n; filament: 1\n; HEADER_BLOCK_END\n\n; CONFIG_BLOCK_START\n",
    );
    for (key, value) in &lines {
        text.push_str(&format!("; {key} = {value}\n"));
    }
    text.push_str("; CONFIG_BLOCK_END\n\n");
    text.push_str(BODY);
    text
}

const BODY: &str = "\
M140 S65
M106 S0
M106 P2 S102
M106 P10 S102
M106 P3 S127
M83
; MACHINE_START_GCODE_END
; CHANGE_LAYER
M106 P2 S0
M106 P10 S0
G1 Z.2
; FEATURE: Brim
G1 X10 Y10 F1200
G1 X20 Y10 E1
G1 E-.8 F1800
G1 E.8
; FEATURE: Outer wall
G1 X20 Y20 E1 F1200
; FEATURE: Inner wall
G1 X21 Y20 E1
; FEATURE: Bottom surface
G1 X30 Y20 E1 F1800
; CHANGE_LAYER
M140 S60
G1 Z.4
M204 S2000
; FEATURE: Outer wall
G1 X30 Y30 E1 F6000
; CHANGE_LAYER
G1 Z.6
G1 X40 Y30 E1
; CHANGE_LAYER
M106 S255
G1 Z.8
M204 S4000
; FEATURE: Sparse infill
G1 X40 Y40 E1
";

fn judge(settings: &PrintSettings, text: &str) -> ProofReport {
    let facts = GcodeFacts::builtin().unwrap();
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16 * 1024,
    };
    let scan = proof::scan(text.as_bytes(), facts, &limits);
    let expected = Expected::for_settings(settings, None).unwrap();
    proof::judge(
        &expected,
        &scan,
        Keymap::builtin().unwrap(),
        facts,
        &SystemProfiles::builtin().unwrap().bed_types,
    )
}

fn set(lines: &mut [(String, String)], key: &str, value: &str) {
    lines.iter_mut().find(|(k, _)| k == key).unwrap().1 = value.to_owned();
}

#[test]
fn a_file_that_shows_every_asked_setting_passes() {
    let settings = recipe_settings();
    let report = judge(&settings, &stream(&settings, |_| {}));
    assert!(report.passed(), "{report:#?}");
    // Every fact was measured, and the chamber fan is only reported.
    let fact = |id: &str| report.facts.iter().find(|fact| fact.id == id).unwrap();
    assert_eq!(fact("bed_first_layer").measured, Some(65.0));
    assert_eq!(fact("bed_layer_3").measured, Some(60.0));
    assert_eq!(fact("part_fan_delay").measured, Some(4.0));
    assert_eq!(fact("first_layer_wall_speed").measured, Some(20.0));
    assert_eq!(fact("first_layer_fill_speed").measured, Some(30.0));
    assert_eq!(fact("chamber_fan_first_layer").measured, Some(127.0));
    assert!(fact("chamber_fan_first_layer").ok);
}

#[test]
fn each_way_of_missing_the_asked_settings_has_its_own_code() {
    let settings = recipe_settings();
    let base = stream(&settings, |_| {});
    let cases: Vec<(&str, String)> = vec![
        // The echo.
        (
            "setting_not_applied",
            stream(&settings, |lines| {
                set(lines, "initial_layer_speed", "50,50")
            }),
        ),
        (
            "setting_not_applied",
            stream(&settings, |lines| set(lines, "wall_loops", "2")),
        ),
        (
            "setting_not_applied",
            stream(&settings, |lines| set(lines, "curr_bed_type", "Cool Plate")),
        ),
        // An unwritten sticking field must state the baseline.
        (
            "setting_not_applied",
            stream(&settings, |lines| {
                set(lines, "elefant_foot_compensation", "0.2")
            }),
        ),
        // Any echo outside the field's range, written or not; a token Hotend does not know.
        (
            "profile_value_out_of_range",
            stream(&settings, |lines| set(lines, "outer_wall_speed", "500,50")),
        ),
        (
            "profile_value_out_of_range",
            stream(&settings, |lines| set(lines, "brim_type", "auto_brim")),
        ),
        // The measured facts.
        (
            "bed_temperature_not_applied",
            base.replace("M140 S65", "M140 S55"),
        ),
        (
            "bed_temperature_not_applied",
            base.replace("M140 S60", "M140 S65"),
        ),
        ("fan_on_first_layer", base.replace("M106 P2 S0\n", "")),
        (
            "fan_on_first_layer",
            base.replace(
                "; CHANGE_LAYER\nM140 S60",
                "; CHANGE_LAYER\nM106 S255\nM140 S60",
            ),
        ),
        (
            "fan_on_first_layer",
            base.replace(
                "; FEATURE: Bottom surface",
                "M106 S10\n; FEATURE: Bottom surface",
            ),
        ),
        (
            "first_layer_too_fast",
            base.replace("G1 X10 Y10 F1200", "G1 X10 Y10 F3000"),
        ),
        (
            "first_layer_too_fast",
            base.replace("G1 X30 Y20 E1 F1800", "G1 X30 Y20 E1 F2400"),
        ),
        (
            "brim_missing",
            base.replace("; FEATURE: Brim", "; FEATURE: Outer wall"),
        ),
        (
            "unexpected_prime_tower",
            base.replace(
                "G1 X30 Y30 E1 F6000",
                "G1 X30 Y30 E1 F6000\n; FEATURE: Prime tower\nG1 X50 Y50 E1",
            ),
        ),
        (
            "unexpected_filament_change",
            base.replace("; filament: 1", "; filament: 1,2"),
        ),
        // Completeness comes first.
        (
            "proof_incomplete",
            stream(&settings, |lines| {
                lines.retain(|(key, _)| key != "brim_width")
            }),
        ),
        (
            "proof_incomplete",
            stream(&settings, |lines| {
                lines.push(("wall_loops".into(), "3".into()))
            }),
        ),
        ("proof_incomplete", base.replace("; CONFIG_BLOCK_END\n", "")),
        (
            "proof_incomplete",
            base.replace("; FEATURE: Inner wall", "; FEATURE: Skirt"),
        ),
        (
            "proof_incomplete",
            base.replace(
                "; FEATURE: Brim\nG1 X10 Y10 F1200",
                "; FEATURE: Brim\nG1 X10 Y10",
            ),
        ),
        ("proof_incomplete", base.replace("; CHANGE_LAYER\n", "")),
        ("proof_incomplete", base.replace("; filament: 1\n", "")),
    ];
    for (code, text) in cases {
        let report = judge(&settings, &text);
        assert_eq!(report.code, Some(code), "{report:#?}");
        assert!(!report.passed());
        if code == "proof_incomplete" {
            assert_eq!(report.status, ProofStatus::Incomplete);
        }
        // A failed proof is an error with that code and a plain sentence.
        let error = report.error();
        assert_eq!(error.code(), code);
        assert!(error.to_string().contains("Nothing") || code == "proof_incomplete");
    }
}

#[test]
fn a_plan_with_other_settings_does_not_pass_on_this_file() {
    let recipe = recipe_settings();
    let stock = stock_settings();
    let report = judge(&stock, &stream(&recipe, |_| {}));
    assert_eq!(report.code, Some("setting_not_applied"), "{report:#?}");
    let sentence = report.error().to_string();
    assert!(sentence.contains("asked"), "{sentence}");
}

#[test]
fn the_report_holds_parsed_values_only() {
    let settings = recipe_settings();
    // Text in the file that must never reach the report: in a setting Hotend reads, in one it
    // does not read, in a feature name and in a comment.
    let text = stream(&settings, |lines| {
        set(lines, "sparse_infill_pattern", "CANARY");
        lines.push(("printer_notes".into(), "CANARY".into()));
    })
    .replace("; FEATURE: Sparse infill", "; FEATURE: CANARY\n; CANARY");
    let report = judge(&settings, &text);
    assert_eq!(report.code, Some("profile_value_out_of_range"));
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("CANARY"), "{json}");
    assert!(!report.error().to_string().contains("CANARY"));
    assert!(json.contains("\"unreadable\""), "{json}");
}

/// [`judge`] for a file sliced by Hotend's helper, which wrote the keys of `written` (with the
/// values of the stream's settings block) and nothing else.
fn judge_written(settings: &PrintSettings, text: &str, written: &[&str]) -> ProofReport {
    let facts = GcodeFacts::builtin().unwrap();
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16 * 1024,
    };
    let scan = proof::scan(text.as_bytes(), facts, &limits);
    let block: std::collections::BTreeMap<String, Vec<String>> = written
        .iter()
        .map(|key| {
            let value = scan.config[*key].split(',').map(str::to_owned).collect();
            ((*key).to_owned(), value)
        })
        .collect();
    let expected = Expected::for_settings(settings, Some(block)).unwrap();
    proof::judge(
        &expected,
        &scan,
        Keymap::builtin().unwrap(),
        facts,
        &SystemProfiles::builtin().unwrap().bed_types,
    )
}

/// The keys Hotend's helper writes for `settings`: every enabled row that applies and whose
/// field is set.
fn keys_written(settings: &PrintSettings) -> Vec<&'static str> {
    Keymap::builtin()
        .unwrap()
        .rows()
        .iter()
        .filter(|row| {
            row.enabled && Keymap::applies(row, settings) && !settings.get(row.field).is_unset()
        })
        .map(|row| &*Box::leak(row.key.clone().into_boxed_str()))
        .collect()
}

/// The PETG stream on the Textured PEI plate with both Cool Plate keys at 0, as the installed
/// PETG profile holds them (measured 30 November 2026).
fn petg_stream(edit: impl FnOnce(&mut Vec<(String, String)>)) -> String {
    let settings = petg_settings();
    // The body's bed commands, for the plan's PETG bed of 70.
    stream(&settings, |lines| {
        set(lines, "cool_plate_temp", "0");
        set(lines, "cool_plate_temp_initial_layer", "0");
        edit(lines);
    })
    .replace("M140 S65", &format!("M140 S{}", bed(&settings, true)))
    .replace("M140 S60", &format!("M140 S{}", bed(&settings, false)))
}

fn bed(settings: &PrintSettings, first: bool) -> String {
    use hotend_settings::model::Field;
    let field = if first {
        Field::FirstLayerBed
    } else {
        Field::LayersBed
    };
    format!("{}", settings.get(field).number().unwrap())
}

fn out_of_range(report: &ProofReport) -> Vec<&str> {
    report
        .echo
        .iter()
        .filter(|row| row.code == Some("profile_value_out_of_range"))
        .map(|row| row.key.as_str())
        .collect()
}

#[test]
fn a_petg_file_with_the_profiles_own_zero_for_a_plate_not_in_use_passes() {
    let settings = petg_settings();
    let written = keys_written(&settings);
    assert!(
        !written.contains(&"cool_plate_temp_initial_layer"),
        "{written:?}"
    );
    let report = judge_written(&settings, &petg_stream(|_| {}), &written);
    assert!(report.passed(), "{}: {report:#?}", report.sentence());
}

#[test]
fn only_the_profiles_own_zero_on_a_plate_not_in_use_is_let_through() {
    let settings = petg_settings();
    let written = keys_written(&settings);
    let refused = |report: &ProofReport, key: &str| {
        assert!(!report.passed(), "{key}: passed");
        assert!(
            out_of_range(report).contains(&key),
            "{key}: {:?}",
            out_of_range(report)
        );
    };
    // 0 on the plate in use.
    let report = judge_written(
        &settings,
        &petg_stream(|lines| set(lines, "textured_plate_temp_initial_layer", "0")),
        &written,
    );
    refused(&report, "textured_plate_temp_initial_layer");
    assert!(
        report
            .sentence()
            .contains("the Textured PEI Plate's bed temperature of the first layer is 0 in the sliced file (the plate in use)"),
        "{}",
        report.sentence()
    );
    // 0 on the plate in use even where Hotend did not write the key: still refused as out of
    // range (the plate in use is never let through).
    let unwritten: Vec<&str> = written
        .iter()
        .copied()
        .filter(|key| *key != "textured_plate_temp_initial_layer")
        .collect();
    let report = judge_written(
        &settings,
        &petg_stream(|lines| set(lines, "textured_plate_temp_initial_layer", "0")),
        &unwritten,
    );
    refused(&report, "textured_plate_temp_initial_layer");
    // A 0 Hotend wrote.
    let mut with_cool = written.clone();
    with_cool.push("cool_plate_temp_initial_layer");
    let report = judge_written(&settings, &petg_stream(|_| {}), &with_cool);
    refused(&report, "cool_plate_temp_initial_layer");
    assert!(
        report
            .sentence()
            .contains("the Cool Plate's bed temperature of the first layer is 0 in the sliced file (a plate not in use)"),
        "{}",
        report.sentence()
    );
    // A file sliced elsewhere: whether Hotend wrote the key is not known.
    let report = judge(&settings, &petg_stream(|_| {}));
    refused(&report, "cool_plate_temp_initial_layer");
    // A file that states another plate than the planned one.
    let report = judge_written(
        &settings,
        &petg_stream(|lines| set(lines, "curr_bed_type", "High Temp Plate")),
        &written,
    );
    refused(&report, "cool_plate_temp_initial_layer");
    // Any other value out of range on a plate not in use.
    for value in ["5", "200", "0.5"] {
        let report = judge_written(
            &settings,
            &petg_stream(|lines| set(lines, "cool_plate_temp_initial_layer", value)),
            &written,
        );
        refused(&report, "cool_plate_temp_initial_layer");
    }
}

#[test]
fn a_pla_file_is_judged_by_the_same_rule() {
    // PLA: the recipe's file passes as before; a 0 on the Cool Plate keys is refused when the
    // file comes from elsewhere, and let through only as the profile's own 0 of a plate not in
    // use when Hotend's helper wrote the file (the rule is the same for every material).
    let settings = recipe_settings();
    assert!(judge(&settings, &stream(&settings, |_| {})).passed());
    let zero = stream(&settings, |lines| set(lines, "cool_plate_temp", "0"));
    assert!(!judge(&settings, &zero).passed());
    let report = judge_written(&settings, &zero, &keys_written(&settings));
    assert!(report.passed(), "{}", report.sentence());
}

/// Support material is a measured fact, not only an echo: a file must have extruding moves
/// under a support feature exactly when supports were asked for, on any layer. Support on the
/// first layer is held to the first layer speed of the walls.
#[test]
fn support_material_is_present_exactly_when_supports_were_asked_for() {
    use hotend_settings::model::{Field, Value};

    let supported = supported_settings();
    assert_eq!(supported.get(Field::SupportsEnabled), Value::Flag(true));
    let with_support = |body: &str, layer_1: &str| {
        body.replace(
            "; FEATURE: Bottom surface",
            &format!("; FEATURE: Support\n{layer_1}\n; FEATURE: Bottom surface"),
        )
    };
    let on = stream(&supported, |_| {});
    let fact = |report: &ProofReport| {
        report
            .facts
            .iter()
            .find(|fact| fact.id == "supports")
            .cloned()
            .unwrap()
    };
    // Asked for and present on the first layer: passes, the moves counted.
    let report = judge(&supported, &with_support(&on, "G1 X31 Y21 E1 F1200"));
    assert!(report.passed(), "{report:#?}");
    assert_eq!(fact(&report).measured, Some(1.0));
    // The support roof can lie directly on the bed. A feed between the
    // wall and fill limits is too fast even when the profile echo is correct.
    let interface = |feed: u32| {
        with_support(
            &on,
            &format!("; FEATURE: Support interface\nG1 X31 Y21 E1 F{feed}"),
        )
    };
    assert!(judge(&supported, &interface(1200)).passed());
    assert_eq!(
        judge(&supported, &interface(1500)).code,
        Some("first_layer_too_fast")
    );
    let unknown = interface(1200).replace("Support interface", "Support transition");
    assert_eq!(judge(&supported, &unknown).code, Some("proof_incomplete"));
    // Present only higher up, under the interface feature: passes.
    let higher = on.replace(
        "G1 X40 Y30 E1\n",
        "G1 X40 Y30 E1\n; FEATURE: Support interface\nG1 X41 Y30 E1\n; FEATURE: Outer wall\n",
    );
    assert!(judge(&supported, &higher).passed());
    // Asked for and absent: the file is not used.
    let report = judge(&supported, &on);
    assert!(!report.passed());
    assert_eq!(report.code, Some("support_missing"), "{report:#?}");
    // Not asked for and present: not used either.
    let plain = recipe_settings();
    let report = judge(
        &plain,
        &with_support(&stream(&plain, |_| {}), "G1 X31 Y21 E1 F1200"),
    );
    assert_eq!(report.code, Some("support_unexpected"), "{report:#?}");
    // Support on the first layer faster than the walls may be printed there.
    let report = judge(&supported, &with_support(&on, "G1 X31 Y21 E1 F3000"));
    assert_eq!(report.code, Some("first_layer_too_fast"), "{report:#?}");
    // A move that only travels under a support feature is not support material.
    let report = judge(&supported, &with_support(&on, "G1 X31 Y21 F1200"));
    assert_eq!(report.code, Some("support_missing"), "{report:#?}");
}

/// The ids of the facts that failed.
fn failed(report: &ProofReport) -> Vec<&'static str> {
    report
        .facts
        .iter()
        .filter(|fact| !fact.ok)
        .map(|fact| fact.id)
        .collect()
}

/// The slender plan's stream (level 2 on Textured PEI: first layer 0.25 mm, walls 15 and
/// bottom 25 mm/s on it, part fan off for 5 layers, outer wall limit 100 mm/s, accelerations
/// 4000 and 2000 mm/s2): the body's heights shifted by 0.05 mm, its first layer slowed to the
/// plan's speeds and the part fan left off. Every value is made up here.
fn slender_stream() -> (PrintSettings, String) {
    let settings = slender_settings();
    let text = stream(&settings, |_| {})
        .replace("M140 S65", &format!("M140 S{}", bed(&settings, true)))
        .replace("M140 S60", &format!("M140 S{}", bed(&settings, false)))
        .replace("G1 Z.2\n", "G1 Z.25\n")
        .replace("G1 Z.4\n", "G1 Z.45\n")
        .replace("G1 Z.6\n", "G1 Z.65\n")
        .replace("G1 Z.8\n", "G1 Z.85\n")
        .replace("F1200", "F900")
        .replace("F1800\n", "F1500\n")
        .replace("M106 S255\n", "");
    (settings, text)
}

#[test]
fn the_heights_and_the_motion_limits_are_read_from_the_commands() {
    use hotend_settings::model::{Field, Value};

    let fact = |report: &ProofReport, id: &str| {
        report
            .facts
            .iter()
            .find(|fact| fact.id == id)
            .map(|fact| (fact.asked, fact.measured))
    };
    // The recipe (first layer as installed, 0.2 mm; no motion limits): the heights from the
    // commands, and no motion fact.
    let recipe = recipe_settings();
    let base = stream(&recipe, |_| {});
    let report = judge(&recipe, &base);
    assert!(report.passed(), "{}", report.sentence());
    assert_eq!(
        fact(&report, "first_layer_height"),
        Some((Some(0.2), Some(0.2)))
    );
    assert_eq!(
        fact(&report, "first_layer_lowest"),
        Some((Some(0.2), Some(0.4)))
    );
    assert_eq!(
        fact(&report, "second_layer_height"),
        Some((Some(0.4), Some(0.4)))
    );
    for id in [
        "outer_wall_speed",
        "acceleration",
        "outer_wall_acceleration",
    ] {
        assert_eq!(fact(&report, id), None, "{id}");
    }

    // The slender plan: all six facts measured, and they hold.
    let (slender, on) = slender_stream();
    assert_eq!(slender.get(Field::FirstLayerHeight), Value::Decimal(0.25));
    let report = judge(&slender, &on);
    assert!(report.passed(), "{}", report.sentence());
    assert_eq!(
        fact(&report, "first_layer_height"),
        Some((Some(0.25), Some(0.25)))
    );
    assert_eq!(
        fact(&report, "second_layer_height"),
        Some((Some(0.45), Some(0.45)))
    );
    assert_eq!(
        fact(&report, "outer_wall_speed"),
        Some((Some(100.0), Some(100.0)))
    );
    assert_eq!(
        fact(&report, "acceleration"),
        Some((Some(4000.0), Some(4000.0)))
    );
    assert_eq!(
        fact(&report, "outer_wall_acceleration"),
        Some((Some(2000.0), Some(2000.0)))
    );

    // Each way of missing them fails with its own fact and code.
    let cases: Vec<(&str, &str, PrintSettings, String)> = vec![
        // A layer-1 move at 0.30 mm when 0.25 was asked.
        (
            "first_layer_height",
            "first_layer_height_not_applied",
            slender.clone(),
            on.replace("G1 X20 Y10 E1\n", "G1 X20 Y10 Z.3 E1\nG1 Z.25\n"),
        ),
        // A first layer of 0.25 mm when 0.20 was planned.
        (
            "first_layer_height",
            "first_layer_height_not_applied",
            recipe.clone(),
            base.replace("G1 Z.2\n", "G1 Z.25\n"),
        ),
        // The second layer at 0.50 mm.
        (
            "second_layer_height",
            "first_layer_height_not_applied",
            slender.clone(),
            on.replace("G1 Z.45\n", "G1 Z.5\n"),
        ),
        // An extruding move after the start routine below layer 1, with relative E (the
        // stream's own `M83`) and as an arc.
        (
            "first_layer_lowest",
            "extrusion_below_first_layer",
            slender.clone(),
            on.replace(
                "; MACHINE_START_GCODE_END\n",
                "; MACHINE_START_GCODE_END\nG1 Z.1\nG1 X5 Y5 E.5\n",
            ),
        ),
        (
            "first_layer_lowest",
            "extrusion_below_first_layer",
            slender.clone(),
            on.replace(
                "; MACHINE_START_GCODE_END\n",
                "; MACHINE_START_GCODE_END\nG1 X5 Y5 Z.1\nG2 X7 Y5 I1 J0 E.5\n",
            ),
        ),
        // With absolute E as well.
        (
            "first_layer_lowest",
            "extrusion_below_first_layer",
            slender.clone(),
            on.replace(
                "; MACHINE_START_GCODE_END\n",
                "; MACHINE_START_GCODE_END\nM82\nG92 E0\nG1 Z.1\nG1 X5 Y5 E.5\nM83\n",
            ),
        ),
        // A move at the first layer's own height on a later layer.
        (
            "first_layer_lowest",
            "extrusion_below_first_layer",
            slender.clone(),
            on.replace("G1 Z.65\n", "G1 Z.25\n"),
        ),
        // A faster outer wall above the first layer.
        (
            "outer_wall_speed",
            "outer_wall_too_fast",
            slender.clone(),
            on.replace("G1 X30 Y30 E1 F6000", "G1 X30 Y30 E1 F7200"),
        ),
        // A higher acceleration for the outer wall, and for the rest.
        (
            "outer_wall_acceleration",
            "acceleration_above_limit",
            slender.clone(),
            on.replace("M204 S2000\n", "M204 S3000\n"),
        ),
        (
            "acceleration",
            "acceleration_above_limit",
            slender.clone(),
            on.replace("M204 S4000\n", "M204 S5000\n"),
        ),
    ];
    for (id, code, settings, text) in cases {
        let report = judge(&settings, &text);
        assert_eq!(failed(&report), [id], "{id}: {}", report.sentence());
        assert_eq!(report.code, Some(code), "{id}");
    }

    // Moves of the end routine are not the part's; without its marker they are.
    let ended = format!("{on}; MACHINE_END_GCODE_START\nG1 Z.1\nG1 X5 Y5 E.5\n");
    assert!(judge(&slender, &ended).passed());
    let unmarked = format!("{on}G1 Z.1\nG1 X5 Y5 E.5\n");
    let report = judge(&slender, &unmarked);
    assert_eq!(failed(&report), ["first_layer_lowest"]);

    // What the commands do not show makes the proof incomplete, never passed.
    for (missing, text) in [
        (
            "the end of the printer's start routine is not marked",
            on.replace("; MACHINE_START_GCODE_END\n", ""),
        ),
        (
            "an extruding move of the part with no height commanded before it",
            on.replace("G1 Z.25\n", ""),
        ),
        (
            "an extruding move of the part with no height commanded before it",
            on.replace("G1 Z.25\n", "G1 Z.25\nG28\n"),
        ),
        (
            "no outer wall move above the first layer, so its limits cannot be shown to hold",
            on.replace(
                "M204 S2000\n; FEATURE: Outer wall\n",
                "M204 S2000\n; FEATURE: Outer perimeter\n",
            ),
        ),
        (
            "an outer wall move with no commanded speed",
            on.replace("G1 X30 Y30 E1 F6000", "G1 X30 Y30 E1 F0")
                .replace("F900", "F0")
                .replace("F1500\n", "F0\n"),
        ),
        (
            "an extruding move on layer 2 or later with no acceleration Hotend can read",
            on.replace("M204 S2000\n", "M204 P2000 T3000\n"),
        ),
        (
            "an extruding move on layer 2 or later with no acceleration Hotend can read",
            on.replace("M204 S2000\n", ""),
        ),
    ] {
        let report = judge(&slender, &text);
        assert_eq!(report.status, ProofStatus::Incomplete, "{missing}");
        assert!(
            report.missing.iter().any(|said| said == missing),
            "{missing}: {:?}",
            report.missing
        );
    }
}

/// The outer wall limit holds for the slicer's `Overhang wall` lines too: a faster one fails the
/// same fact with the same code, and one at the limit passes.
#[test]
fn wall_lines_over_nothing_are_held_to_the_outer_wall_limit() {
    let (slender, on) = slender_stream();
    let with_overhang = |feed: &str| {
        on.replace(
            "G1 X30 Y30 E1 F6000\n",
            &format!("G1 X30 Y30 E1 F6000\n; FEATURE: Overhang wall\nG1 X31 Y30 E.5 F{feed}\n; FEATURE: Outer wall\nG1 X32 Y30 E.5 F6000\n"),
        )
    };
    let report = judge(&slender, &with_overhang("6000"));
    assert!(report.passed(), "{}", report.sentence());
    let report = judge(&slender, &with_overhang("7200"));
    assert_eq!(failed(&report), ["outer_wall_speed"]);
    assert_eq!(report.code, Some("outer_wall_too_fast"));
    let fact = report
        .facts
        .iter()
        .find(|fact| fact.id == "outer_wall_speed")
        .unwrap();
    assert_eq!((fact.asked, fact.measured), (Some(100.0), Some(120.0)));
}
