//! The design review end to end: the real engine builds the `device_case` recipe, the real
//! agent process (`python -I -m hotend_agent`) makes the review's one request through the real
//! egress, and a stand-in provider on loopback answers it with a scripted Anthropic answer. No
//! test reaches a provider.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::attachments::{self, Detail};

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
/// The maker's own words: sent with the review.
const ASKED: &str = "MAKER-ASKED-a phone case whose lip keeps the phone in";
/// The assistant's reply, and a message sent after the version was built: never sent.
const REPLY: &str = "ASSISTANT-REPLY-MARKER-93ab";
const LATER: &str = "MAKER-LATER-MARKER-5d1e";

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
    let store = core.store_for_tests();
    let said = crate::util::new_id();
    core.attachment_consent(ProviderKind::Anthropic, true)
        .await
        .unwrap();
    let data = crate::paths::DataDir::resolve(Some(core.data_dir())).unwrap();
    let keep = |seed| {
        attachments::keep(
            &data,
            &project,
            &project,
            attachments::tests::redrawn(seed),
            String::new(),
            format!("{MARKER}.jpg"),
        )
        .unwrap()
        .0
    };
    let picture = keep(41);
    let pending = keep(42);
    attachments::mark_sent_for(
        &data,
        &project,
        &project,
        &said,
        &[(picture.sha256.clone(), Detail::Fine)],
        Some(ProviderKind::Anthropic),
    )
    .unwrap();
    store
        .append_chat_transcript(&project, &project, &said, "user", ASKED)
        .unwrap();
    store
        .append_chat_transcript(
            &project,
            &project,
            &said,
            "assistant",
            &format!("{REPLY} {MARKER}"),
        )
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let code = format!("# {MARKER}\n{CASE}");
    let report = core
        .model_build(&project, None, &code, BTreeMap::new(), MARKER)
        .await
        .unwrap();
    let version = report.version.expect("the case built").number;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    store
        .append_chat_transcript(&project, &project, &crate::util::new_id(), "user", LATER)
        .unwrap();
    std::fs::write(
        tmp.path().join("hidden_checks.json"),
        json!({"marker": MARKER}).to_string(),
    )
    .unwrap();

    // Turned off: nothing is sent, the settings say so, and why.
    core.reviews_off().await.unwrap();
    let refused = core
        .review_run(&project, version, &crate::util::new_id())
        .await
        .unwrap_err();
    assert!(
        matches!(refused, CoreError::NotConfigured(_)),
        "{refused:?}"
    );
    assert!(upstream.seen().is_empty());
    // Settings of a build without the switch: the last answer in the audit still counts.
    let mut settings = core.settings_get().await.unwrap();
    assert!(!settings.review.withdrawn);
    settings.review.automatic = None;
    core.settings_set(settings).await.unwrap();
    let mut settings = core.settings_get().await.unwrap();
    assert!(settings.review.withdrawn && !settings.review.on());
    assert!(
        !core.store_for_tests().setting("app").unwrap().unwrap()["review"]["withdrawn"]
            .as_bool()
            .unwrap()
    );
    // Turned on again in the settings.
    settings.review.automatic = Some(true);
    core.settings_set(settings).await.unwrap();
    assert!(core.settings_get().await.unwrap().review.on());

    let findings = json!({"verdict": "fix", "findings": [
        {"row": "grips", "kind": "unproven", "doubt": "The lip looks short at the corners.",
         "why": "The section shows no lip there.", "where": "section XZ", "again": null},
        {"row": "nothing_like_it", "kind": "risk", "doubt": "The thin back may warp.",
         "why": "It is wide and 1 mm thick.", "where": "elsewhere", "again": 1},
    ]});
    upstream.queue(answer(Some(&findings.to_string()), "end_turn"));
    let design = core
        .review_run(&project, version, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(design.outcome, "ok");
    assert_eq!(design.doubts(), 2);
    assert_eq!(design.findings[0].place.as_deref(), Some("section XZ"));
    assert_eq!(design.findings[1].row, "general");
    assert_eq!(design.findings[1].place, None);
    assert_eq!(
        design.findings[1].again, None,
        "a first review has no earlier doubt"
    );
    assert_eq!(design.verdict, "fix");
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
    assert!(
        !sent.contains(REPLY),
        "the review sent the assistant's reply"
    );
    assert!(
        !sent.contains(LATER),
        "the review sent a message newer than the version"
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
    names.push("Picture: Maker reference A".to_owned());
    assert_eq!(
        &texts[1..],
        names.iter().map(String::as_str).collect::<Vec<_>>()
    );
    // The goal first, then the part; the numbers of its files are there.
    assert!(texts[0].starts_with(review::ASKED_HEADING), "{}", texts[0]);
    assert!(texts[0].contains("\nKind: case."), "{}", texts[0]);
    assert!(
        texts[0].contains(&format!(
            "{}\nThe STEP and 3MF files were read back and match the design",
            review::FILES_HEADING
        )),
        "{}",
        texts[0]
    );
    assert!(texts[0].contains("What it must do"), "{}", texts[0]);
    assert!(
        texts[0].contains(&format!(
            "{}\n- \"{ASKED}\" [Maker reference A]\n",
            review::ASKED_HEADING
        )),
        "{}",
        texts[0]
    );
    let images = content.iter().filter(|b| b["type"] == "image").count();
    assert_eq!(images, views.len() + 3);
    let jpeg = &content.last().unwrap()["source"];
    assert_eq!(jpeg["media_type"], "image/jpeg");
    let b64 = base64::engine::general_purpose::STANDARD;
    assert_eq!(
        jpeg["data"],
        b64.encode(attachments::tests::redrawn(41).normal.bytes)
    );
    assert!(!sent.contains(&b64.encode(attachments::tests::redrawn(42).normal.bytes)));
    for private in [
        &picture.sha256,
        &picture.fine_sha256,
        &pending.sha256,
        &said,
    ] {
        assert!(!sent.contains(private));
    }
    let record = review::stored(store, &project, version).unwrap().unwrap();
    let audit = serde_json::to_string(&record).unwrap();
    assert!(!audit.contains(MARKER) && !audit.contains(&picture.sha256));
    assert!(!audit.contains(jpeg["data"].as_str().unwrap()));

    // Kept, and shown while the input is the version's as built now.
    let detail = core.version_get(&project, version).await.unwrap();
    let shown = core
        .design_review_of(&project, version, &detail.result, &[])
        .expect("the review is shown");
    assert_eq!(shown.findings, design.findings);

    // Withdrawal invalidates the stored review. Later requests contain
    // only rendered PNGs, even if this version still has the original chat.
    core.attachment_consent(ProviderKind::Anthropic, false)
        .await
        .unwrap();
    assert!(
        core.design_review_of(&project, version, &detail.result, &[])
            .is_none()
    );

    // A refusal and a cut answer keep no doubts; the newest review is the one shown.
    upstream.queue(answer(None, "refusal"));
    assert_eq!(
        core.review_run(&project, version, &crate::util::new_id())
            .await
            .unwrap()
            .outcome,
        "refused"
    );
    upstream.queue(answer(Some("{\"findings\": [{\"row\""), "max_tokens"));
    let cut = core
        .review_run(&project, version, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!((cut.outcome.as_str(), cut.doubts()), ("cut", 0));
    let shown = core
        .design_review_of(&project, version, &detail.result, &[])
        .unwrap();
    assert_eq!(shown.outcome, "cut");
    for seen in &upstream.seen()[1..] {
        let body = String::from_utf8_lossy(&seen.body);
        assert!(!body.contains("image/jpeg") && !body.contains("Maker reference A"));
    }

    // Turned off again: nothing more is sent.
    core.reviews_off().await.unwrap();
    assert!(
        core.review_run(&project, version, &crate::util::new_id())
            .await
            .is_err()
    );
    assert_eq!(upstream.seen().len(), 3);
}

/// A streamed Anthropic answer that begins and then never ends.
fn begun() -> Vec<Vec<u8>> {
    let start = json!({"type": "message_start", "message": {
        "id": "msg_2", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 7900, "output_tokens": 1}}});
    let block = json!({"type": "content_block_start", "index": 0,
                       "content_block": {"type": "text", "text": ""}});
    [start, block]
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .map(String::into_bytes)
        .collect()
}

/// Waits up to `seconds` for `done`.
async fn within(seconds: u64, done: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if done() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    done()
}

/// What shows a stopped review really stopped: the provider was hung up on and the agent
/// process is gone (its folder is removed after it exits).
async fn stopped(hung_up: &std::sync::atomic::AtomicBool, jobs: &std::path::Path, run_id: &str) {
    assert!(
        within(20, || hung_up.load(std::sync::atomic::Ordering::SeqCst)).await,
        "the provider's answer is still being read"
    );
    assert!(
        within(20, || !jobs.join(run_id).exists()).await,
        "the agent process of {run_id} is still there"
    );
}

#[tokio::test]
async fn a_review_stops_at_the_ceiling_its_time_limit_and_when_its_caller_goes() {
    let test = "a_review_stops_at_the_ceiling_its_time_limit_and_when_its_caller_goes";
    let Some(runtime) = sandboxed_python(test).await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let jobs = tmp.path().join("jobs");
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
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(true);
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("stand").await.unwrap().id;
    let report = core
        .model_build(&project, None, CASE, BTreeMap::new(), "")
        .await
        .unwrap();
    let version = report.version.expect("the case built").number;
    let store = core.store_for_tests();

    // A run id must be a new UUID.
    let bad = core
        .review_run(&project, version, "../x")
        .await
        .unwrap_err();
    assert!(matches!(bad, CoreError::InvalidInput(_)), "{bad:?}");

    // The most started in the last minutes (of any project and outcome): the next is refused
    // before anything is rendered or sent, and the refusal says when.
    for _ in 0..review::REVIEWS_PER_DAY {
        store
            .audit(crate::store::NewAudit {
                kind: review::START_KIND,
                name: "v1".to_owned(),
                outcome: "started".to_owned(),
                ..crate::store::NewAudit::default()
            })
            .unwrap();
    }
    let refused = core
        .review_run(&project, version, &crate::util::new_id())
        .await
        .unwrap_err();
    let CoreError::InvalidInput(sentence) = &refused else {
        panic!("{refused:?}");
    };
    assert!(
        sentence.starts_with("Hotend starts at most 60 design reviews"),
        "{sentence}"
    );
    assert!(sentence.ends_with("possible in 24 hours."), "{sentence}");
    // The clock moves 23 and a half hours on (the starts move back as far): still refused.
    let minute = 60_000;
    store.shift_audit_for_tests(review::START_KIND, -(review::DAY_MS - 30 * minute));
    let refused = core
        .review_run(&project, version, &crate::util::new_id())
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.ends_with("possible in 30 minutes."), "{refused}");
    assert!(upstream.seen().is_empty());
    // Half an hour more: they no longer count.
    store.shift_audit_for_tests(review::START_KIND, -31 * minute);

    // Past its time limit (shortened here) the review is cancelled: its request to the
    // provider ends and the agent process exits, well before the provider would answer.
    // Cold Python startup is part of the reviewer budget. Leave enough time
    // to actually open the stalled response even on a busy CI runner.
    core.set_review_wall_for_tests(std::time::Duration::from_secs(15));
    let hung_up = upstream.queue_stall(begun());
    let run_id = crate::util::new_id();
    // Readback and rendering run before the core starts the reviewer clock. Bound
    // the whole call separately and measure cancellation from the recorded start.
    let late = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        core.review_run(&project, version, &run_id),
    )
    .await
    .expect("review setup or cancellation stalled")
    .unwrap_err();
    let ended = crate::util::now_ms();
    assert!(
        late.to_string()
            .contains("took longer than 15 seconds and was stopped"),
        "{late:?}"
    );
    let starts = store
        .audit_times(review::START_KIND, ended - review::DAY_MS)
        .unwrap();
    assert_eq!(starts.len(), 1);
    let elapsed_ms = ended - starts[0];
    assert!(
        (15_000..60_000).contains(&elapsed_ms),
        "the 15-second reviewer timeout returned after {elapsed_ms} ms"
    );
    assert_eq!(
        upstream.seen().len(),
        1,
        "reviewer timed out before sending"
    );
    stopped(&hung_up, &jobs, &run_id).await;
    core.set_review_wall_for_tests(std::time::Duration::from_secs(600));

    // The person leaves the project (the window's run_cancel, then the core's own call).
    for close in ["run_cancel", "project_closed"] {
        let hung_up = upstream.queue_stall(begun());
        let run_id = crate::util::new_id();
        let seen = upstream.seen().len();
        let review = {
            let (core, project, run_id) = (core.clone(), project.clone(), run_id.clone());
            tokio::spawn(async move { core.review_run(&project, version, &run_id).await })
        };
        assert!(
            within(120, || upstream.seen().len() > seen).await,
            "{close}: nothing sent"
        );
        if close == "run_cancel" {
            assert!(core.run_cancel(&run_id).await);
        } else {
            core.project_closed(&project);
        }
        let answer = review.await.unwrap().unwrap_err();
        assert!(
            answer.to_string().contains("was stopped"),
            "{close}: {answer:?}"
        );
        stopped(&hung_up, &jobs, &run_id).await;
        assert!(!core.run_cancel(&run_id).await, "{close}: still listed");
    }

    // The window closes: its call is dropped half-way, and that stops the review too.
    let hung_up = upstream.queue_stall(begun());
    let run_id = crate::util::new_id();
    let seen = upstream.seen().len();
    {
        let review = core.review_run(&project, version, &run_id);
        tokio::pin!(review);
        let sent = async {
            while upstream.seen().len() == seen {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            _ = &mut review => panic!("the review ended by itself"),
            () = sent => {}
        }
    }
    stopped(&hung_up, &jobs, &run_id).await;
    assert!(!core.run_cancel(&run_id).await);

    // Four started, each counted, none kept as a review.
    let now = crate::util::now_ms();
    let started = store
        .audit_times(review::START_KIND, now - review::DAY_MS)
        .unwrap();
    assert_eq!(started.len(), 4);
    assert!(review::stored(store, &project, version).unwrap().is_none());
}

