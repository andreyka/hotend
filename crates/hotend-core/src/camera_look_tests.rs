//! The camera's AI check end to end: the real engine draws the stills again, the real agent
//! process (`python -I -m hotend_agent`) makes each look's one request through the real egress,
//! and a stand-in provider on loopback answers it with a scripted Anthropic answer. No test
//! reaches a provider or a camera.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use serde_json::{Value, json};

use crate::agent::{AgentCommand, AgentLimits};
use crate::camera_check::CAMERA_CHECK_PROMPT;
use crate::camera_stills::{Moment, StillRequest};
use crate::core::{Core, CoreConfig};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Reply, spawn_upstream};
use crate::printing::{CoreEvent, PrintEvent, PrintJobDetail};
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::store::{NewVersion, SliceRecord, VersionStatus};
use crate::testutil::sandboxed_python;

/// One streamed Anthropic answer of `text` that ends with `stop_reason`.
fn answer(text: &str, stop_reason: &str) -> Reply {
    let events = [
        json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
            "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 1900, "output_tokens": 1}}}),
        json!({"type": "content_block_start", "index": 0,
               "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0,
               "delta": {"type": "text_delta", "text": text}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "usage": {"output_tokens": 40},
               "delta": {"stop_reason": stop_reason, "stop_sequence": null}}),
        json!({"type": "message_stop"}),
    ];
    Reply {
        status: 200,
        content_type: "text/event-stream",
        chunks: events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
                .into_bytes()
            })
            .collect(),
    }
}

/// A print job of a version of a new project, handed off.
fn handed_off_job(core: &Core) -> String {
    let store = core.store_for_tests();
    let data = crate::paths::DataDir::resolve(Some(core.data_dir())).unwrap();
    let project = store.create_project("Box").unwrap();
    let staged = data.jobs_dir().join("staged-1");
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::write(staged.join("model.py"), "x").unwrap();
    store
        .create_version(
            &data,
            &project.id,
            &project.id,
            &staged,
            NewVersion {
                parent: None,
                origin: "write_model_code".into(),
                note: "v".into(),
                status: VersionStatus::Ok,
                code_sha256: "00".into(),
                params: std::collections::BTreeMap::new(),
            },
        )
        .unwrap();
    let record = SliceRecord {
        project_id: project.id.clone(),
        version: 1,
        profile_hash: "abc".into(),
        profile: "0.20mm".into(),
        summary: json!({"time_s": 60}),
        job: json!({"plate": 1}),
        created_at_ms: 1,
    };
    store.put_slice(&record).unwrap();
    let job = store.create_pending_print(&record, "ff", "note").unwrap();
    let detail = PrintJobDetail {
        path: Some("/mnt/d/Models/Hotend/Box-v1.gcode.3mf".into()),
        ..PrintJobDetail::default()
    };
    store
        .update_print_job(
            &job.id,
            &["pending"],
            "handed_off",
            Some("bambu_connect"),
            &json!(detail),
        )
        .unwrap();
    job.id
}

fn request(job_id: &str, moment: Moment, layer: u32) -> StillRequest {
    StillRequest {
        job_id: job_id.to_owned(),
        moment,
        layer: Some(layer),
        total_layers: Some(100),
    }
}

/// The request body of the `n`th request the stand-in provider saw.
fn body(seen: &[crate::egress::tests::Seen], n: usize) -> Value {
    serde_json::from_slice(&seen[n].body).unwrap()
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

/// The texts and the number of pictures of a request's one message.
fn content(body: &Value) -> (Vec<String>, usize) {
    let blocks = body["messages"][0]["content"].as_array().unwrap();
    let texts = blocks
        .iter()
        .filter_map(|b| b["text"].as_str().map(str::to_owned))
        .collect();
    let images = blocks.iter().filter(|b| b["type"] == "image").count();
    (texts, images)
}

/// The looks told to the window so far.
fn looks_told(events: &mut tokio::sync::broadcast::Receiver<CoreEvent>) -> Vec<String> {
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Print {
            event: PrintEvent::CameraLook { look, .. },
            ..
        } = event
        {
            told.push(look.reading.map(|r| r.kind).unwrap_or_default());
        }
    }
    told
}

