//! Chats through the whole core, with a scripted agent: a new chat opens with a note on its
//! start version and keeps its own conversation, line and marks; a run holds its chat from
//! start to end; while a run goes, nothing may make another chat the active one; a version
//! off a chat's line is refused. No test reaches a provider.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::AgentLimits;
use crate::api::ApiError;
use crate::core::{Core, CoreConfig, CoreError, MessageRun};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Upstream, spawn_upstream};
use crate::gateway::RunSession;
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::store::{CHAT_ARCHIVED, StoreError};
use crate::testutil::{fake_agent, sandboxed_python};

/// A script with a use contract: its use line is what a chat started from it is told, and
/// the assistant's own scripts must have one.
const CASE: &str = include_str!("../../../python/hotend_fit/recipes/device_case.py");
const BOX: &str =
    "from build123d import *\nPARAMS = {}\n\ndef build(p, ctx):\n    return Box(20, 20, 10)\n";
const OPENING: &str = "[Hotend note: this chat starts from version 1 of the project.";
const BUSY: &str = "Another chat in this project is working. Wait until it finishes or stop it.";

struct Fixture {
    core: Core,
    _upstream: Upstream,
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
            model: "test-model".into(),
        }),
        plate_type: Some("textured-pei".into()),
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("phone case").await.unwrap().id;
    Some(Fixture {
        core,
        _upstream: upstream,
        project,
        _tmp: tmp,
    })
}

impl Fixture {
    async fn start(&self, chat: &str, steps: Value) -> MessageRun {
        self.core
            .message_send(
                &self.project,
                Some(chat),
                &json!({"steps": steps}).to_string(),
            )
            .await
            .unwrap()
    }

    async fn run(&self, chat: &str, steps: Value) {
        let mut run = self.start(chat, steps).await;
        let all = async { while run.next().await.is_some() {} };
        tokio::time::timeout(Duration::from_secs(180), all)
            .await
            .expect("the run did not end");
    }

    /// The stored history of a chat.
    fn history(&self, chat: &str) -> Vec<Value> {
        self.core
            .store_for_tests()
            .chat_history(&self.project, chat)
            .unwrap()
            .map(|(_, history)| history)
            .unwrap_or_default()
    }

    async fn build(&self, chat: Option<&str>, code: &str) -> u32 {
        self.core
            .model_build(&self.project, chat, code, BTreeMap::new(), "")
            .await
            .unwrap()
            .version
            .expect("the script built")
            .number
    }
}

/// The user messages of a stored history, oldest first.
fn asked(history: &[Value]) -> Vec<String> {
    history
        .iter()
        .filter(|turn| turn["role"] == "user" && turn["content"].is_string())
        .map(|turn| turn["content"].as_str().unwrap().to_owned())
        .collect()
}

fn is_chat_busy<T: std::fmt::Debug>(result: Result<T, CoreError>) {
    let error = result.unwrap_err();
    assert!(matches!(error, CoreError::ChatBusy), "{error:?}");
    let api = ApiError::from(&error);
    assert!(
        matches!(
            &api,
            ApiError::ChatBusy { message, next_step }
                if message == BUSY
                    && next_step == "Wait for the other chat's message to finish, or stop it."
        ),
        "{api:?}"
    );
}

