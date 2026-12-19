//! The correction's start, extra evidence and eventual regression are all
//! valid solids. Use real stored versions and real read-back, no model provider.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::core::{CoreConfig, MessageScope};
use crate::testutil::sandboxed_python;

#[tokio::test]
async fn repair_restores_the_last_verified_ancestor_and_respects_a_new_head() {
    let Some(runtime) = sandboxed_python("repair_restores_the_last_verified_ancestor").await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().to_owned()),
        runtime: Some(runtime),
        ..Default::default()
    })
    .await
    .unwrap();
    let id = core.project_create("Plate").await.unwrap().id;
    let (_tx, stop) = watch::channel(false);
    let new = NewCycle {
        project_id: id.clone(),
        chat_id: id.clone(),
        version: 1,
        id: new_id(),
        selective: None,
        scope: MessageScope {
            budget: crate::egress::MessageBudget::new(&core.settings_get().await.unwrap()),
            export_target: None,
            visual: false,
            intent: None,
            target: None,
        },
        stop,
    };
    let code = r#"from build123d import *
PARAMS = {}
def build(p, ctx):
    return {"plate": Box(40, 30, 4)}
"#;
    let verified = format!(
        r#"{code}
CONTRACT = {{"name": "plate", "parts": ["plate"], "requirements": [
    {{"kind":"dimension", "id":"height", "name":"Height", "part":"plate",
      "axis":"z", "value":4, "tolerance":0.1, "provenance":"guessed"}}]}}
"#
    );
    for script in [code, &verified, code] {
        let built = core
            .model_build(&id, None, script, Default::default(), "")
            .await
            .unwrap();
        assert_eq!(
            built.result.status,
            crate::engine::EngineStatus::Ok,
            "{:?}",
            built.result.error
        );
    }
    let mut baseline = core.version_get(&id, 1).await.unwrap().result;
    baseline
        .checks
        .push(core.files_for_review(&id, 1, None).await.unwrap());
    let mut state = State {
        version: 1,
        baseline,
        earlier: vec![],
        questions: vec![],
        open: vec![],
        reviewed: 1,
        reviewer: [0; 2],
        designer: [0; 2],
        summary: Summary::default(),
    };
    let deadline = tokio::time::Instant::now() + cycle::CYCLE_WALL;
    let end = core.keep_or_drop(&new, &mut state, 3, deadline).await;
    assert!(
        matches!(
            end,
            Some(End::Worse {
                back_to: 2,
                dropped: 3,
                ..
            })
        ),
        "{end:?}"
    );
    let head = || core.inner.modeler.current_version(&id, &id).unwrap().number;
    assert_eq!(head(), 2);
    assert!(
        state
            .baseline
            .checks
            .iter()
            .any(|c| c.data["requirement"] == "height" && c.data["met"] == true)
    );
    assert_eq!(core.versions_list(&id).await.unwrap().len(), 3);

    // A late result cannot undo the maker's explicit revert.
    core.version_revert(&id, None, 1).await.unwrap();
    assert_eq!(
        core.keep_or_drop(&new, &mut state, 3, deadline).await,
        Some(End::Changed)
    );
    assert_eq!(head(), 1);
}
