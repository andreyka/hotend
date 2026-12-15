//! A speculative pair shares source metadata, never candidate geometry.
#![allow(clippy::unwrap_used)]
mod common;

use hotend_core::{CoreConfig, gateway::RunSession};
use serde_json::json;

#[tokio::test]
async fn a_cold_pair_indexes_once_and_builds_both_on_one_engine_slot() {
    let mut config = CoreConfig::default();
    config.jobs.max_concurrent = 1;
    let Some(t) = common::open_core(
        "a_cold_pair_indexes_once_and_builds_both_on_one_engine_slot",
        config,
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let p = &core.project_create("Compare heights").await.unwrap().id;
    let script = include_str!("../../../docs/examples/modular_cable_box.py");
    let built = core
        .model_build(p, None, script, Default::default(), "")
        .await
        .unwrap();
    assert_eq!(built.version.unwrap().number, 1);

    let height = |mm: i32| {
        let spec = json!({"default":mm, "min":26, "max":80, "unit":"mm",
                          "label":"Height", "provenance":"style"});
        json!({"edits":[{"kind":"parameter","name":"height","replacement":spec.to_string()}]})
    };
    let pair = |version| json!({"version":version, "candidates":[height(46), height(51)]});
    let gateway = core.gateway();
    let run = RunSession::new("cold", p, p);
    let result = gateway.call(&run, "compare_designs", pair(1)).await;
    assert!(result.ok, "{:?}", result.error);
    let text = result.text_content();
    assert_eq!(text.matches("Build ok").count(), 2, "{text}");
    assert!(gateway.call(&run, "list_features", json!({})).await.ok);
    let jobs = core
        .audit_log(Some(p), 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.run_id.as_deref() == Some("cold") && row.kind == "job")
        .map(|row| row.name)
        .collect::<Vec<_>>();
    // Index once, then two independent patches and two independent CAD jobs.
    assert_eq!(
        jobs.iter().filter(|op| *op == "features").count(),
        3,
        "{jobs:?}"
    );
    assert_eq!(
        jobs.iter().filter(|op| *op == "build").count(),
        2,
        "{jobs:?}"
    );
    assert_eq!(core.versions_list(p).await.unwrap().len(), 1);

    // A slider update keeps the source hash. Cached metadata must not authorize
    // an old version, or mask a changed script in this temporary project.
    let changed = core.parameter_set(p, None, "width", 127.0).await.unwrap();
    assert_eq!(changed.version.unwrap().number, 2);
    let repeat = RunSession::new("repeat", p, p);
    let stale = gateway.call(&repeat, "compare_designs", pair(1)).await;
    assert_eq!(stale.error.unwrap().code, "design_conflict");
    let dir = core.version_get(p, 2).await.unwrap().dir;
    std::fs::rename(dir.join("model.py"), dir.join("original.py")).unwrap();
    std::fs::write(dir.join("model.py"), format!("{script}\n# changed\n")).unwrap();
    let altered = gateway.call(&repeat, "compare_designs", pair(2)).await;
    assert!(
        altered
            .error
            .unwrap()
            .message
            .contains("Stored source does not match")
    );
    // Every rebuild of a stored script uses the same digest check before
    // it can run, even when no feature index is requested.
    for (tool, args) in [
        ("run_checks", json!({})),
        ("sweep_parameters", json!({"params":[{"name":"width"}]})),
        ("set_parameter", json!({"name":"width","value":125.0})),
    ] {
        let refused = gateway.call(&repeat, tool, args).await;
        assert!(
            refused
                .error
                .unwrap()
                .message
                .contains("Stored source does not match"),
            "{tool}"
        );
    }
    assert_eq!(core.versions_list(p).await.unwrap().len(), 2);
    assert!(
        !core
            .audit_log(Some(p), 100)
            .await
            .unwrap()
            .iter()
            .any(|row| row.run_id.as_deref() == Some("repeat") && row.kind == "job")
    );
}