/// A new chat from version 1: its first message opens with the note on version 1 and its use,
/// the first chat's history is untouched, the version it makes is its own, each chat shows
/// its own conversation and line, the brief is given to the new chat although the first one
/// has seen it, and the chat is named after its first message.
#[tokio::test]
async fn a_new_chat_opens_with_a_note_and_keeps_its_own_conversation() {
    let Some(f) = fixture("a_new_chat_opens_with_a_note_and_keeps_its_own_conversation").await
    else {
        return;
    };
    let main = f.project.clone();
    assert_eq!(f.build(None, CASE).await, 1);
    let log = json!([{"params": ["brief"]}]);
    f.run(&main, log.clone()).await;
    f.run(&main, log.clone()).await;
    let main_history = f.history(&main);
    assert!(main_history.last().unwrap()["log"][0]["params"]["brief"].is_null());

    let side = f.core.chat_create(&f.project, 1, None).await.unwrap();
    assert_eq!(side.name, "From version 1");
    let write = json!([{"params": ["brief"]},
        {"tool": "write_model_code", "args": {"code": CASE, "note": "side"}}]);
    f.run(&side.id, write).await;

    // The first message of the side chat: the note in front of the maker's script.
    let side_history = f.history(&side.id);
    let first = &asked(&side_history)[0];
    assert!(first.starts_with(OPENING), "{first}");
    assert!(
        first.contains(" Its use, as stored with that version: \"For: "),
        "{first}"
    );
    let note = &first[..first.find("]\n\n").unwrap() + 1];
    assert!(
        note.ends_with(
            " The earlier conversation is not part of this chat; read the version with your \
             tools.]"
        ),
        "{note}"
    );
    assert!(!note.contains('\n'));
    assert!(!side_history.last().unwrap()["log"][0]["params"]["brief"].is_null());
    // The first chat's history is as it was.
    assert_eq!(f.history(&main), main_history);

    // The version the side chat made is its own, on its own line.
    let store = f.core.store_for_tests();
    assert_eq!(store.version_chat(&f.project, 2).unwrap(), side.id);
    assert_eq!(store.version(&f.project, 2).unwrap().parent, Some(1));
    let shown = f
        .core
        .project_get(&f.project, Some(&side.id))
        .await
        .unwrap();
    assert_eq!(shown.chat.id, side.id);
    assert_eq!(shown.chat.current_version, Some(2));
    assert_eq!(shown.line, [1, 2]);
    assert_eq!(shown.chats.len(), 2);
    let main_shown = f.core.project_get(&f.project, Some(&main)).await.unwrap();
    assert_eq!(main_shown.line, [1]);
    assert_eq!(main_shown.chat.current_version, Some(1));
    assert!(
        main_shown
            .transcript
            .iter()
            .all(|line| !line.text.contains("write_model_code"))
    );
    assert!(
        shown
            .transcript
            .iter()
            .any(|line| line.text.contains("write_model_code"))
    );
    // Showing a chat does not make it the active one.
    assert_eq!(store.active_chat(&f.project).unwrap().id, side.id);
    // Named after its first message, once.
    let named = store.chat(&f.project, &side.id).unwrap();
    assert!(named.name.starts_with("{\"steps\""), "{}", named.name);
    assert!(!named.auto_name);

    // The second message of the side chat has no opening note.
    f.run(&side.id, json!([{"say": "again"}])).await;
    let again = asked(&f.history(&side.id));
    assert!(
        !again.last().unwrap().starts_with("[Hotend note:"),
        "{again:?}"
    );
}

