//! The print verdict's dry run through the core, as the window calls it: the slicer the
//! person chose in the settings is found by the quick check (the doctor), the first build
//! starts the reading of the installed profiles and, the reading being quick, is checked;
//! so is the next, and a fresh look for the slicers in between loses nothing. Without a slicer
//! found, no build starts any program. A script stands in for Bambu Studio: it answers
//! `--help` like the measured version and leaves a mark for anything else.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
mod common;

#[cfg(unix)]
mod unix {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use super::common::*;
    use hotend_core::modeling::{SlicerCheck, VerdictStatus};
    use hotend_core::store::StepKind;
    use hotend_core::{Core, CoreConfig, MemorySecretStore, SecretBackend};
    use hotend_slicer::{CoreSliceBackend, SlicerKind};

    /// Process and filament profiles with the holder recipe's keys (made-up stock values).
    fn tree() -> SystemTree {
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

    /// A core with the engine, the backend made from `tree`'s configuration, and `program`
    /// chosen in the settings as the Bambu Studio to run.
    async fn opened(
        test: &str,
        tree: &SystemTree,
        program: &Path,
    ) -> Option<(tempfile::TempDir, Core)> {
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
                panic!("{test} cannot run: {problem}");
            }
        };
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::open(CoreConfig {
            data_dir: Some(tmp.path().join("data")),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            runtime: Some(runtime),
            // A wait long enough that the sandboxed reading is in, whatever the machine's load.
            verdict: hotend_core::modeling::VerdictOptions {
                settings_read_wait: Duration::from_secs(30),
            },
            ..CoreConfig::default()
        })
        .await
        .unwrap();
        core.set_slice_backend(Arc::new(CoreSliceBackend::from_config(tree.config())));
        let mut settings = core.settings_get().await.unwrap();
        settings.printer_id = "bambu-x2d".into();
        settings.plate_type = Some("textured-pei".into());
        settings.slicer_executables.insert(
            SlicerKind::BambuStudio.as_str().to_owned(),
            program.to_path_buf(),
        );
        core.settings_set(settings).await.unwrap();
        Some((tmp, core))
    }

    fn model() -> String {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../python/tests/models/plain_block.py");
        std::fs::read_to_string(path).unwrap()
    }

    async fn build_check(core: &Core, project: &str) -> SlicerCheck {
        let report = core
            .model_build(project, &model(), Default::default(), "")
            .await
            .unwrap();
        let verdict = report.printability.expect("a verdict");
        assert_eq!(verdict.status, VerdictStatus::Planned, "{verdict:?}");
        verdict.slicer_check
    }

    /// Waits until the reading the first verdict started has ended (its timeline step).
    async fn reading_done(core: &Core, project: &str) -> bool {
        for _ in 0..200 {
            let timeline = core.timeline_get(project).await.unwrap();
            if let Some(row) = timeline
                .rows
                .iter()
                .find(|row| row.kind == StepKind::Plan && row.name == "settings_read")
            {
                return row.ok;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the reading of the installed profiles did not end");
    }

    fn marker(program: &Path) -> PathBuf {
        program.with_file_name("ran.txt")
    }

    #[tokio::test]
    async fn the_quick_check_finds_the_chosen_slicer_and_the_second_build_is_checked() {
        let test = "the_quick_check_finds_the_chosen_slicer_and_the_second_build_is_checked";
        let tree = tree();
        let program = Script::new(
            SlicerKind::BambuStudio,
            r#"if [ "$1" = --help ]; then echo "BambuStudio-02.09.01.70:"; else echo ran > "$(dirname "$0")/ran.txt"; fi"#,
        );
        let Some((_tmp, core)) = opened(test, &tree, &program.installation.path).await else {
            return;
        };
        // The window's quick check on the Home view.
        let found = |rows: &[hotend_core::SlicerInstallation]| {
            rows.iter().any(|row| {
                row.kind == "bambu-studio"
                    && !row.stand_in
                    && row.path.as_deref() == Some(program.installation.path.as_path())
            })
        };
        let report = core.doctor_report(true).await;
        assert!(found(&report.slicers), "{:?}", report.slicers);
        let project = core.project_create("block").await.unwrap();
        // The first build: nothing read yet; the reading it starts is in within the wait.
        assert!(matches!(
            build_check(&core, &project.id).await,
            SlicerCheck::Checked { .. }
        ));
        assert!(reading_done(&core, &project.id).await);
        // The second build is checked.
        assert!(matches!(
            build_check(&core, &project.id).await,
            SlicerCheck::Checked { .. }
        ));
        // A fresh look for the slicers (the settings page) loses nothing.
        let rows = core.slicers_list().await.unwrap();
        assert!(found(&rows), "{rows:?}");
        assert!(matches!(
            build_check(&core, &project.id).await,
            SlicerCheck::Checked { .. }
        ));
        // What the verdict was made for holds the keymap's revision, the dry run's data.
        let detail = core.project_get(&project.id).await.unwrap();
        let current = detail.project.current_version.unwrap();
        let stored = core.version_get(&project.id, current).await.unwrap();
        let revisions = stored.printability.unwrap().made_for.unwrap().revisions;
        assert_eq!(
            revisions.get("keymap"),
            Some(&hotend_slicer::keymap::Keymap::builtin().unwrap().revision)
        );
        // No build started the program; only its `--help` ran.
        assert!(!marker(&program.installation.path).exists());
    }

    #[tokio::test]
    async fn without_a_slicer_found_no_build_starts_a_program_and_none_is_checked() {
        let test = "without_a_slicer_found_no_build_starts_a_program_and_none_is_checked";
        let tree = tree();
        // A program that leaves its mark whenever it is started, `--help` included.
        let program = Script::new(
            SlicerKind::BambuStudio,
            r#"echo ran > "$(dirname "$0")/ran.txt""#,
        );
        let Some((_tmp, core)) = opened(test, &tree, &program.installation.path).await else {
            return;
        };
        let project = core.project_create("block").await.unwrap();
        for _ in 0..2 {
            assert_eq!(
                build_check(&core, &project.id).await,
                SlicerCheck::NotChecked
            );
        }
        assert!(!marker(&program.installation.path).exists());
    }
}
