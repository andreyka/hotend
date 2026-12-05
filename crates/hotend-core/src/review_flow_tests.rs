//! The design review end to end: the real engine builds the `device_case` recipe, the real
//! agent process (`python -I -m hotend_agent`) makes the review's one request through the real
//! egress, and a stand-in provider on loopback answers it with a scripted Anthropic answer. No
//! test reaches a provider.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::agent::{AgentCommand, AgentLimits};
use crate::core::{Core, CoreConfig, CoreError};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Reply, spawn_upstream};
use crate::review::{self, REVIEW_PROMPT, SECTIONS};
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::testutil::sandboxed_python;

const CASE: &str = include_str!("../../../python/hotend_fit/recipes/device_case.py");
/// Stands for the hidden checks of the later scored set: kept beside the project, in its name,
/// in its conversation and in the script's own comment, and never in what a review sends.
const MARKER: &str = "SCORED-SET-HIDDEN-CHECK-51c0";

/// One streamed Anthropic answer that ends with `stop_reason`.
fn answer(text: Option<&str>, stop_reason: &str) -> Reply {
    let mut events = vec![json!({"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 7900, "output_tokens": 1}}})];
    if let Some(text) = text {
        events.push(json!({"type": "content_block_start", "index": 0,
                           "content_block": {"type": "text", "text": ""}}));
        events.push(json!({"type": "content_block_delta", "index": 0,
                           "delta": {"type": "text_delta", "text": text}}));
        events.push(json!({"type": "content_block_stop", "index": 0}));
    }
    events.push(
        json!({"type": "message_delta", "usage": {"output_tokens": 2100},
                       "delta": {"stop_reason": stop_reason, "stop_sequence": null}}),
    );
    events.push(json!({"type": "message_stop"}));
    let chunks = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .map(String::into_bytes)
        .collect();
    Reply {
        status: 200,
        content_type: "text/event-stream",
        chunks,
    }
}

/// Every text of the system prompt of an Anthropic request body.
fn system_text(body: &Value) -> String {
    match &body["system"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

#[tokio::test]
async fn a_review_sends_the_version_alone_and_keeps_the_doubts_it_can_read() {
    let Some(runtime) =
        sandboxed_python("a_review_sends_the_version_alone_and_keeps_the_doubts_it_can_read").await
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
        agent: Some(AgentCommand::python_module(&runtime)),
        runtime: Some(runtime),
        agent_limits: AgentLimits::default(),
        ..CoreConfig::default()
    };
    let core = Core::open_with_upstream_for_tests(config, secrets, &upstream.origin)
        .await
        .unwrap();
    let settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    core.settings_set(settings).await.unwrap();
    let project = core
        .project_create(&format!("phone case {MARKER}"))
        .await
        .unwrap()
        .id;
    let code = format!("# {MARKER}\n{CASE}");
    let report = core
        .model_build(&project, &code, BTreeMap::new(), MARKER)
        .await
        .unwrap();
    let version = report.version.expect("the case built").number;
    std::fs::write(
        tmp.path().join("hidden_checks.json"),
        json!({"marker": MARKER}).to_string(),
    )
    .unwrap();

    // Off until the person turns it on: nothing is sent.
    let refused = core.review_run(&project, version).await.unwrap_err();
    assert!(
        matches!(refused, CoreError::NotConfigured(_)),
        "{refused:?}"
    );
    assert!(upstream.seen().is_empty());
    let (title, body) = core.review_consent_text(&project, version).await.unwrap();
    assert_eq!(title, review::CONSENT_TITLE);
    assert!(
        body.contains("4 pictures of the model (iso, top, front, left)"),
        "{body}"
    );
    assert!(
        body.contains("about 15 to 30 cents, at most 40 cents"),
        "{body}"
    );
    let agreed = core.review_consent(true).await.unwrap();
    assert!(review::consented(&agreed));

    let findings = json!({"findings": [
        {"row": "grips", "kind": "unproven", "doubt": "The lip looks short at the corners.",
         "where": "section XZ"},
        {"row": "nothing_like_it", "kind": "risk", "doubt": "The thin back may warp.",
         "where": "elsewhere"},
    ]});
    upstream.queue(answer(Some(&findings.to_string()), "end_turn"));
    let design = core.review_run(&project, version).await.unwrap();
    assert_eq!(design.outcome, "ok");
    assert_eq!(design.doubts(), 2);
    assert_eq!(design.findings[0].place.as_deref(), Some("section XZ"));
    assert_eq!(design.findings[1].row, "general");
    assert_eq!(design.findings[1].place, None);
    assert!(
        design
            .message
            .as_deref()
            .unwrap()
            .contains("another model's words")
    );

    // The one request: the fixed instructions, effort medium, at most 8,000 tokens, no
    // tool, the card's views and the two sections, and nothing of the project beyond the
    // version.
    let seen = upstream.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/v1/messages");
    let sent = String::from_utf8(seen[0].body.clone()).unwrap();
    assert!(
        !sent.contains(MARKER),
        "the review sent something it must not"
    );
    let body: Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(system_text(&body), REVIEW_PROMPT);
    assert_eq!(body["max_tokens"], json!(8000));
    assert_eq!(body["output_config"]["effort"], json!("medium"));
    assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());
    let content = body["messages"][0]["content"].as_array().unwrap();
    let texts: Vec<&str> = content.iter().filter_map(|b| b["text"].as_str()).collect();
    let (views, _) = review::card_review("case");
    let mut names: Vec<String> = views.iter().map(|v| format!("Picture: {v}")).collect();
    names.extend(SECTIONS.iter().map(|s| format!("Picture: {s}")));
    assert_eq!(
        &texts[1..],
        names.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(texts[0].starts_with("Kind: case."), "{}", texts[0]);
    assert!(texts[0].contains("What it must do"), "{}", texts[0]);
    let images = content.iter().filter(|b| b["type"] == "image").count();
    assert_eq!(images, views.len() + 2);

    // Kept, and shown while the input is the version's as built now.
    let detail = core.version_get(&project, version).await.unwrap();
    let shown = core
        .design_review_of(&project, version, &detail.result, &[])
        .expect("the review is shown");
    assert_eq!(shown.findings, design.findings);

    // A refusal and a cut answer keep no doubts; the newest review is the one shown.
    upstream.queue(answer(None, "refusal"));
    assert_eq!(
        core.review_run(&project, version).await.unwrap().outcome,
        "refused"
    );
    upstream.queue(answer(Some("{\"findings\": [{\"row\""), "max_tokens"));
    let cut = core.review_run(&project, version).await.unwrap();
    assert_eq!((cut.outcome.as_str(), cut.doubts()), ("cut", 0));
    let shown = core
        .design_review_of(&project, version, &detail.result, &[])
        .unwrap();
    assert_eq!(shown.outcome, "cut");

    // Turned off again: nothing more is sent.
    core.review_consent(false).await.unwrap();
    assert!(core.review_run(&project, version).await.is_err());
    assert_eq!(upstream.seen().len(), 3);
}
