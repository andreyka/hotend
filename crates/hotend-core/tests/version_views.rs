//! Pictures are rendered where they are used: a build, a size set by the maker and a build of
//! the command line render none and leave no `views/` in the new version; `views_render` (the
//! `render_views` tool, the assistant's look) renders from the stored geometry, on a version
//! with or without stored pictures; and a version built before, with its `views/`, still
//! opens and keeps them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;

use hotend_core::CoreConfig;
use serde_json::{Value, json};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn no_views(dir: &std::path::Path, result: &hotend_core::EngineResult, what: &str) {
    assert!(
        result.artifacts.views.is_empty(),
        "{what}: {:?}",
        result.artifacts.views
    );
    assert!(!dir.join("views").exists(), "{what}: a views folder");
}

#[tokio::test]
async fn builds_and_size_sets_render_no_picture_and_views_are_rendered_on_request() {
    let test = "builds_and_size_sets_render_no_picture_and_views_are_rendered_on_request";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("block").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let first = built.version.unwrap().number;
    no_views(
        &core.version_get(&project.id, first).await.unwrap().dir,
        &built.result,
        "a build",
    );
    // A size set by the maker (the window's and `hotend param set`'s path).
    let set = core
        .parameter_set(&project.id, None, "side", 81.0)
        .await
        .unwrap();
    let second = set.version.unwrap().number;
    let detail = core.version_get(&project.id, second).await.unwrap();
    no_views(&detail.dir, &detail.result, "a size set");
    // On request, from the stored geometry: the version has no stored picture.
    let rendered = core
        .views_render(
            &project.id,
            None,
            vec!["iso".into(), "top".into()],
            None,
            [256, 256],
        )
        .await
        .unwrap();
    let names: Vec<&str> = rendered.iter().map(|view| view.name.as_str()).collect();
    assert_eq!(names, ["iso", "top"]);
    assert!(rendered.iter().all(|view| view.png.starts_with(PNG)));
    // Rendering stored nothing in the version.
    assert!(!detail.dir.join("views").exists());
}

/// Writes a version's file, which the store keeps read-only, and keeps it read-only.
fn put(path: &std::path::Path, bytes: &[u8]) {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(path, permissions).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

#[tokio::test]
async fn a_version_built_with_its_picture_still_opens_and_keeps_it() {
    let test = "a_version_built_with_its_picture_still_opens_and_keeps_it";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("block").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let number = built.version.unwrap().number;
    let before = core.version_get(&project.id, number).await.unwrap();
    let dir = before.dir.clone();
    // As a version built before: its picture stored and named in its result.
    let views = dir.join("views");
    std::fs::create_dir(&views).unwrap();
    put(&views.join("iso.png"), PNG);
    let mut result: Value =
        serde_json::from_slice(&std::fs::read(dir.join("result.json")).unwrap()).unwrap();
    result["artifacts"]["views"] = json!({"iso": "views/iso.png"});
    put(
        &dir.join("result.json"),
        &serde_json::to_vec(&result).unwrap(),
    );

    let detail = core.version_get(&project.id, number).await.unwrap();
    assert_eq!(
        detail.result.artifacts.views.get("iso").map(String::as_str),
        Some("views/iso.png")
    );
    // It shows as it did without the picture.
    assert_eq!(
        serde_json::to_value(&detail.print_rows).unwrap(),
        serde_json::to_value(&before.print_rows).unwrap()
    );
    assert_eq!(detail.result.parts.len(), before.result.parts.len());
    // The project opens with it, and pictures are still rendered from the geometry.
    let project_detail = core.project_get(&project.id, None).await.unwrap();
    assert_eq!(project_detail.versions.len(), 1);
    let rendered = core
        .views_render(&project.id, None, vec!["front".into()], None, [256, 256])
        .await
        .unwrap();
    assert!(rendered[0].png.starts_with(PNG));
    assert_eq!(std::fs::read(views.join("iso.png")).unwrap(), PNG);
}