/// While a run goes in one chat, nothing may make another chat the active one: a new chat, a
/// change of chat, archiving the active chat, a message, an edit, a revert or a restore in
/// another chat. Showing, renaming, archiving another chat and edits in the running chat stay
/// free.
#[tokio::test]
async fn a_run_in_one_chat_makes_the_others_busy() {
    let Some(f) = fixture("a_run_in_one_chat_makes_the_others_busy").await else {
        return;
    };
    let main = f.project.clone();
    f.build(None, BOX).await;
    f.core
        .snapshot_create(&f.project, "first", Some(1), "")
        .await
        .unwrap();
    let side = f.core.chat_create(&f.project, 1, None).await.unwrap();
    let spare = f.core.chat_create(&f.project, 1, None).await.unwrap();
    f.core
        .chat_archive(&f.project, &spare.id, true)
        .await
        .unwrap();
    f.core.chat_use(&f.project, &side.id).await.unwrap();
    let mut run = f.start(&side.id, json!([{"sleep": 60}])).await;

    let core = &f.core;
    let p = f.project.as_str();
    is_chat_busy(core.chat_create(p, 1, None).await);
    is_chat_busy(core.chat_use(p, &main).await);
    // Archiving is refused whichever chat is named: the running one, and one that is neither
    // active nor running, where a message could otherwise start and end archived.
    is_chat_busy(core.chat_archive(p, &side.id, true).await);
    is_chat_busy(core.chat_archive(p, &main, true).await);
    is_chat_busy(core.message_send(p, Some(&main), "hello").await);
    is_chat_busy(
        core.model_build(p, Some(&main), BOX, BTreeMap::new(), "")
            .await,
    );
    is_chat_busy(core.parameter_set(p, Some(&main), "w", 1.0).await);
    is_chat_busy(core.version_revert(p, Some(&main), 1).await);
    is_chat_busy(core.snapshot_restore(p, Some(&main), "first").await);
    // A second message to the running chat is busy as without chats.
    let error = core
        .message_send(p, Some(&side.id), "hello")
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::Busy), "{error:?}");

    // Free: showing, renaming and bringing back a chat, and a revert in the running chat
    // itself.
    core.project_get(p, Some(&main)).await.unwrap();
    core.chat_rename(p, &main, "Main try").await.unwrap();
    assert!(
        !core
            .chat_archive(p, &spare.id, false)
            .await
            .unwrap()
            .archived
    );
    assert!(!core.store_for_tests().chat(p, &main).unwrap().archived);
    core.version_revert(p, Some(&side.id), 1).await.unwrap();
    assert_eq!(core.store_for_tests().active_chat(p).unwrap().id, side.id);

    assert!(core.run_cancel(&run.run_id).await);
    tokio::time::timeout(Duration::from_secs(60), async {
        while run.next().await.is_some() {}
    })
    .await
    .expect("the run did not end");
    // Once the run is over the other chat is free again.
    let used = core.chat_use(p, &main).await.unwrap();
    assert_eq!(used.id, main);
    // Every chat command left its audit entry, naming the chat.
    let mut entries = core.audit_log(Some(p), 1000).await.unwrap();
    entries.retain(|entry| entry.kind == "chat");
    entries.sort_by_key(|entry| entry.id);
    let names: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            (
                entry.name.clone(),
                entry.detail["chat"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("create".to_owned(), side.id.clone()),
            ("create".to_owned(), spare.id.clone()),
            ("archive".to_owned(), spare.id.clone()),
            ("use".to_owned(), side.id.clone()),
            ("rename".to_owned(), main.clone()),
            ("bring_back".to_owned(), spare.id.clone()),
            ("use".to_owned(), main.clone()),
        ]
    );
}

/// Going back is refused off the chat's line, with the offer of a new chat, for a revert and
/// for a restore; the start version and its ancestors are on the line.
#[tokio::test]
async fn a_version_off_the_chat_line_is_refused() {
    let Some(f) = fixture("a_version_off_the_chat_line_is_refused").await else {
        return;
    };
    let main = f.project.clone();
    f.build(None, BOX).await;
    let side = f.core.chat_create(&f.project, 1, None).await.unwrap();
    assert_eq!(f.build(Some(&side.id), BOX).await, 2);
    f.core
        .snapshot_create(&f.project, "side two", Some(2), "")
        .await
        .unwrap();
    let p = f.project.as_str();
    let refusals = [
        f.core.version_revert(p, Some(&main), 2).await.unwrap_err(),
        f.core
            .snapshot_restore(p, Some(&main), "side two")
            .await
            .unwrap_err(),
    ];
    for error in &refusals {
        assert!(
            matches!(
                error,
                CoreError::Store(StoreError::NotOnLine { version: 2 })
            ),
            "{error:?}"
        );
        let api = ApiError::from(error);
        let ApiError::NotOnLine {
            message,
            next_step,
            version: 2,
        } = &api
        else {
            panic!("{api:?}");
        };
        assert_eq!(
            message,
            "Version 2 is not on this chat's line. Start a new chat from version 2."
        );
        assert_eq!(next_step, "Start a new chat from that version.");
    }
    assert_eq!(
        f.core
            .store_for_tests()
            .chat(p, &main)
            .unwrap()
            .current_version,
        Some(1)
    );
    f.core.version_revert(p, Some(&side.id), 1).await.unwrap();
    f.core.version_revert(p, Some(&side.id), 2).await.unwrap();
}

