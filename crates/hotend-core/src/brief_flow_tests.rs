//! The printer and material brief through the whole core: a scripted agent logs the
//! `brief` parameter of each run. The brief is sent with the first message, byte for byte
//! as `Core::brief` gives it; again only after it changed; again after a run whose history
//! was not stored; and a refused provider switch changes nothing. No test reaches a
//! provider.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::AgentLimits;
use crate::core::{Core, CoreConfig, MessageRun};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Upstream, spawn_upstream};
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::testutil::{fake_agent, sandboxed_python};

struct Fixture {
    core: Core,
    _upstream: Upstream,
    project_id: String,
    tmp: tempfile::TempDir,
}

async fn fixture(test: &str) -> Option<Fixture> {
    let runtime = sandboxed_python(test).await?;
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    for kind in [ProviderKind::Anthropic, ProviderKind::Openai] {
        secrets
            .set(&provider_key_name(kind), Secret::new(KEY))
            .unwrap();
    }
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
    core.settings_set(Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "test-model".into(),
        }),
        plate_type: Some("textured-pei".into()),
        ..Settings::default()
    })
    .await
    .unwrap();
    let project_id = core.project_create("brief stand").await.unwrap().id;
    Some(Fixture {
        core,
        _upstream: upstream,
        project_id,
        tmp,
    })
}

impl Fixture {
    async fn run(&self, steps: Value) {
        let mut run: MessageRun = self
            .core
            .message_send(&self.project_id, None, &json!({"steps": steps}).to_string())
            .await
            .unwrap();
        let all = async { while run.next().await.is_some() {} };
        tokio::time::timeout(Duration::from_secs(120), all)
            .await
            .expect("the run did not end");
    }

    /// The `brief` parameter of the last stored run, as the scripted agent logged it.
    fn brief(&self) -> Value {
        let store = crate::store::Store::open(&self.tmp.path().join("hotend.db")).unwrap();
        let (_, history) = store
            .chat_history(&self.project_id, &self.project_id)
            .unwrap()
            .unwrap();
        history.last().unwrap()["log"][0]["params"]["brief"].clone()
    }

    async fn set_provider(&self, kind: ProviderKind) {
        let mut settings = self.core.settings_get().await.unwrap();
        settings.provider = Some(ProviderSettings {
            kind,
            model: "test-model".into(),
        });
        self.core.settings_set(settings).await.unwrap();
    }
}

fn log() -> Value {
    json!([{"params": ["brief"]}])
}

/// The first message gets the brief, byte for byte as `Core::brief`; the next one does not;
/// after a change of the settings the new brief goes once.
#[tokio::test]
async fn the_brief_goes_with_the_first_message_and_again_only_after_a_change() {
    let Some(f) =
        fixture("the_brief_goes_with_the_first_message_and_again_only_after_a_change").await
    else {
        return;
    };
    let first = f.core.brief().await.unwrap();
    assert!(first.starts_with(crate::brief::HEADER), "{first}");
    f.run(log()).await;
    assert_eq!(f.brief(), json!(first));
    f.run(log()).await;
    assert_eq!(f.brief(), Value::Null);
    let mut settings = f.core.settings_get().await.unwrap();
    settings.plate_type = Some("cool".into());
    f.core.settings_set(settings).await.unwrap();
    let second = f.core.brief().await.unwrap();
    assert_ne!(second, first);
    f.run(log()).await;
    assert_eq!(f.brief(), json!(second));
    f.run(log()).await;
    assert_eq!(f.brief(), Value::Null);
}

/// A run whose history was not stored (the agent ended without an answer) leaves the brief
/// unseen: the next message gets it again.
#[tokio::test]
async fn a_failed_run_sends_the_brief_again() {
    let Some(f) = fixture("a_failed_run_sends_the_brief_again").await else {
        return;
    };
    let block = f.core.brief().await.unwrap();
    f.run(json!([{"exit": 1}])).await;
    f.run(log()).await;
    assert_eq!(f.brief(), json!(block));
    f.run(log()).await;
    assert_eq!(f.brief(), Value::Null);
}

