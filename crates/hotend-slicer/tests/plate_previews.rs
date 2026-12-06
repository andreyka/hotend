//! Where the plate previews of a sliced file come from, through the core's facade with the
//! stand-in slicer (which draws none, as the headless Linux Bambu Studio does): Hotend's own
//! thumbnails until the person chooses, in the spool's colour; the slicer's own only when
//! the person chose them; and a preview the slicer drew is never replaced (previews.rs).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use common::*;
use hotend_core::{
    Core, CoreConfig, MemorySecretStore, PreviewsMode, SecretBackend, Settings, SpoolSettings,
};
use hotend_slicer::Programs;

const MODEL: &str = include_str!("../../../python/tests/models/cable_box.py");

/// A core with the stand-in slicer, or `None` when the test cannot prove anything here
/// (see `common::sandbox_ready`).
async fn opened(test: &str) -> Option<(tempfile::TempDir, Core)> {
    if !sandbox_ready(test) {
        return None;
    }
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => {
            if std::env::var_os("HOTEND_TEST_ALLOW_SKIP").is_some_and(|v| v == "1") {
                println!("SKIPPED {test}: no Python environment ({error})");
                return None;
            }
            panic!("{test} cannot run: no Python environment ({error})");
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    Some((tmp, core))
}

/// The plate preview of a sliced file as (width, height, RGBA pixels), when it has one.
fn plate_picture(file: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name("Metadata/plate_1.png")
        .ok()?
        .read_to_end(&mut bytes)
        .unwrap();
    let decoder = png::Decoder::new(std::io::BufReader::new(std::io::Cursor::new(bytes)));
    let mut reader = decoder.read_info().unwrap();
    let info = reader.info().clone();
    assert_eq!(
        (info.color_type, info.bit_depth),
        (png::ColorType::Rgba, png::BitDepth::Eight)
    );
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    Some((info.width, info.height, pixels))
}

/// The share of opaque pixels that are clearly red.
fn reddish(pixels: &[u8]) -> f64 {
    let opaque: Vec<&[u8]> = pixels.chunks_exact(4).filter(|p| p[3] == 255).collect();
    let red = opaque
        .iter()
        .filter(|p| {
            u16::from(p[0]) > u16::from(p[1]) + 40 && u16::from(p[0]) > u16::from(p[2]) + 40
        })
        .count();
    red as f64 / opaque.len().max(1) as f64
}

#[tokio::test]
async fn the_previews_are_hotends_thumbnails_in_the_spools_colour_until_the_person_chooses() {
    let Some((_tmp, core)) =
        opened("the_previews_are_hotends_thumbnails_in_the_spools_colour_until_the_person_chooses")
            .await
    else {
        return;
    };
    // Nothing chosen: the settings say `slicer`, as every settings file before the choice
    // existed does, and Hotend's thumbnails are used all the same.
    let settings = core.settings_get().await.unwrap();
    assert_eq!(
        (settings.previews, settings.previews_chosen),
        (PreviewsMode::Slicer, false)
    );
    assert_eq!(settings.previews_effective(), PreviewsMode::HotendMade);
    let project = core.project_create("Cable box").await.unwrap();
    let built = core
        .model_build(&project.id, None, MODEL, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);

    let grey = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    assert_eq!(
        grey.preparation.thumbnail_colour.as_deref(),
        Some("#a6a6a6")
    );
    assert!(
        grey.summary
            .warnings
            .iter()
            .any(|warning| warning.code == "hotend_made_previews")
    );
    let (width, height, pixels) = plate_picture(&grey.output_path).expect("a plate preview");
    assert_eq!((width, height), (512, 512));
    // A thumbnail, not a scaled diagnostic view: its corner is transparent.
    assert_eq!(pixels[3], 0);
    assert!(reddish(&pixels) < 0.01);

    // The spool's colour is the colour of the pictures: the plate is laid out again for it.
    core.settings_set(Settings {
        spool: SpoolSettings {
            colour: Some("#D03A2F".to_owned()),
            ..SpoolSettings::default()
        },
        ..core.settings_get().await.unwrap()
    })
    .await
    .unwrap();
    let red = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    assert_eq!(red.preparation.thumbnail_colour.as_deref(), Some("#d03a2f"));
    assert_ne!(red.output_path, grey.output_path);
    let (_, _, pixels) = plate_picture(&red.output_path).expect("a plate preview");
    assert!(reddish(&pixels) > 0.5, "{}", reddish(&pixels));

    // The person chooses the slicer's own: none is added, and none drawn with the layout.
    core.settings_set(Settings {
        previews: PreviewsMode::Slicer,
        previews_chosen: true,
        ..core.settings_get().await.unwrap()
    })
    .await
    .unwrap();
    let own = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    assert!(plate_picture(&own.output_path).is_none());
    assert!(
        !own.summary
            .warnings
            .iter()
            .any(|warning| warning.code == "hotend_made_previews")
    );
    let kept = core.settings_get().await.unwrap();
    assert_eq!(
        (kept.previews_effective(), kept.previews_chosen),
        (PreviewsMode::Slicer, true)
    );

    // An explicit choice of Hotend-made previews is kept as well.
    core.settings_set(Settings {
        previews: PreviewsMode::HotendMade,
        previews_chosen: true,
        ..core.settings_get().await.unwrap()
    })
    .await
    .unwrap();
    let chosen = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let (_, _, pixels) = plate_picture(&chosen.output_path).expect("a plate preview");
    assert!(reddish(&pixels) > 0.5);
    assert_eq!(
        core.settings_get().await.unwrap().previews_effective(),
        PreviewsMode::HotendMade
    );
}
