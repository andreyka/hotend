//! A message's pictures through the whole core, with a scripted agent: they go only with the
//! person's agreement; the core's record is written before the run can make a request, and
//! if it cannot be written nothing is sent; the egress lets the run send only what the core
//! put into it; earlier pictures are carried only as the record backs their markers; and the
//! conversation is stored with markers, never with a kept picture. No test reaches a
//! provider; every picture is invented bytes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

use crate::agent::{AgentLimits, RunEvent};
use crate::attachments::{self, AttachmentEntry, Detail};
use crate::chat_pictures::{Chosen, marker};
use crate::core::{Core, CoreConfig, CoreError, MessageRun};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Upstream, spawn_upstream};
use crate::paths::DataDir;
use crate::redraw::{Drawn, Redrawn};
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::testutil::{fake_agent, sandboxed_python};
use crate::util::sha256_hex;

const MODEL: &str = "claude-opus-5-5";
/// A chat of the project that the store does not hold: its folder is enough to keep a
/// picture with it.
const ELSEWHERE: &str = "00000000-0000-4000-8000-0000000000c2";

struct Fixture {
    core: Core,
    upstream: Upstream,
    data: DataDir,
    project: String,
    _tmp: tempfile::TempDir,
}

async fn fixture(test: &str) -> Option<Fixture> {
    let runtime = sandboxed_python(test).await?;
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
    core.settings_set(Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: MODEL.into(),
        }),
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("lid").await.unwrap().id;
    let data = DataDir::resolve(Some(core.data_dir())).unwrap();
    Some(Fixture {
        core,
        upstream,
        data,
        project,
        _tmp: tmp,
    })
}

