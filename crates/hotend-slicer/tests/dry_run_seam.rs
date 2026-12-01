//! The dry run of a plan's settings through the core's seam (`SliceBackend::check_settings`
//! and `read_installed`), on made-up profiles that make a real slice refuse in several ways:
//! every refusal reaches the core as code and slicer key, never a value, in the order the
//! profile reader meets them. Only the sandboxed profile reader runs; a script stands in for
//! the installed program and is never started.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
mod common;

#[cfg(unix)]
mod unix {
    use std::sync::Arc;

    use super::common::*;
    use hotend_core::{SettingRefusal, SettingsAnswer, SettingsCheck, SliceBackend};
    use hotend_slicer::{CoreSliceBackend, SlicerKind};

    /// The holder recipe's keys, with made-up values that refuse: a missing key, an entry
    /// that is no number, a list where a text belongs, a value never measured.
    fn refusing_tree() -> SystemTree {
        let tree = SystemTree::new();
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": ["5"], "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "nil", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "enable_support": "0", "enable_prime_tower": "1",
                "support_type": "tree(auto)", "support_threshold_angle": "30",
                "support_on_build_plate_only": "0",
                "sparse_infill_density": "15%", "sparse_infill_pattern": "grid",
                "seam_position": "aligned",
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        tree.put(
            "filament",
            "Generic PLA @BBL X2D 0.4 nozzle",
            r#"{"type": "filament", "name": "Generic PLA @BBL X2D 0.4 nozzle", "from": "system",
                "instantiation": "true", "inherits": "fdm_filament_common",
                "filament_type": ["PLA"], "filament_density": ["1.24"],
                "textured_plate_temp": ["55"],
                "close_fan_the_first_x_layers": ["1"], "first_x_layer_fan_speed": ["40"],
                "additional_cooling_fan_speed": ["70"],
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        tree
    }

    fn check(settings: hotend_settings::PrintSettings) -> SettingsCheck {
        SettingsCheck {
            printer_id: "bambu-x2d".into(),
            slicer_executables: Default::default(),
            print_settings: settings,
        }
    }

    #[tokio::test]
    async fn every_refusal_reaches_the_core_as_code_and_key() {
        if !sandbox_ready("every_refusal_reaches_the_core_as_code_and_key") {
            return;
        }
        let tree = refusing_tree();
        // A program that states the measured version for `--help` (what finding it runs) and
        // leaves a mark for anything else: the dry run must never start it.
        let program = Script::new(
            SlicerKind::BambuStudio,
            r#"if [ "$1" = --help ]; then echo "BambuStudio-02.09.01.70:"; else echo ran > "$(dirname "$0")/ran.txt"; fi"#,
        );
        let mut config = tree.config();
        config
            .executables
            .insert(SlicerKind::BambuStudio, program.installation.path.clone());
        let slicer = Arc::new(hotend_slicer::Slicer::new(config).unwrap());
        let backend = CoreSliceBackend::new(Arc::clone(&slicer));

        // Before the installation was found (by a slice or the doctor): nothing to check
        // against, and nothing is started to find it.
        let answer = backend
            .check_settings(check(recipe_settings()))
            .await
            .unwrap();
        assert_eq!(answer, SettingsAnswer::NotApplicable);
        let found = slicer.detect_kind(SlicerKind::BambuStudio).unwrap();
        assert!(found.iter().any(|i| !i.fake), "{found:?}");

        // Nothing read yet: not a check.
        let answer = backend
            .check_settings(check(recipe_settings()))
            .await
            .unwrap();
        assert_eq!(answer, SettingsAnswer::NotRead);
        assert!(
            backend
                .read_installed(check(recipe_settings()))
                .await
                .unwrap()
        );

        let answer = backend
            .check_settings(check(recipe_settings()))
            .await
            .unwrap();
        let SettingsAnswer::Checked { refused: dry } = answer else {
            panic!("not checked: {answer:?}")
        };
        let codes: Vec<(&str, &str)> = dry
            .iter()
            .map(|r| (r.code.as_str(), r.key.as_str()))
            .collect();
        assert_eq!(
            codes,
            [
                ("setting_shape_mismatch", "brim_width"),
                ("setting_not_numeric", "initial_layer_speed"),
                ("setting_key_missing", "textured_plate_temp_initial_layer"),
            ]
        );
        // Each in Hotend's words for the plan field and its value.
        let words: Vec<&str> = dry.iter().map(|r| r.setting.as_str()).collect();
        assert_eq!(
            words,
            [
                "brim width of 5 mm",
                "first layer speed of 20 mm/s",
                "bed temperature of the first layer of 65 C",
            ],
            "{dry:?}"
        );
        // The rows people read name no code, no slicer key, no rule id.
        let mut verdict = hotend_core::modeling::Printability::not_judged();
        verdict.status = hotend_core::modeling::VerdictStatus::Planned;
        verdict.plate_type = Some("textured-pei".into());
        verdict.plate = Some(hotend_core::modeling::Judged {
            supports: hotend_core::modeling::Supports::Off,
            bridges_mm: None,
            brim: hotend_core::modeling::Brim {
                kind: "outer".into(),
                width_mm: 5.0,
            },
            level: 1,
            rules: vec!["AD-1".into()],
        });
        verdict.slicer_check = hotend_core::modeling::SlicerCheck::Checked {
            refused: dry.clone(),
        };
        for row in hotend_core::modeling::verdict_text::rows(&verdict).unwrap() {
            assert_eq!(machine_token(&row.text), None, "{row:?}");
        }
        // The same, refusal by refusal, as the reader itself gives them.
        let real = slicer
            .reader_refusals("bambu-x2d", &recipe_settings())
            .unwrap()
            .unwrap();
        let dry: Vec<(String, String)> = dry.into_iter().map(|r| (r.code, r.key)).collect();
        assert_eq!(dry, real);
        // A value never measured is carried with its own code, after the others.
        let angle = supported_settings_asking(
            hotend_settings::model::Field::SupportsThreshold,
            hotend_settings::model::Value::Whole(40),
        );
        let SettingsAnswer::Checked { refused } =
            backend.check_settings(check(angle)).await.unwrap()
        else {
            panic!("not checked");
        };
        assert!(
            refused.contains(&SettingRefusal {
                code: "setting_unmeasured".into(),
                key: "support_threshold_angle".into(),
                setting: "support angle of 40 degrees".into(),
            }),
            "{refused:?}"
        );
        // The program was never started.
        assert!(!program.installation.path.with_file_name("ran.txt").exists());
    }

    /// A snake_case token (a code or a slicer key) or a rule id (`AD-1`) in a text.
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

    #[tokio::test]
    async fn a_stand_in_slicer_is_not_checked() {
        let tree = refusing_tree();
        let backend = CoreSliceBackend::new(Arc::new(tree.slicer()));
        let answer = backend
            .check_settings(check(recipe_settings()))
            .await
            .unwrap();
        assert_eq!(answer, SettingsAnswer::NotApplicable);
    }
}