/// A provider switch the core refuses (the stored conversation was held with another
/// provider) changes nothing: back with the first provider, the brief is still seen.
#[tokio::test]
async fn a_refused_provider_switch_leaves_the_shown_brief_alone() {
    let Some(f) = fixture("a_refused_provider_switch_leaves_the_shown_brief_alone").await else {
        return;
    };
    let block = f.core.brief().await.unwrap();
    f.run(log()).await;
    assert_eq!(f.brief(), json!(block));
    f.set_provider(ProviderKind::Openai).await;
    let refused = f
        .core
        .message_send(&f.project_id, None, &json!({"steps": log()}).to_string())
        .await;
    assert!(refused.is_err());
    f.set_provider(ProviderKind::Anthropic).await;
    f.run(log()).await;
    assert_eq!(f.brief(), Value::Null);
}

impl Fixture {
    /// The text of the newest user message of the stored conversation.
    fn last_user_text(&self) -> String {
        let store = crate::store::Store::open(&self.tmp.path().join("hotend.db")).unwrap();
        let (_, history) = store
            .chat_history(&self.project_id, &self.project_id)
            .unwrap()
            .unwrap();
        history
            .iter()
            .rev()
            .find(|entry| entry["role"] == "user")
            .and_then(|entry| entry["content"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// A version of an invented shell and an exported print job of it; returns the job.
    fn exported_job(&self) -> String {
        let store = self.core.store_for_tests();
        let data = crate::paths::DataDir::resolve(Some(self.tmp.path())).unwrap();
        let staged = data.jobs_dir().join("staged-shell");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("model.py"), "shell").unwrap();
        std::fs::write(
            staged.join("result.json"),
            json!({"protocol": 0, "op": "build", "status": "ok", "error": null,
                   "params": {"cam_w": 60.0},
                   "param_specs": {"cam_w": {"default": 60.0, "min": 40.0, "max": 80.0,
                       "unit": "mm", "label": "Camera width", "provenance": "guessed"}}})
            .to_string(),
        )
        .unwrap();
        let version = store
            .create_version(
                &data,
                &self.project_id,
                &self.project_id,
                &staged,
                crate::store::NewVersion {
                    parent: None,
                    origin: "write_model_code".into(),
                    note: "shell".into(),
                    status: crate::store::VersionStatus::Ok,
                    code_sha256: "00".into(),
                    params: Default::default(),
                },
            )
            .unwrap();
        let record = crate::store::SliceRecord {
            project_id: self.project_id.clone(),
            version: version.number,
            profile_hash: "0000000000000001".into(),
            profile: "0.20mm".into(),
            summary: json!({}),
            job: json!({"plate": 1, "printer_id": "bambu-x2d",
                        "material": {"id": "pla-generic", "family": "PLA"},
                        "plate_type": "textured-pei", "nozzle_diameter_mm": 0.4}),
            created_at_ms: 1,
        };
        store.put_slice(&record).unwrap();
        let job = store.create_pending_print(&record, "ff", "").unwrap();
        store
            .update_print_job(
                &job.id,
                &["pending"],
                "exported",
                Some("export_to_folder"),
                &json!({}),
            )
            .unwrap();
        job.id
    }

    async fn report(&self, job: &str, outcome: &str, defects: &[&str]) {
        self.core
            .print_outcome_record(
                job,
                crate::outcomes::PrintOutcomeInput {
                    outcome: outcome.into(),
                    defects: defects.iter().map(|defect| (*defect).to_owned()).collect(),
                    rows: Vec::new(),
                    words: None,
                },
            )
            .await
            .unwrap();
    }
}

/// The print results of the version line go with the next message once; the message after
/// it, with no new report, carries none; a new report sends the block again.
#[tokio::test]
async fn print_results_go_with_a_message_once_and_again_after_a_new_report() {
    let Some(f) =
        fixture("print_results_go_with_a_message_once_and_again_after_a_new_report").await
    else {
        return;
    };
    f.run(log()).await;
    assert!(!f.last_user_text().contains(crate::outcomes::RESULTS_HEADER));
    let job = f.exported_job();
    f.report(&job, "defects", &["lifted"]).await;
    f.run(log()).await;
    let first = f.last_user_text();
    assert!(first.contains(crate::outcomes::RESULTS_HEADER), "{first}");
    assert!(first.contains("printed with defects"), "{first}");
    f.run(log()).await;
    assert!(!f.last_user_text().contains(crate::outcomes::RESULTS_HEADER));
    tokio::time::sleep(Duration::from_millis(5)).await;
    f.report(&job, "fine", &[]).await;
    f.run(log()).await;
    let again = f.last_user_text();
    assert!(again.contains(crate::outcomes::RESULTS_HEADER), "{again}");
    assert!(again.contains("printed fine"), "{again}");
}
