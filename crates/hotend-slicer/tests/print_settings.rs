//! Hotend's print settings on the way to a real Bambu Studio, with scripts standing in for the
//! program inside the sandbox: the plan's values reach the flattened profiles through the keymap,
//! a value never measured is refused before the program runs, the plate of the plan and of the
//! job must agree, a nozzle size without a profile is refused, and a slice without settings is
//! labelled. The profile tree is made up; only key names are the measured ones.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
mod common;

#[cfg(unix)]
mod unix {
    use super::common::*;
    use hotend_slicer::SlicerKind;

    /// A tree whose process and filament profiles carry the keys of the holder recipe, with
    /// made-up stock values.
    fn recipe_tree() -> SystemTree {
        let tree = SystemTree::new();
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": "5", "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "enable_support": "0", "enable_prime_tower": "1",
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
                "textured_plate_temp": ["55"], "textured_plate_temp_initial_layer": ["55"],
                "close_fan_the_first_x_layers": ["1"], "first_x_layer_fan_speed": ["40"],
                "additional_cooling_fan_speed": ["70"],
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        tree
    }

    fn recipe_job(dir: &JobDir) -> hotend_slicer::SliceJob {
        let mut job = placed_box_job(dir);
        job.filaments = vec![filament(1, "pla-generic", "PLA", 1)];
        job.bed_type = Some("textured-pei".into());
        job.print_settings = Some(recipe_settings());
        job.nozzle_diameter_mm = Some(0.4);
        job
    }

    #[test]
    fn the_plans_values_reach_the_profiles_and_an_unproven_file_is_refused() {
        if !sandbox_ready("the_plans_values_reach_the_profiles_and_an_unproven_file_is_refused") {
            return;
        }
        let tree = recipe_tree();
        let slicer = tree.slicer();
        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let job = recipe_job(&dir);
        let silent = Script::new(SlicerKind::BambuStudio, "echo \"$*\" > args.txt; exit 0");
        let error = slicer.slice_with(&silent.installation, &job).unwrap_err();
        assert_eq!(error.code(), "result_missing");
        // The profiles the program was given: the installed ones with the plan on top.
        let process = job_profile(&dir, "process.json");
        assert_eq!(process["curr_bed_type"], "Textured PEI Plate");
        assert_eq!(process["brim_type"], "outer_only");
        assert_eq!(process["brim_object_gap"], "0");
        assert_eq!(process["wall_loops"], "3");
        assert_eq!(process["enable_prime_tower"], "0");
        assert_eq!(
            process["initial_layer_speed"],
            serde_json::json!(["20", "20", "20", "20", "20", "20"])
        );
        let filament = job_profile(&dir, "filament_1.json");
        assert_eq!(
            filament["textured_plate_temp_initial_layer"],
            serde_json::json!(["65"])
        );
        assert_eq!(filament["textured_plate_temp"], serde_json::json!(["60"]));
        assert_eq!(
            filament["additional_cooling_fan_speed"],
            serde_json::json!(["30"])
        );
        assert_eq!(filament["filament_colour"], serde_json::json!(["#898989"]));
        // The machine profile gets no inventory for a slice.
        let machine = job_profile(&dir, "machine.json");
        assert!(machine.get("extruder_nozzle_count").is_none(), "{machine}");
        // The plate is in the process settings, not on the command line.
        let args = std::fs::read_to_string(dir.path.join("args.txt")).unwrap();
        assert!(!args.contains("curr-bed-type"), "{args}");
        assert!(
            args.contains("Generic") || args.contains("filament_1.json"),
            "{args}"
        );

        // A program that hands back a file that shows the asked settings and a first layer
        // that keeps to them: the slice is proven. One that hands back a file without them:
        // refused by the proof, and nothing of it is a result.
        let config = echo_block(&recipe_settings());
        let proven = replay(&real_shaped_gcode("02.09.01.70", &config, 65, RECIPE_BODY));
        let result = slicer.slice_with(&proven.installation, &job).unwrap();
        let codes = codes(&result.warnings);
        assert!(codes.contains(&"print_settings_proven"), "{codes:?}");
        let unproven = replay(&real_shaped_gcode("02.09.01.70", TEXTURED_55, 55, BOX_KEPT));
        let error = slicer.slice_with(&unproven.installation, &job).unwrap_err();
        assert_eq!(error.code(), "proof_incomplete", "{error}");
        let fast = replay(&real_shaped_gcode(
            "02.09.01.70",
            &config,
            65,
            &RECIPE_BODY.replace("F1200", "F3000"),
        ));
        let error = slicer.slice_with(&fast.installation, &job).unwrap_err();
        assert_eq!(error.code(), "first_layer_too_fast", "{error}");
    }