#[tokio::test]
async fn looks_go_to_the_chosen_model_when_due_and_are_kept_with_their_stills() {
    let Some(runtime) =
        sandboxed_python("looks_go_to_the_chosen_model_when_due_and_are_kept_with_their_stills")
            .await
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
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    settings.camera.enabled = true;
    assert!(
        !settings.camera.ai_check,
        "local view alone does not share stills"
    );
    settings.camera.ai_check = true;
    assert_eq!(settings.camera.ai_checks_per_print, 5);
    core.settings_set(settings.clone()).await.unwrap();
    let job = handed_off_job(&core);
    let mut events = core.events();
    // Each still a picture of its own, so that each has its own hash.
    let mut width = 160;
    let mut picture = move || {
        width += 1;
        crate::redraw::tests::png(width, 90)
    };

    // The first layer: one look, with the fixed instructions, effort low, at most 1,000
    // tokens, no tool, the moment's text and one picture. Worth a look: kept and told.
    let first = request(&job, Moment::FirstLayer, 2);
    let sha = core.camera_keep_for_tests(&first, picture()).await;
    let reading = json!({"reading": "worth_a_look", "kind": "warping",
                         "sentence": "A corner\nmay be lifting."});
    upstream.queue(answer(&reading.to_string(), "end_turn"));
    core.camera_look_for_tests(&first, &sha).await;
    let seen = upstream.seen();
    assert_eq!(seen.len(), 1);
    let sent = body(&seen, 0);
    assert_eq!(system_text(&sent), CAMERA_CHECK_PROMPT);
    assert_eq!(sent["max_tokens"], json!(1000));
    assert_eq!(sent["output_config"]["effort"], json!("low"));
    assert!(sent.get("tools").is_none() && sent.get("tool_choice").is_none());
    let (texts, images) = content(&sent);
    assert_eq!(images, 1);
    assert!(
        texts[0].starts_with("Picture 1 \"now\": the printer's camera just after the first layer"),
        "{texts:?}"
    );
    assert_eq!(looks_told(&mut events), ["warping"]);
    let shown = core.print_camera_pictures(&job).await.unwrap();
    let look = shown.stills[0].look.clone().expect("the look is kept");
    assert_eq!(look.outcome, "ok");
    assert_eq!(look.reading.unwrap().sentence, "A corner may be lifting.");

    // A still that is not due (a tenth of the layers, one look of five done) sends nothing.
    let early = request(&job, Moment::Interval, 10);
    let sha = core.camera_keep_for_tests(&early, picture()).await;
    core.camera_look_for_tests(&early, &sha).await;
    assert_eq!(upstream.seen().len(), 1);

    // The AI check switched off: a due still sends nothing.
    settings.camera.ai_check = false;
    core.settings_set(settings.clone()).await.unwrap();
    let half = request(&job, Moment::Interval, 50);
    let sha = core.camera_keep_for_tests(&half, picture()).await;
    core.camera_look_for_tests(&half, &sha).await;
    assert_eq!(upstream.seen().len(), 1);
    settings.camera.ai_check = true;
    core.settings_set(settings.clone()).await.unwrap();

    // An unreadable answer is recorded, counted and not told.
    let later = request(&job, Moment::Interval, 60);
    let sha = core.camera_keep_for_tests(&later, picture()).await;
    upstream.queue(answer("Looks fine to me.", "end_turn"));
    core.camera_look_for_tests(&later, &sha).await;
    assert_eq!(upstream.seen().len(), 2);
    assert!(looks_told(&mut events).is_empty());

    // The end: the still and an overview of the earlier four, in one request. Fine is kept
    // and not told.
    let end = request(&job, Moment::End, 100);
    let sha = core.camera_keep_for_tests(&end, picture()).await;
    let fine = json!({"reading": "fine", "kind": "nothing_wrong", "sentence": "Even layers."});
    upstream.queue(answer(&fine.to_string(), "end_turn"));
    core.camera_look_for_tests(&end, &sha).await;
    let seen = upstream.seen();
    assert_eq!(seen.len(), 3);
    let (texts, images) = content(&body(&seen, 2));
    assert_eq!(images, 2);
    assert!(texts[0].contains("4 earlier pictures"), "{texts:?}");
    assert!(looks_told(&mut events).is_empty());
    let shown = core.print_camera_pictures(&job).await.unwrap();
    let outcomes: Vec<Option<String>> = shown
        .stills
        .iter()
        .map(|still| still.look.as_ref().map(|look| look.outcome.clone()))
        .collect();
    assert_eq!(
        outcomes,
        [
            Some("ok".to_owned()),
            None,
            None,
            Some("unreadable".to_owned()),
            Some("ok".to_owned())
        ]
    );
    assert_eq!(shown.stills[4].look.as_ref().unwrap().overview_stills, 4);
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

/// The start of a streamed answer that never ends.
fn begun() -> Vec<Vec<u8>> {
    let start = json!({"type": "message_start", "message": {
        "id": "msg_2", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 1900, "output_tokens": 1}}});
    vec![format!("event: message_start\ndata: {start}\n\n").into_bytes()]
}