/// A run holds its chat: the assistant's tools act on its chat's current version and write
/// their version there, whichever chat is the active one when the call comes.
#[tokio::test]
async fn a_run_works_on_its_own_chat_whatever_chat_is_active() {
    let Some(f) = fixture("a_run_works_on_its_own_chat_whatever_chat_is_active").await else {
        return;
    };
    let main = f.project.clone();
    f.build(None, BOX).await;
    let side = f.core.chat_create(&f.project, 1, None).await.unwrap();
    f.core.chat_use(&f.project, &main).await.unwrap();
    assert_eq!(f.build(Some(&main), BOX).await, 2);

    let session = RunSession::new("run-side", &f.project, &side.id);
    let outcome = f
        .core
        .gateway()
        .call(
            &session,
            "write_model_code",
            json!({"code": CASE, "note": "from the side chat"}),
        )
        .await;
    assert!(outcome.ok, "{}", outcome.text_content());
    let store = f.core.store_for_tests();
    assert_eq!(store.version_chat(&f.project, 3).unwrap(), side.id);
    // Its parent is the side chat's current version, not the active chat's.
    assert_eq!(store.version(&f.project, 3).unwrap().parent, Some(1));
    assert_eq!(
        store.chat(&f.project, &main).unwrap().current_version,
        Some(2)
    );
    assert_eq!(
        store.chat(&f.project, &side.id).unwrap().current_version,
        Some(3)
    );
}

/// Each chat has its own provider: a chat held with another provider is refused with the
/// chat's sentence, and a new chat may use the provider of the settings. An archived chat
/// takes no message and no edit; a chat id of the wrong shape is refused.
#[tokio::test]
async fn each_chat_has_its_own_provider_and_an_archived_chat_is_read_only() {
    let Some(f) = fixture("each_chat_has_its_own_provider_and_an_archived_chat_is_read_only").await
    else {
        return;
    };
    let main = f.project.clone();
    f.build(None, BOX).await;
    f.core
        .store_for_tests()
        .set_chat_history(&f.project, &main, "openai", &[json!({"role": "user"})])
        .unwrap();
    let error = f
        .core
        .message_send(&f.project, Some(&main), "hello")
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "this chat was held with openai; switch the provider back or start a new chat"
    );
    let side = f.core.chat_create(&f.project, 1, None).await.unwrap();
    f.run(&side.id, json!([{"say": "hello"}])).await;
    assert!(!f.history(&side.id).is_empty());

    let named = f
        .core
        .chat_create(&f.project, 1, Some("  Lid\ttry "))
        .await
        .unwrap();
    assert_eq!((named.name.as_str(), named.auto_name), ("Lid try", false));
    f.core
        .chat_archive(&f.project, &side.id, true)
        .await
        .unwrap();
    for error in [
        f.core
            .message_send(&f.project, Some(&side.id), "hello")
            .await
            .map(|_| ())
            .unwrap_err(),
        f.core
            .model_build(&f.project, Some(&side.id), BOX, BTreeMap::new(), "")
            .await
            .map(|_| ())
            .unwrap_err(),
        f.core
            .version_revert(&f.project, Some(&side.id), 1)
            .await
            .map(|_| ())
            .unwrap_err(),
        // An archived chat is read only for its attachments too.
        f.core
            .chat_attachment_add(
                &f.project,
                &side.id,
                std::path::Path::new("/nonexistent/invented.png"),
            )
            .await
            .map(|_| ())
            .unwrap_err(),
        f.core
            .chat_attachment_remove(&f.project, &side.id, &"a".repeat(64))
            .await
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert_eq!(error.to_string(), CHAT_ARCHIVED);
        assert!(matches!(
            ApiError::from(&error),
            ApiError::InvalidInput { .. }
        ));
    }
    let error = f
        .core
        .project_get(&f.project, Some("../other"))
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::InvalidInput(_)), "{error:?}");
}