    /// Four layers of the fixtures' box where it lies, made up for these tests: the fans set
    /// before the first layer, brim and walls at 20 mm/s and the bottom at 30 mm/s on the first
    /// layer, the bed lowered to 60 C on layer 2, the part fan on from layer 4.
    const RECIPE_BODY: &str = "\
M106 S0
M106 P2 S0
M106 P10 S0
; CHANGE_LAYER
; FEATURE: Brim
G1 X0.2 Y0.2 Z0.2 F1200
G1 X19.8 Y0.2 E1
; FEATURE: Outer wall
G1 X19.8 Y29.8 E1
; FEATURE: Bottom surface
G1 X0.2 Y29.8 E1 F1800
; CHANGE_LAYER
M140 S60
; FEATURE: Outer wall
G1 X0.2 Y0.2 Z0.4 E1 F6000
; CHANGE_LAYER
G1 X19.8 Y0.2 Z0.6 E1
; CHANGE_LAYER
M106 S255
G1 X19.8 Y29.8 Z0.8 E1
";

    #[test]
    fn a_value_never_measured_is_refused_before_the_program_runs() {
        if !sandbox_ready("a_value_never_measured_is_refused_before_the_program_runs") {
            return;
        }
        let tree = recipe_tree();
        // The installed process holds the motion limits' keys (made-up values).
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": "5", "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "enable_support": "0", "enable_prime_tower": "1",
                "sparse_infill_density": "15%", "sparse_infill_pattern": "grid",
                "seam_position": "aligned",
                "outer_wall_speed": ["200", "500", "500", "50", "50", "50"],
                "default_acceleration": ["10000", "10000", "10000", "1000", "1000", "1000"],
                "outer_wall_acceleration": ["5000", "5000", "5000", "1000", "1000", "1000"],
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        let slicer = tree.slicer();
        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let mut job = recipe_job(&dir);
        // The slender plan's gentle motion (level 2) is measured on Textured PEI only: on the
        // Cool Plate its outer wall speed limit of 100 mm/s has never been sliced with. (Until
        // 1 December 2026 the slender plan's first layer of 0.25 mm was refused here, and until
        // 18 November 2026 the calm plan's `no_brim`.)
        job.print_settings = Some(slender_settings_on(hotend_settings::model::PlateType::Cool));
        job.bed_type = Some("cool".into());
        let ran = Script::new(SlicerKind::BambuStudio, "echo ran > ran.txt");
        let error = slicer.slice_with(&ran.installation, &job).unwrap_err();
        assert_eq!(error.code(), "setting_unmeasured", "{error}");
        let text = error.to_string();
        assert!(
            text.contains("outer wall speed limit of 100 mm/s")
                && text.contains("never been measured"),
            "{text}"
        );
        assert!(!dir.path.join("ran.txt").exists());

        // A key the installed profile lacks is not invented.
        tree.put(
            "filament",
            "Generic PLA @BBL X2D 0.4 nozzle",
            r#"{"type": "filament", "name": "Generic PLA @BBL X2D 0.4 nozzle", "from": "system",
                "instantiation": "true", "inherits": "fdm_filament_common",
                "filament_density": ["1.24"], "textured_plate_temp": ["55"],
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        let mut job = recipe_job(&dir);
        job.nozzle_diameter_mm = Some(0.4);
        let error = slicer.slice_with(&ran.installation, &job).unwrap_err();
        assert_eq!(error.code(), "setting_key_missing");
        assert!(!dir.path.join("ran.txt").exists());
    }

    /// Supports on, tree, at the installed angle are measured; a support kind or an angle
    /// that is not is refused before the program runs, with the asked value and what can
    /// be done to the part instead.
    #[test]
    fn a_support_kind_or_angle_never_measured_is_refused_with_what_can_be_done() {
        use hotend_settings::model::{Field, Value};
        if !sandbox_ready("a_support_kind_or_angle_never_measured_is_refused_with_what_can_be_done")
        {
            return;
        }
        let tree = recipe_tree();
        // The installed process holds supports off, tree, 30 degrees, everywhere.
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": "5", "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "enable_support": "0", "support_type": "tree(auto)",
                "support_threshold_angle": "30", "support_on_build_plate_only": "0",
                "enable_prime_tower": "1",
                "sparse_infill_density": "15%", "sparse_infill_pattern": "grid",
                "seam_position": "aligned",
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        let slicer = tree.slicer();
        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let ran = Script::new(SlicerKind::BambuStudio, "echo ran > ran.txt");
        for (field, value, said) in [
            (
                Field::SupportsKind,
                Value::Token("normal"),
                "support kind of normal",
            ),
            (
                Field::SupportsThreshold,
                Value::Whole(40),
                "support angle of 40",
            ),
        ] {
            let mut job = recipe_job(&dir);
            job.print_settings = Some(supported_settings_asking(field, value));
            let error = slicer.slice_with(&ran.installation, &job).unwrap_err();
            assert_eq!(error.code(), "setting_unmeasured", "{error}");
            let text = error.to_string();
            for words in [
                said,
                "has not been measured",
                "tree supports at the installed angle have been",
                "PRINT",
                "reshape the overhang",
                "split the part",
            ] {
                assert!(text.contains(words), "{words:?}: {text}");
            }
            assert!(!dir.path.join("ran.txt").exists());
        }
    }

    #[test]
    fn plate_nozzle_and_missing_settings_are_named() {
        if !sandbox_ready("plate_nozzle_and_missing_settings_are_named") {
            return;
        }
        let tree = recipe_tree();
        let slicer = tree.slicer();
        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let ran = Script::new(SlicerKind::BambuStudio, "echo ran > ran.txt");

        // The plan is for the Textured PEI plate; the job asks for another.
        let mut job = recipe_job(&dir);
        job.bed_type = Some("cool".into());
        let error = slicer.slice_with(&ran.installation, &job).unwrap_err();
        assert_eq!(error.code(), "invalid_job");
        assert!(error.to_string().contains("textured-pei"), "{error}");

        // A nozzle Hotend has no profile for, for the real program and for the stand-in.
        let mut job = recipe_job(&dir);
        job.nozzle_diameter_mm = Some(0.6);
        let error = slicer.slice_with(&ran.installation, &job).unwrap_err();
        assert_eq!(error.code(), "nozzle_not_supported");
        let text = error.to_string();
        assert!(text.contains("0.6 mm") && text.contains("0.4"), "{text}");
        assert!(!dir.path.join("ran.txt").exists());
        let stand_in_tree = SystemTree::new();
        let stand_in = stand_in_tree.slicer();
        let mut job = placed_box_job(&dir);
        job.nozzle_diameter_mm = Some(0.6);
        assert_eq!(
            stand_in.slice(&job).unwrap_err().code(),
            "nozzle_not_supported"
        );

        // Without print settings a real slice runs as before and says so.
        let mut job = recipe_job(&dir);
        job.print_settings = None;
        let silent = Script::new(SlicerKind::BambuStudio, "exit 0");
        let error = slicer.slice_with(&silent.installation, &job).unwrap_err();
        assert_eq!(error.code(), "result_missing");
        let process = job_profile(&dir, "process.json");
        assert!(process.get("brim_type").is_none(), "{process}");

        // The stand-in slices as it always has, settings or not, and its file stays labelled.
        let mut job = placed_box_job(&dir);
        job.print_settings = Some(recipe_settings());
        job.bed_type = Some("textured-pei".into());
        let result = stand_in.slice(&job).unwrap();
        let codes = codes(&result.warnings);
        assert!(codes.contains(&"fake_slicer"), "{codes:?}");
        assert!(!codes.contains(&"print_settings_proven"), "{codes:?}");
        assert!(!codes.contains(&"print_settings_missing"), "{codes:?}");

        // A project is made by the real program only.
        let error = stand_in.export_project(&job).unwrap_err();
        assert_eq!(error.code(), "project_export_failed");
    }

    /// The slender PLA plan (level 2, outer wall and its overhangs at 100) through the keymap
    /// and the profile helper: on Textured PEI `bridge_speed`, installed 50, 50, 50, 50, 200,
    /// 200, is written 50, 50, 50, 50, 100, 100 (as the real slice of 1 December 2026 wrote it)
    /// and the overhang steps stay as installed; on the Cool Plate the same plan is refused before
    /// the program runs with today's code (its outer wall limit is measured on Textured PEI only).
    #[test]
    fn the_slender_pla_plan_writes_the_measured_bridge_speed_on_textured_pei_only() {
        use hotend_settings::model::PlateType;
        if !sandbox_ready(
            "the_slender_pla_plan_writes_the_measured_bridge_speed_on_textured_pei_only",
        ) {
            return;
        }
        let tree = recipe_tree();
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": "5", "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "outer_wall_speed": ["200", "500", "500", "50", "50", "50"],
                "overhang_1_4_speed": ["0", "0", "0", "0", "0", "0"],
                "overhang_2_4_speed": ["50", "50", "50", "50", "50", "50"],
                "overhang_3_4_speed": ["30", "20", "20", "30", "20", "20"],
                "overhang_4_4_speed": ["10", "10", "10", "10", "10", "10"],
                "overhang_totally_speed": ["10", "10", "10", "10", "10", "10"],
                "bridge_speed": ["50", "50", "50", "50", "200", "200"],
                "default_acceleration": ["10000", "10000", "10000", "1000", "1000", "1000"],
                "outer_wall_acceleration": ["5000", "5000", "5000", "1000", "1000", "1000"],
                "enable_support": "0", "enable_prime_tower": "1",
                "sparse_infill_density": "15%", "sparse_infill_pattern": "grid",
                "seam_position": "aligned",
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        let slicer = tree.slicer();
        let silent = Script::new(SlicerKind::BambuStudio, "echo ran > ran.txt; exit 0");

        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let mut job = recipe_job(&dir);
        job.print_settings = Some(slender_settings());
        let error = slicer.slice_with(&silent.installation, &job).unwrap_err();
        assert_eq!(error.code(), "result_missing", "{error}");
        let process = job_profile(&dir, "process.json");
        assert_eq!(
            process["bridge_speed"],
            serde_json::json!(["50", "50", "50", "50", "100", "100"])
        );
        assert_eq!(
            process["overhang_2_4_speed"],
            serde_json::json!(["50", "50", "50", "50", "50", "50"])
        );

        let dir = JobDir::new(&["box_20x30x10.3mf"]);
        let mut job = recipe_job(&dir);
        job.print_settings = Some(slender_settings_on(PlateType::Cool));
        job.bed_type = Some("cool".into());
        let error = slicer.slice_with(&silent.installation, &job).unwrap_err();
        assert_eq!(error.code(), "setting_unmeasured", "{error}");
        assert!(
            error
                .to_string()
                .contains("outer wall speed limit of 100 mm/s"),
            "{error}"
        );
        assert!(!dir.path.join("ran.txt").exists());
    }

    /// [`recipe_tree`] with the outer wall and overhang speeds the TPU plan limits and a TPU
    /// filament profile, with made-up stock values in the installed shape (an overhang step of
    /// 0 is the slicer's "no slowdown").
    fn tpu_tree() -> SystemTree {
        let tree = recipe_tree();
        tree.put(
            "process",
            "0.20mm Standard @BBL X2D",
            r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
                "instantiation": "true", "inherits": "fdm_process_common",
                "layer_height": "0.2", "initial_layer_print_height": "0.2",
                "brim_width": "5", "brim_object_gap": "0.1",
                "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
                "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
                "outer_wall_speed": ["200", "500", "500", "50", "50", "50"],
                "overhang_1_4_speed": ["0", "0", "0", "0", "0", "0"],
                "overhang_2_4_speed": ["50", "50", "50", "50", "50", "50"],
                "overhang_3_4_speed": ["30", "20", "20", "30", "20", "20"],
                "overhang_4_4_speed": ["10", "10", "10", "10", "10", "10"],
                "overhang_totally_speed": ["10", "10", "10", "10", "10", "10"],
                "bridge_speed": ["50", "50", "50", "50", "200", "200"],
                "enable_support": "0", "enable_prime_tower": "1",
                "sparse_infill_density": "15%", "sparse_infill_pattern": "grid",
                "seam_position": "aligned",
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        tree.put(
            "filament",
            "Generic TPU @BBL X2D 0.4 nozzle",
            r#"{"type": "filament", "name": "Generic TPU @BBL X2D 0.4 nozzle", "from": "system",
                "instantiation": "true", "inherits": "fdm_filament_common",
                "filament_type": ["TPU"], "filament_density": ["1.24"],
                "textured_plate_temp": ["40"], "textured_plate_temp_initial_layer": ["40"],
                "close_fan_the_first_x_layers": ["1"], "first_x_layer_fan_speed": ["40"],
                "additional_cooling_fan_speed": ["70"],
                "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
        );
        tree
    }

    fn tpu_job(dir: &JobDir, settings: hotend_settings::PrintSettings) -> hotend_slicer::SliceJob {
        let mut job = placed_box_job(dir);
        job.filaments = vec![filament(1, "tpu-generic", "TPU", 1)];
        job.bed_type = Some("textured-pei".into());
        job.print_settings = Some(settings);
        job.nozzle_diameter_mm = Some(0.4);
        job
    }

    /// The TPU plan's outer wall limit, on overhangs too, through the keymap and the profile
    /// helper: exactly the measured entries are written (30 everywhere for the outer wall and
    /// for the overhang step installed above it); the overhang steps at or below 30 stay as
    /// installed, an entry of 0 stays 0; a plan without the limit leaves everything installed;
    /// another limit is refused before the program runs.
    #[test]
    fn the_tpu_plans_outer_wall_limit_is_written_only_as_measured() {
        if !sandbox_ready("the_tpu_plans_outer_wall_limit_is_written_only_as_measured") {
            return;
        }
        let tree = tpu_tree();
        let slicer = tree.slicer();
        let silent = Script::new(SlicerKind::BambuStudio, "echo ran > ran.txt; exit 0");
        let thirty = serde_json::json!(["30", "30", "30", "30", "30", "30"]);
        let installed = [
            (
                "outer_wall_speed",
                serde_json::json!(["200", "500", "500", "50", "50", "50"]),
            ),
            (
                "overhang_1_4_speed",
                serde_json::json!(["0", "0", "0", "0", "0", "0"]),
            ),
            (
                "overhang_2_4_speed",
                serde_json::json!(["50", "50", "50", "50", "50", "50"]),
            ),
            (
                "overhang_3_4_speed",
                serde_json::json!(["30", "20", "20", "30", "20", "20"]),
            ),
            (
                "overhang_4_4_speed",
                serde_json::json!(["10", "10", "10", "10", "10", "10"]),
            ),
            (
                "overhang_totally_speed",
                serde_json::json!(["10", "10", "10", "10", "10", "10"]),
            ),
            (
                "bridge_speed",
                serde_json::json!(["50", "50", "50", "50", "200", "200"]),
            ),
        ];
        let run = |settings| {
            let dir = JobDir::new(&["box_20x30x10.3mf"]);
            let error = slicer
                .slice_with(&silent.installation, &tpu_job(&dir, settings))
                .unwrap_err();
            assert_eq!(error.code(), "result_missing", "{error}");
            job_profile(&dir, "process.json")
        };

        let limited = run(tpu_settings());
        for (key, value) in &installed {
            let expected = match *key {
                "outer_wall_speed" | "overhang_2_4_speed" | "bridge_speed" => &thirty,
                _ => value,
            };
            assert_eq!(&limited[key], expected, "{key}");
        }
        let unlimited = run(tpu_settings_without_the_outer_wall_cap());
        for (key, value) in &installed {
            assert_eq!(&unlimited[key], value, "{key}");
        }

        for cap in [25, 60] {
            let dir = JobDir::new(&["box_20x30x10.3mf"]);
            let error = slicer
                .slice_with(
                    &silent.installation,
                    &tpu_job(&dir, tpu_settings_with_the_outer_wall_cap(cap)),
                )
                .unwrap_err();
            assert_eq!(error.code(), "setting_unmeasured", "{cap}: {error}");
            assert!(
                error
                    .to_string()
                    .contains(&format!("outer wall speed limit of {cap} mm/s")),
                "{error}"
            );
            assert!(!dir.path.join("ran.txt").exists(), "{cap}: the program ran");
        }
    }
}
