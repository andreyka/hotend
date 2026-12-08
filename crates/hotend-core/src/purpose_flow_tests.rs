//! One script, two branches, and a change of family in
//! Settings leads through the existing stale and rebuild path to the other one. The real
//! engine builds the `device_case` recipe (the invented sample phone) under a scripted agent;
//! no test reaches a provider.
//!
//! Built for TPU the case's hold fit is drawn as a stretch fit; with PLA chosen, the TPU
//! version carries the warning that it was built for another material (`BuiltFor`, the same
//! sentence the Print review and the preparation show), and the rebuild that sets a size to
//! its own value makes a version whose lip springs on corner cuts. A TPU design is never kept
//! silently for PLA.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::agent::AgentLimits;
use crate::core::{Core, CoreConfig, MessageRun};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, spawn_upstream};
use crate::engine::{EngineStatus, MaterialContext};
use crate::modeling::BuiltFor;
use crate::paths::DataDir;
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::testutil::{fake_agent, sandboxed_python};

const CASE: &str = include_str!("../../../python/hotend_fit/recipes/device_case.py");

fn material(id: &str, family: &str) -> MaterialContext {
    MaterialContext {
        id: id.into(),
        family: family.into(),
        density_g_cm3: None,
        max_overhang_deg: None,
    }
}

#[tokio::test]
async fn a_family_change_leads_through_the_rebuild_to_the_other_branch() {
    let Some(runtime) =
        sandboxed_python("a_family_change_leads_through_the_rebuild_to_the_other_branch").await
    else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    secrets
        .set(
            &provider_key_name(ProviderKind::Anthropic),
            Secret::new(KEY),
        )
        .unwrap();
    let upstream = spawn_upstream().await;
    let config = CoreConfig {
        data_dir: Some(tmp.path().to_path_buf()),
        agent: Some(fake_agent(&runtime)),
        runtime: Some(runtime),
        agent_limits: AgentLimits::default(),
        ..CoreConfig::default()
    };
    let core = Core::open_with_upstream_for_tests(config, secrets, &upstream.origin)
        .await
        .unwrap();
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "test-model".into(),
        }),
        material: material("tpu-95a", "TPU"),
        ..Settings::default()
    };
    core.settings_set(settings.clone()).await.unwrap();
    let project = core.project_create("device case").await.unwrap().id;
    let steps = json!({"steps": [{"tool": "write_model_code", "args": {"code": CASE}}]});
    let mut run: MessageRun = core
        .message_send(&project, None, &steps.to_string())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(240), async {
        while run.next().await.is_some() {}
    })
    .await
    .expect("the run did not end");

    // Built for TPU: the hold fit is drawn as a stretch fit, the brief takes the TPU entry.
    let first = core.version_get(&project, 1).await.unwrap();
    assert_eq!(
        first.result.status,
        EngineStatus::Ok,
        "{:?}",
        first.result.error
    );
    let (line, fits) = crate::purpose::review_of(&first.result, &[]);
    assert_eq!(fits.len(), 1, "{fits:?}");
    assert_eq!(fits[0].resolved_as.as_deref(), Some("stretch"));
    assert_eq!(
        fits[0].line(),
        "Sample phone: hold, a lip reaches over it; the shell grips by stretching."
    );
    let line = line.unwrap();
    assert!(
        line.contains(" Material: TPU, grips by stretching: \"soft\"."),
        "{line}"
    );

    // PLA chosen: the TPU version says it was built for another material.
    let data = DataDir::resolve(Some(tmp.path())).unwrap();
    let calibration = data
        .root()
        .join("calibration")
        .join(format!("{}.json", settings.printer_id));
    let first_dir = data.version_dir(&project, 1).unwrap();
    let stale = |dir: &std::path::Path, number: u32, id: &str, family: &str| {
        BuiltFor::print_warning(
            dir,
            number,
            &settings.printer_id,
            id,
            Some(family),
            None,
            &calibration,
        )
    };
    let warning = stale(&first_dir, 1, "pla-basic", "PLA").expect("a warning for PLA");
    assert!(warning.contains("tpu-95a"), "{warning}");
    // The family alone is compared too (a material whose id stays the same).
    assert!(stale(&first_dir, 1, "tpu-95a", "PLA").is_some());
    assert!(stale(&first_dir, 1, "tpu-95a", "TPU").is_none());

    // The rebuild path: a size set again to its own value builds for PLA.
    settings.material = material("pla-basic", "PLA");
    core.settings_set(settings.clone()).await.unwrap();
    let report = core
        .parameter_set(&project, None, "lip", 1.4)
        .await
        .unwrap();
    let second = report.version.expect("a new version").number;
    assert!(second > 1);
    let detail = core.version_get(&project, second).await.unwrap();
    assert_eq!(
        detail.result.status,
        EngineStatus::Ok,
        "{:?}",
        detail.result.error
    );
    let (line, fits) = crate::purpose::review_of(&detail.result, &[]);
    assert_eq!(fits[0].resolved_as.as_deref(), Some("snug"));
    assert_eq!(
        fits[0].line(),
        "Sample phone: hold, a lip reaches over it; the lip springs on cuts."
    );
    let line = line.unwrap();
    assert!(
        line.contains(" Material: PLA, the lip springs on cuts: \"stiff\"."),
        "{line}"
    );
    let second_dir = data.version_dir(&project, second).unwrap();
    assert!(stale(&second_dir, second, "pla-basic", "PLA").is_none());
    // The TPU version keeps its warning for PLA.
    assert!(stale(&first_dir, 1, "pla-basic", "PLA").is_some());
}
