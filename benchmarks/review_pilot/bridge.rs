//! Compiled only as a cfg(test) module in a throwaway source snapshot.
//! All model traffic goes through Hotend's existing test-only loopback transport.
#![allow(clippy::unwrap_used)]

use crate::agent::{AgentCommand, RunEvent, StopReason};
use crate::core::{Core, CoreConfig};
use crate::egress::ProviderKind;
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::testutil::sandboxed_python;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::test]
#[ignore = "Requires a local replay server."]
async fn conversation() {
    let runtime = sandboxed_python("selective review policy").await.unwrap();
    let dir = PathBuf::from(std::env::var_os("PILOT_DIR").unwrap());
    let port: u16 = std::env::var("PILOT_PORT").unwrap().parse().unwrap();
    let mode = std::env::var("PILOT_MODE").unwrap();
    assert!(matches!(mode.as_str(), "off" | "always" | "selective"));
    let origin = format!("http://127.0.0.1:{port}");
    let kind: ProviderKind = serde_json::from_value(json!("openai")).unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    secrets
        .set(&provider_key_name(kind), Secret::new("inert-loopback-test"))
        .unwrap();
    let config = CoreConfig {
        data_dir: Some(dir.join("data")),
        config_dir: Some(dir.join("config")),
        agent: Some(AgentCommand::python_module(&runtime)),
        runtime: Some(runtime),
        review_cycle: true,
        ..CoreConfig::default()
    };
    let core = Core::open_with_upstream_for_tests(config, secrets, &origin)
        .await
        .unwrap();
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind,
            model: "gpt-6".into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(mode != "off");
    settings.review.selective = mode == "selective";
    settings.review.fix_rounds = 1;
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("Sample").await.unwrap().id;
    let brief = fs::read_to_string(dir.join("brief.txt")).unwrap();
    let mut run = core.message_send(&project, None, &brief).await.unwrap();
    let mut last = None;
    while let Some(event) = run.next().await {
        last = Some(event);
    }
    assert!(
        matches!(
            last,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Done,
                error: None
            })
        ),
        "{last:?}"
    );
    let review = run.review_result().await.unwrap();
    let active = core
        .store_for_tests()
        .chat(&project, &project)
        .unwrap()
        .current_version
        .unwrap();
    let versions = core.versions_list(&project).await.unwrap();
    let mut observations = Vec::new();
    for v in &versions {
        let detail = core.version_get(&project, v.number).await.unwrap();
        let step = detail.result.artifacts.step.as_ref().unwrap();
        fs::copy(
            detail.dir.join(step),
            dir.join(format!("{}.step", v.number)),
        )
        .unwrap();
        let mut outcomes = Vec::new();
        for check in &detail.result.checks {
            if check.data["kind"] == "functional_probe" || check.data["kind"] == "requirement" {
                outcomes.push(json!({
                    "kind": check.data["kind"],
                    "requirement": check.data["requirement"],
                    "behavior": check.data["behavior"],
                    "met": check.data["met"],
                }));
            }
        }
        observations.push(json!({"n":v.number,"hash":v.code_sha256,"outcomes":outcomes}));
    }
    let report = json!({"active":active,"versions":observations,"review":review});
    fs::write(
        dir.join("result.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}