/// The request for Gemini 4 Neon goes to Google alone, with the thinking level and the room
/// the core gives it; a blocked answer is told as the model's refusal.
#[tokio::test]
async fn gemini_4_neon_reviews_with_its_own_limits_and_its_refusal_is_said_plainly() {
    let test = "gemini_4_neon_reviews_with_its_own_limits_and_its_refusal_is_said_plainly";
    let Some(runtime) = sandboxed_python(test).await else {
        return;
    };
    const REVIEWER_KEY: &str = "sk-reviewer-key-for-tests";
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
    let store: Arc<dyn SecretStore> = Arc::clone(&secrets) as Arc<dyn SecretStore>;
    let core = Core::open_with_upstream_for_tests(config, store, &upstream.origin)
        .await
        .unwrap();
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(true);
    settings.review.provider = Some(ProviderSettings {
        kind: ProviderKind::Google,
        model: review::NEON.into(),
    });
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("phone case").await.unwrap().id;
    core.model_build(&project, None, CASE, BTreeMap::new(), "")
        .await
        .unwrap();

    secrets
        .set(
            &provider_key_name(ProviderKind::Google),
            Secret::new(REVIEWER_KEY),
        )
        .unwrap();
    let event = json!({
        "candidates": [{"index": 0, "content": {"role": "model", "parts": []},
                        "finishReason": "SAFETY"}],
        "modelVersion": review::NEON, "responseId": "r1",
        "usageMetadata": {"promptTokenCount": 7900, "candidatesTokenCount": 0,
                          "totalTokenCount": 7900}});
    upstream.queue(Reply {
        status: 200,
        content_type: "text/event-stream",
        chunks: vec![format!("data: {event}\n\n").into_bytes()],
    });
    let shown = core
        .review_run(&project, 1, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(shown.outcome, "refused", "{shown:?}");
    assert_eq!(
        shown.lines,
        [
            "Reviewer's doubts (gemini-4-neon):",
            "The model declined to review this version."
        ]
    );
    let seen = upstream.seen();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0]
            .path
            .starts_with("/v1beta/models/gemini-4-neon:streamGenerateContent"),
        "{}",
        seen[0].path
    );
    assert_eq!(seen[0].headers["x-goog-api-key"], REVIEWER_KEY);
    let body = String::from_utf8(seen[0].body.clone()).unwrap();
    assert!(!body.contains(KEY) && !body.contains(REVIEWER_KEY));
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["generationConfig"]["maxOutputTokens"], 16_000);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"],
        json!({"thinking_level": "MEDIUM"})
    );
    assert!(body.get("tools").is_none());
}

