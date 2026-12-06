//! A material family stored against the slicer's table, as builds before the family rule
//! could store it (`petg-basic` as PLA on the X2D), is repaired once when the table becomes
//! known: when the slicer backend is installed into the core. Through the core's facade with
//! the stand-in slicer; nothing here talks to a model, a printer or the network.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use hotend_core::{Core, CoreConfig, MemorySecretStore, SecretBackend, Settings};
use hotend_slicer::Programs;

const MODEL: &str = include_str!("../../../python/tests/models/cable_box.py");

async fn core_at(test: &str, data: &Path) -> Option<Core> {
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
            panic!("{test} cannot run: {problem} (set HOTEND_TEST_ALLOW_SKIP=1 to skip instead)");
        }
    };
    Some(
        Core::open(CoreConfig {
            data_dir: Some(data.to_path_buf()),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            runtime: Some(runtime),
            ..CoreConfig::default()
        })
        .await
        .unwrap(),
    )
}

/// The store's files (database and journal), byte for byte.
fn stored(data: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(data)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("hotend.db"))
        })
        .map(|path| {
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();
    files.sort();
    files
}

#[tokio::test]
async fn a_family_stored_against_the_table_is_repaired_once_when_the_table_is_known() {
    let test = "a_family_stored_against_the_table_is_repaired_once_when_the_table_is_known";
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let Some(core) = core_at(test, &data).await else {
        return;
    };
    // Without a slicer backend there is no table: the pair is stored as a build before the
    // rule stored it, and a version is built and prepared for it.
    let mut settings = Settings {
        plate_type: Some("textured-pei".into()),
        ..Settings::default()
    };
    settings.material.id = "petg-basic".into();
    settings.material.family = "PLA".into();
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("Cable box").await.unwrap();
    let built = core
        .model_build(&project.id, None, MODEL, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let old = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert_eq!(old.material_family.as_deref(), Some("PLA"));

    // The table becomes known: the family is the table's, once, with an audit line and a
    // note.
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    let repaired = core.settings_get().await.unwrap();
    assert_eq!(
        (
            repaired.material.id.as_str(),
            repaired.material.family.as_str()
        ),
        ("petg-basic", "PETG")
    );
    let note = core.settings_note().await.unwrap().unwrap();
    assert!(
        note.contains("material `petg-basic` on printer bambu-x2d was PLA")
            && note.contains("changed it to PETG"),
        "{note}"
    );
    let audit: Vec<_> = core
        .audit_log(None, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == "settings" && entry.name == "material_family")
        .collect();
    assert_eq!(audit.len(), 1, "{audit:?}");
    let detail = serde_json::to_value(&audit[0]).unwrap();
    let text = detail.to_string();
    assert!(
        text.contains("\\\"old_family\\\":\\\"PLA\\\"") || text.contains("\"old_family\":\"PLA\""),
        "{text}"
    );
    assert!(text.contains("PETG"), "{text}");

    // A second install changes nothing, to the byte.
    let before = stored(&data);
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    assert!(
        stored(&data) == before,
        "a second install changed the store"
    );

    // The old preparation is no longer current, and preparing again says the version was
    // built for the other family.
    assert!(!old.is_current_for(&repaired));
    let again = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert_eq!(again.material_family.as_deref(), Some("PETG"));
    assert!(again.is_current_for(&repaired));
    assert!(
        again.warnings.iter().any(|warning| warning
            .contains("the material `petg-basic` as PLA (now PETG)")
            && warning.contains("build it again")),
        "{:?}",
        again.warnings
    );

    // Saving the settings ends the note.
    core.settings_set(repaired).await.unwrap();
    assert_eq!(core.settings_note().await.unwrap(), None);
}

#[tokio::test]
async fn a_store_that_agrees_with_the_table_is_left_byte_for_byte() {
    let test = "a_store_that_agrees_with_the_table_is_left_byte_for_byte";
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let Some(core) = core_at(test, &data).await else {
        return;
    };
    let mut settings = Settings::default();
    settings.material.id = "petg-basic".into();
    settings.material.family = "PETG".into();
    core.settings_set(settings).await.unwrap();
    let before = stored(&data);
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    assert!(stored(&data) == before, "the install changed a right store");
    assert_eq!(core.settings_note().await.unwrap(), None);

    // A printer without a table is never touched, whatever its family.
    let mut prusa = core.settings_get().await.unwrap();
    prusa.printer_id = "prusa-mk4s".into();
    prusa.material.family = "ABS".into();
    core.settings_set(prusa).await.unwrap();
    let before = stored(&data);
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    assert!(
        stored(&data) == before,
        "a printer without a table was touched"
    );
    assert_eq!(core.settings_get().await.unwrap().material.family, "ABS");
}