fn jpeg_head(width: u16, height: u16, seed: u8) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    out.extend(b"JFIF");
    out.extend([0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    out.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
    out.extend(height.to_be_bytes());
    out.extend(width.to_be_bytes());
    out.extend([0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
    out.extend([0xFF, 0xDA, 0x00, 0x08, seed, 0, 0, 0, 0, 0, 0xFF, 0xD9]);
    out
}

fn drawn(bytes: Vec<u8>, width: u32, height: u32) -> Drawn {
    Drawn {
        sha256: sha256_hex(&bytes),
        bytes,
        width,
        height,
    }
}

impl Fixture {
    /// A picture kept with `chat`, as `chat_attachment_add` keeps one.
    fn keep(&self, chat: &str, seed: u8) -> AttachmentEntry {
        let mut preview = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        preview.push(seed);
        let redrawn = Redrawn {
            normal: drawn(jpeg_head(96, 72, seed), 96, 72),
            fine: drawn(jpeg_head(160, 120, seed), 160, 120),
            preview: drawn(preview, 32, 24),
            source_format: "png".to_owned(),
            animated: false,
            quality: 88,
            fine_quality: 88,
            fine_subsampling: "4:4:4".to_owned(),
        };
        attachments::keep(
            &self.data,
            &self.project,
            chat,
            redrawn,
            String::new(),
            format!("{seed}.jpg"),
        )
        .unwrap()
        .0
    }

    fn entry(&self, chat: &str, entry: &AttachmentEntry) -> AttachmentEntry {
        attachments::entry(&self.data, &self.project, chat, &entry.sha256)
            .unwrap()
            .unwrap()
    }

    async fn agree(&self) {
        self.core
            .attachment_consent(ProviderKind::Anthropic, true)
            .await
            .unwrap();
    }

    async fn start(
        &self,
        chat: &str,
        steps: Value,
        chosen: &[Chosen],
    ) -> Result<MessageRun, CoreError> {
        self.core
            .message_send_with(
                &self.project,
                Some(chat),
                &json!({"steps": steps}).to_string(),
                None,
                chosen,
            )
            .await
    }

    async fn finish(mut run: MessageRun) -> Vec<RunEvent> {
        let mut events = Vec::new();
        let all = async {
            while let Some(event) = run.next().await {
                events.push(event);
            }
        };
        tokio::time::timeout(Duration::from_secs(180), all)
            .await
            .expect("the run did not end");
        events
    }

    async fn run(&self, chat: &str, steps: Value, chosen: &[Chosen]) -> Vec<RunEvent> {
        Self::finish(self.start(chat, steps, chosen).await.unwrap()).await
    }

    fn history(&self, chat: &str) -> Vec<Value> {
        self.core
            .store_for_tests()
            .chat_history(&self.project, chat)
            .unwrap()
            .map(|(_, history)| history)
            .unwrap_or_default()
    }

    /// The parameters the last run's agent logged.
    fn logged(&self, chat: &str) -> Value {
        let history = self.history(chat);
        history.last().unwrap()["log"][0]["params"].clone()
    }

    fn transcript_lines(&self, chat: &str) -> usize {
        self.core
            .store_for_tests()
            .chat_transcript(&self.project, chat)
            .unwrap()
            .len()
    }
}

fn chosen(entry: &AttachmentEntry, detail: Detail) -> Vec<Chosen> {
    vec![Chosen {
        sha256: entry.sha256.clone(),
        detail,
    }]
}

/// A maker's message as the agent's library stores one: the text, then these items.
fn stored_message(items: Vec<Value>) -> Value {
    let mut content = vec![json!("the maker's text")];
    content.extend(items);
    json!({"kind": "request", "parts": [{"part_kind": "user-prompt", "content": content}]})
}

fn failed(events: &[RunEvent]) -> Option<String> {
    match events.last() {
        Some(RunEvent::Failed { code, .. }) => Some(code.clone()),
        _ => None,
    }
}

/// Without the person's agreement nothing goes; with it the picture goes with its marker,
/// the record is written before the call returns (so before any request), and the stored
/// conversation holds the marker in place of the bytes the agent handed back.
#[tokio::test]
async fn a_picture_goes_with_agreement_and_its_record_comes_first() {
    let Some(f) = fixture("a_picture_goes_with_agreement_and_its_record_comes_first").await else {
        return;
    };
    let chat = f.project.clone();
    let lid = f.keep(&chat, 1);
    let refused = f
        .start(&chat, json!([]), &chosen(&lid, Detail::Normal))
        .await;
    assert!(
        matches!(&refused, Err(CoreError::InvalidInput(m)) if m.starts_with("Pictures go to Anthropic only after")),
        "{:?}",
        refused.err()
    );
    assert!(f.entry(&chat, &lid).waiting);
    assert_eq!(f.transcript_lines(&chat), 0);

    f.agree().await;
    let form = jpeg_head(160, 120, 1);
    // The agent hands back the picture in its conversation, the way its library stores one.
    let steps = json!([{"params": ["user_message", "carry"]}, {"echo_attachment": 0}]);
    let run = f
        .start(&chat, steps, &chosen(&lid, Detail::Fine))
        .await
        .unwrap();
    // A model that takes fine detail: nothing to tell the person.
    assert!(run.notes.is_empty(), "{:?}", run.notes);
    // Recorded before the call returned: before the run could make any request.
    let recorded = f.entry(&chat, &lid);
    assert!(!recorded.waiting);
    assert_eq!(recorded.sent.len(), 1);
    assert_eq!(recorded.sent[0].form_sha256, lid.fine_sha256);
    let events = Fixture::finish(run).await;
    assert_eq!(failed(&events), None, "{events:?}");
    let logged = f.logged(&chat);
    let sent = &logged["user_message"]["attachments"][0];
    assert_eq!(sent["marker"], json!(marker(&lid, Detail::Fine)));
    assert_eq!(sent["sha256"], json!(lid.fine_sha256));
    assert_eq!(
        sent["jpeg_b64"],
        json!(format!("sha256:{}", lid.fine_sha256))
    );
    assert!(logged["carry"].is_null());
    // Stored with the marker, never the bytes.
    let stored = json!(f.history(&chat)).to_string();
    assert!(!stored.contains(&BASE64.encode(&form)));
    assert!(stored.contains(&serde_json::to_string(&marker(&lid, Detail::Fine)).unwrap()));
}

/// If the record cannot be written, nothing is sent and the picture still waits; a run that
/// then fails before any request leaves its pictures recorded as sent.
#[tokio::test]
async fn no_picture_goes_without_its_record() {
    let Some(f) = fixture("no_picture_goes_without_its_record").await else {
        return;
    };
    let chat = f.project.clone();
    f.agree().await;
    let lid = f.keep(&chat, 1);
    let dir = f
        .core
        .data_dir()
        .join("attachments")
        .join(&f.project)
        .join(&chat);
    let set_mode = |mode: u32| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o555);
    let refused = f
        .start(&chat, json!([]), &chosen(&lid, Detail::Normal))
        .await;
    set_mode(0o755);
    assert!(refused.is_err());
    assert!(f.entry(&chat, &lid).waiting);
    assert!(f.entry(&chat, &lid).sent.is_empty());
    assert_eq!(f.transcript_lines(&chat), 0);
    assert!(f.upstream.seen().is_empty());

    let events = f
        .run(&chat, json!([{"exit": 3}]), &chosen(&lid, Detail::Normal))
        .await;
    assert!(failed(&events).is_some(), "{events:?}");
    let entry = f.entry(&chat, &lid);
    assert!(!entry.waiting);
    assert_eq!(entry.sent.len(), 1);
    assert!(f.upstream.seen().is_empty());
}

/// The run may send the picture the core put into it and no other picture of the project.
#[tokio::test]
async fn the_run_sends_only_the_pictures_it_was_given() {
    let Some(f) = fixture("the_run_sends_only_the_pictures_it_was_given").await else {
        return;
    };
    let chat = f.project.clone();
    f.agree().await;
    let lid = f.keep(&chat, 1);
    let other = f.keep(&chat, 2);
    let request = |bytes: &[u8]| {
        json!({"llm": {"path": "/v1/messages", "body": {"model": MODEL, "max_tokens": 10,
            "messages": [{"role": "user", "content": [{"type": "image", "source": {
                "type": "base64", "media_type": "image/jpeg",
                "data": BASE64.encode(bytes)}}]}]}}})
    };
    let steps = json!([
        request(&jpeg_head(96, 72, 2)),
        request(&jpeg_head(96, 72, 1))
    ]);
    let events = f.run(&chat, steps, &chosen(&lid, Detail::Normal)).await;
    // Only the granted one reached the provider.
    let seen = f.upstream.seen();
    assert_eq!(seen.len(), 1, "{events:?}");
    // The script itself held both pictures as text, so the conversation is not kept.
    assert_eq!(failed(&events).as_deref(), Some("picture_not_kept"));
    assert!(f.entry(&chat, &other).waiting);
}

/// Markers the agent made up are not the core's record: a waiting picture and another
/// chat's picture are carried nowhere. A marker the record backs is carried; a kept picture
/// the run was not given, handed back by the agent, keeps the conversation from being stored.
#[tokio::test]
async fn only_what_the_core_sent_is_carried_or_stored() {
    let Some(f) = fixture("only_what_the_core_sent_is_carried_or_stored").await else {
        return;
    };
    let chat = f.project.clone();
    f.agree().await;
    let sent = f.keep(&chat, 1);
    let events = f
        .run(
            &chat,
            json!([{"keep": stored_message(vec![json!(marker(&sent, Detail::Normal))])}]),
            &chosen(&sent, Detail::Normal),
        )
        .await;
    assert_eq!(failed(&events), None, "{events:?}");
    let waiting = f.keep(&chat, 2);
    let elsewhere = f.keep(ELSEWHERE, 3);
    let made_up = vec![
        json!(marker(&waiting, Detail::Normal)),
        json!(marker(&elsewhere, Detail::Normal)),
    ];
    f.run(&chat, json!([{"keep": stored_message(made_up)}]), &[])
        .await;
    f.run(&chat, json!([{"params": ["carry"]}]), &[]).await;
    let carry = f.logged(&chat)["carry"].clone();
    let carried: Vec<&Value> = carry.as_array().unwrap().iter().collect();
    assert_eq!(carried.len(), 1, "{carry}");
    assert_eq!(carried[0]["marker"], json!(marker(&sent, Detail::Normal)));
    assert_eq!(
        carried[0]["jpeg_b64"],
        json!(format!("sha256:{}", sent.sha256))
    );

    // The agent hands back a kept picture it was not given (here in its script, which the
    // conversation holds as text, and as a picture item): not stored.
    let before = f.history(&chat);
    let events = f
        .run(
            &chat,
            json!([{"keep": stored_message(vec![json!({"data": BASE64.encode(jpeg_head(96, 72, 2)),
            "media_type": "image/jpeg", "identifier": "x", "kind": "binary"})])}]),
            &[],
        )
        .await;
    assert_eq!(failed(&events).as_deref(), Some("picture_not_kept"));
    assert_eq!(f.history(&chat), before);
}

/// The agent process sees no kept picture: not the attachments folder, not a chat's folder,
/// not a kept form, not a preview. Its pictures are only the ones the core hands it.
#[tokio::test]
async fn the_agent_process_cannot_read_the_kept_pictures() {
    let Some(f) = fixture("the_agent_process_cannot_read_the_kept_pictures").await else {
        return;
    };
    let chat = f.project.clone();
    let lid = f.keep(&chat, 1);
    let root = f.core.data_dir().join("attachments");
    let folder = root.join(&f.project).join(&chat);
    let paths: Vec<String> = [
        root.clone(),
        folder.clone(),
        folder.join(format!("{}.jpg", lid.sha256)),
        folder.join(format!("{}.preview.png", lid.sha256)),
        folder.join("index.json"),
    ]
    .iter()
    .map(|path| {
        assert!(path.exists(), "{}", path.display());
        path.display().to_string()
    })
    .collect();
    let events = f.run(&chat, json!([{"try_read": paths}]), &[]).await;
    assert_eq!(failed(&events), None, "{events:?}");
    let history = f.history(&chat);
    let tried = &history.last().unwrap()["log"][0]["tried"];
    for path in &paths {
        assert_eq!(tried[path], "DENIED", "{path}: {tried}");
    }
}
