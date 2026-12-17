//! One fresh Hotend project per Harbor trial. This is never packaged with the app.
use hotend_core::{
    Chosen, Core, Effort, MemorySecretStore, ProviderKind, ProviderSettings, RunEvent,
    attachments::Detail,
    secrets::{Secret, SecretStore, provider_key_name},
};
use serde::Deserialize;
use serde_json::json;
use std::{fs, path::PathBuf, sync::Arc};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    provider: Option<ProviderKind>,
    model: String,
    effort: Option<Effort>,
    #[serde(default)]
    source_step: bool,
    prompt: String,
    images: Vec<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::current_dir()?;
    let request: Request = serde_json::from_slice(&fs::read("request.json")?)?;
    let key = fs::read_to_string("credential")?;
    fs::remove_file("credential")?;
    let keys = Arc::new(MemorySecretStore::default());
    let kind = request.provider.unwrap_or(ProviderKind::Openai);
    if !matches!(kind, ProviderKind::Google | ProviderKind::Openai) {
        return Err("Unsupported benchmark provider".into());
    }
    keys.set(&provider_key_name(kind), Secret::new(key))?;
    fs::create_dir("data")?;
    let core = Core::open_benchcad(dir.join("data"), keys, request.effort).await?;
    let mut settings = core.settings_get().await?;
    settings.provider = Some(ProviderSettings {
        kind,
        model: request.model,
    });
    core.settings_set(settings).await?;
    // Consent covers only the mounted dataset inputs of this fresh, opt-in case.
    core.attachment_consent(kind, true).await?;
    // The benchmark may only select the fixed, read-only native input.
    let initial = if request.source_step {
        core.project_create_from_step("Design", std::path::Path::new("/input/source.step"))
            .await?
    } else {
        core.project_create("Design").await?
    };
    let original = initial.current_version;
    let project = initial.id;
    let mut chosen = Vec::new();
    for path in request.images {
        chosen = core
            .chat_attachment_add(&project, &project, &path)
            .await?
            .into_iter()
            .filter(|a| a.waiting)
            .map(|a| Chosen {
                sha256: a.sha256,
                detail: Detail::Normal,
            })
            .collect();
    }
    let mut run = core
        .message_send_with(&project, None, &request.prompt, None, &chosen)
        .await?;
    let mut events = Vec::new();
    let mut usage = serde_json::Value::Null;
    while let Some(event) = run.next().await {
        if let RunEvent::Agent { event: ref msg } = event {
            if msg["type"] == "usage" {
                usage = msg.clone();
            }
            if matches!(msg["type"].as_str(), Some("thinking" | "text_delta")) {
                continue;
            }
        }
        events.push(event);
    }
    let run_id = run.run_id.clone();
    let completion = run.completion().await?;
    let detail = core.project_get(&project, None).await?;
    // Never parse chat notices or a review change list as model output.
    // Original placements cannot be paired with a newer reviewed revision.
    let answer = completion.answer_for(detail.chat.current_version);
    let mut audit = core.audit_log(Some(&project), 1000).await?;
    audit.retain(|a| matches!(a.kind.as_str(), "agent" | "review" | "tool" | "egress"));
    audit.reverse();
    // Diagnostics only. Never award benchmark credit for internal checks,
    // a plausible design, a completed review, or a machine-specific hold.
    let assessment = if let Some(number) = detail.chat.current_version {
        let saved = core.version_get(&project, number).await?;
        let failures = |printer: bool| {
            saved
                .result
                .checks
                .iter()
                .filter(|row| {
                    row.is_print_check() == printer
                        && row.status == hotend_core::engine::CheckStatus::Fail
                })
                .map(|row| &row.id)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let files = saved
            .result
            .checks
            .iter()
            .find(|c| c.id == "exported_files");
        json!({"version":number, "design_eligible": saved.result.design_eligible(),
               "step_verified": files.is_some_and(|c| c.step_verified()),
               "file_comparison": files.map(|c| &c.data["formats"]),
               "design_failures": failures(false), "printer_failures": failures(true),
               "worker_status": saved.result.status.as_str()})
    } else {
        serde_json::Value::Null
    };
    let summary = json!({"assessment":assessment, "project":project,"initial_version":original,"version":detail.chat.current_version,"text":answer,
                       "run_id":run_id,"transcript":detail.transcript,"audit":audit,
                       "answer_version":completion.answer_version(),
                       "events":events,"usage":usage,"review":completion.review,"attachments":chosen.len()});
    fs::write("result.json", serde_json::to_vec(&summary)?)?;
    Ok(())
}