/// A reviewer with a provider of its own: without its key nothing is drawn or sent; with it the
/// one request goes to that provider on its own key, and the designer's is not used.
#[tokio::test]
async fn a_reviewer_of_another_provider_uses_that_provider_and_its_key_alone() {
    let test = "a_reviewer_of_another_provider_uses_that_provider_and_its_key_alone";
    let Some(runtime) = sandboxed_python(test).await else {
        return;
    };
    const REVIEWER_KEY: &str = "sk-reviewer-key-for-tests";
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
    let store: Arc<dyn SecretStore> = Arc::clone(&secrets) as Arc<dyn SecretStore>;
    let core = Core::open_with_upstream_for_tests(config, store, &upstream.origin)
        .await
        .unwrap();
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(true);
    settings.review.provider = Some(ProviderSettings {
        kind: ProviderKind::Openai,
        model: "gpt-reviewer".into(),
    });
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("phone case").await.unwrap().id;
    core.model_build(&project, None, CASE, BTreeMap::new(), "")
        .await
        .unwrap();

    let refused = core
        .review_run(&project, 1, &crate::util::new_id())
        .await
        .unwrap_err();
    assert!(
        matches!(refused, CoreError::NotConfigured(_)),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "there is no key for OpenAI, the reviewer's AI provider: add it in the settings first"
    );
    assert!(upstream.seen().is_empty());
    let begun = core
        .store_for_tests()
        .audit_times(review::START_KIND, 0)
        .unwrap();
    assert!(begun.is_empty(), "a refused review does not count");

    secrets
        .set(
            &provider_key_name(ProviderKind::Openai),
            Secret::new(REVIEWER_KEY),
        )
        .unwrap();
    upstream.queue(Reply {
        status: 400,
        content_type: "application/json",
        chunks: vec![br#"{"error": {"message": "no", "type": "invalid_request_error"}}"#.to_vec()],
    });
    let shown = core
        .review_run(&project, 1, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(shown.outcome, "provider_error");
    assert_eq!(shown.model, "gpt-reviewer");
    let seen = upstream.seen();
    assert!(!seen.is_empty());
    for request in &seen {
        assert_eq!(
            request.headers.get("authorization").map(String::as_str),
            Some(format!("Bearer {REVIEWER_KEY}").as_str())
        );
        assert!(request.headers.values().all(|value| !value.contains(KEY)));
        assert!(!request.headers.contains_key("x-api-key"));
    }
}

/// Explicit local review crosses the same agent and gateway boundary. A model
/// that declines images cannot cause a request to the configured cloud designer.
#[tokio::test]
async fn local_review_needs_no_key_and_never_falls_back_to_the_designer() {
    let Some(runtime) = sandboxed_python("local_vision_review").await else {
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
        ..CoreConfig::default()
    };
    let core = Core::open_with_upstream_for_tests(config, secrets, &upstream.origin)
        .await
        .unwrap();
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "cloud".into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(true);
    settings.review.provider = Some(ProviderSettings {
        kind: ProviderKind::Ollama,
        model: "vision".into(),
    });
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("design").await.unwrap().id;
    core.model_build(&project, None, CASE, BTreeMap::new(), "")
        .await
        .unwrap();
    upstream.queue(Reply {
        status: 400,
        content_type: "application/json",
        chunks: vec![
            br#"{"error": {"message": "private detail", "type": "invalid_request_error"}}"#
                .to_vec(),
        ],
    });
    let failed = core
        .review_run(&project, 1, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(failed.outcome, "provider_error");
    let msg = failed.lines.join(" ");
    assert!(
        msg.contains("accepts images")
            && !msg.contains("billing")
            && !msg.contains("private detail"),
        "{msg}"
    );
    assert_eq!(upstream.seen().len(), 1);

    let verdict = json!({"verdict":"nothing_more","findings":[]}).to_string();
    let packet = json!({"id":"r1","model":"vision","object":"chat.completion.chunk","created":1,
        "choices":[{"index":0,"delta":{"role":"assistant","content":verdict},"finish_reason":"stop"}]});
    upstream.queue(Reply {
        status: 200,
        content_type: "text/event-stream",
        chunks: vec![format!("data: {packet}\n\ndata: [DONE]\n\n").into_bytes()],
    });
    let shown = core
        .review_run(&project, 1, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(shown.outcome, "ok");
    assert_eq!(shown.model, "vision");
    let seen = upstream.seen();
    assert_eq!(seen.len(), 2);
    for request in &seen {
        assert_eq!(request.path, "/v1/chat/completions");
        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("x-api-key"));
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["model"], "vision");
        assert_eq!(body["max_tokens"], review::REVIEW_MAX_TOKENS);
        assert!(body.get("tools").is_none());
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["content"], REVIEW_PROMPT);
        let user = messages[1]["content"].as_array().unwrap();
        assert!(user.iter().filter(|x| x["type"] == "image_url").count() >= 5);
    }
}
