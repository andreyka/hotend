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
    model: String,
    effort: Option<Effort>,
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
    let kind = ProviderKind::Openai;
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
    let project = core.project_create("Design").await?.id;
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
    let review = run.review_result().await?;
    let detail = core.project_get(&project, None).await?;
    // A review fix replies with a change list. The structured submission
    // belongs to the original turn, the saved geometry to the active version.
    let mut audit = core.audit_log(Some(&project), 1000).await?;
    audit.retain(|a| matches!(a.kind.as_str(), "agent" | "review" | "tool" | "egress"));
    audit.reverse();
    let answer = detail
        .transcript
        .iter()
        .rev()
        .find(|line| line.run_id == run_id && line.role == "assistant" && line.remembered)
        .map(|line| &line.text);
    let summary = json!({"project":project,"version":detail.chat.current_version,"text":answer,
                       "run_id":run_id,"transcript":detail.transcript,"audit":audit,
                       "events":events,"usage":usage,"review":review,"attachments":chosen.len()});
    fs::write("result.json", serde_json::to_vec(&summary)?)?;
    Ok(())
}