#[tokio::test]
async fn a_still_is_kept_while_a_slow_look_is_out_and_the_looks_go_one_at_a_time_in_order() {
    let Some(runtime) = sandboxed_python(
        "a_still_is_kept_while_a_slow_look_is_out_and_the_looks_go_one_at_a_time_in_order",
    )
    .await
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
    // The look's deadline starts before the sandboxed Python agent boots. Keep
    // the stalled response open through both the first send and the second
    // still's redraw, even if those operations use their full test budgets.
    const FIRST_SEND_SECS: u64 = 30;
    const KEEP_SECS: u64 = 6;
    core.set_review_wall_for_tests(std::time::Duration::from_secs(
        FIRST_SEND_SECS + KEEP_SECS + 1,
    ));
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "claude-fable-5-2".into(),
        }),
        ..Settings::default()
    };
    settings.camera.enabled = true;
    settings.camera.ai_check = true;
    core.settings_set(settings).await.unwrap();
    let job = handed_off_job(&core);

    // The first look's answer is late: it never ends, and the look is stopped at its limit,
    // then tried once more. The second still's look waits its turn.
    let first = request(&job, Moment::FirstLayer, 2);
    let first_sha = core
        .camera_keep_for_tests(&first, crate::redraw::tests::png(170, 90))
        .await;
    let hung_up = upstream.queue_stall(begun());
    let retried =
        json!({"reading": "fine", "kind": "nothing_wrong", "sentence": "First layer even."});
    upstream.queue(answer(&retried.to_string(), "end_turn"));
    let second_reading =
        json!({"reading": "problem", "kind": "not_sticking", "sentence": "The part moved."});
    upstream.queue(answer(&second_reading.to_string(), "end_turn"));
    let handed = std::time::Instant::now();
    core.camera_after_kept_for_tests(&first, &first_sha);
    assert!(
        handed.elapsed() < std::time::Duration::from_secs(1),
        "handing over waits for nothing"
    );
    assert!(
        within(FIRST_SEND_SECS, || upstream.seen().len() == 1).await,
        "the first look is out"
    );

    // While it is out a second still is kept and handed over at once; its look is not sent yet.
    let second = request(&job, Moment::Interval, 50);
    let kept = std::time::Instant::now();
    let second_sha = core
        .camera_keep_for_tests(&second, crate::redraw::tests::png(171, 90))
        .await;
    core.camera_after_kept_for_tests(&second, &second_sha);
    assert!(
        !hung_up.load(std::sync::atomic::Ordering::SeqCst),
        "the first look was still out while the second still was kept"
    );
    assert!(kept.elapsed() < std::time::Duration::from_secs(KEEP_SECS));
    assert_eq!(upstream.seen().len(), 1, "one look at a time");

    // Then the first look ends (stopped, tried again) and the second one goes, in order.
    assert!(
        within(60, || {
            hung_up.load(std::sync::atomic::Ordering::SeqCst) && upstream.seen().len() == 3
        })
        .await,
        "expected the stalled response to close and three requests, saw {}",
        upstream.seen().len()
    );
    let seen = upstream.seen();
    let first_sent = content(&body(&seen, 0));
    assert_eq!(
        first_sent,
        content(&body(&seen, 1)),
        "retry the first still"
    );
    assert_ne!(first_sent, content(&body(&seen, 2)), "then send the second");
    let done = || async {
        let shown = core.print_camera_pictures(&job).await.unwrap();
        shown.stills.iter().filter(|s| s.look.is_some()).count() == 2
    };
    let mut both = false;
    for _ in 0..100 {
        if done().await {
            both = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(both, "both looks are kept");
    let shown = core.print_camera_pictures(&job).await.unwrap();
    let kinds: Vec<String> = shown
        .stills
        .iter()
        .map(|s| {
            s.look
                .as_ref()
                .unwrap()
                .reading
                .as_ref()
                .unwrap()
                .kind
                .clone()
        })
        .collect();
    assert_eq!(kinds, ["nothing_wrong", "not_sticking"]);
}
