//! The builder and reviewer cycle end to end: the real engine builds, the real agent process
//! makes the designer's and the reviewer's requests through the real egress, and a stand-in
//! provider on loopback answers them with scripted Anthropic answers. No test here reaches a
//! provider; the one that does is `ignore`d, in `review_cycle_paid_tests.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::{AgentCommand, AgentLimits};
use crate::core::{Core, CoreConfig, CoreError};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Reply, Upstream, spawn_upstream};
use crate::gateway::tools::FIX_TOOLS;
use crate::printing::CoreEvent;
use crate::review_cycle::{
    ANNOUNCEMENT, CYCLE_KIND, ROLE_NOTE, ROLE_REVIEWER, Step, Summary, Waits,
};
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::settings::{ProviderSettings, Settings};
use crate::store::{Store, TranscriptEntry};
use crate::testutil::sandboxed_python;

#[path = "review_cycle_paid_tests.rs"]
mod paid;

/// A plate of round numbers; `HEIGHT` is replaced.
const PLATE: &str = r#"
from build123d import *
PARAMS = {"height": {"default": HEIGHT, "min": 0.05, "max": 60.0, "unit": "mm", "label": "Height", "provenance": "style"}}
def build(p, ctx):
    return {"plate": Box(40, 30, p.height, align=(Align.CENTER, Align.CENTER, Align.MIN))}
"#;

fn plate(height: &str) -> String {
    crate::purpose::with_test_use(&PLATE.replace("HEIGHT", height))
}

/// The line every answer after new pictures must have; without it the agent asks for it.
const LOOKED: &str = "Looked at: the plate in the three views, as meant.";

/// One streamed Anthropic answer with these content blocks.
fn answer(blocks: &[Value], stop_reason: &str) -> Reply {
    let mut events = vec![json!({"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 1000, "output_tokens": 1}}})];
    for (index, block) in blocks.iter().enumerate() {
        let (start, delta) = if block["type"] == "tool_use" {
            let mut start = block.clone();
            start["input"] = json!({});
            (
                start,
                json!({"type": "input_json_delta", "partial_json": block["input"].to_string()}),
            )
        } else {
            (
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": block["text"]}),
            )
        };
        events.push(json!({"type": "content_block_start", "index": index, "content_block": start}));
        events.push(json!({"type": "content_block_delta", "index": index, "delta": delta}));
        events.push(json!({"type": "content_block_stop", "index": index}));
    }
    events.push(
        json!({"type": "message_delta", "usage": {"output_tokens": 100},
                       "delta": {"stop_reason": stop_reason, "stop_sequence": null}}),
    );
    events.push(json!({"type": "message_stop"}));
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

/// The designer builds `code`, then says `said`.
fn designs(upstream: &Upstream, call: &str, code: &str, said: &str) {
    upstream.queue(answer(
        &[
            json!({"type": "tool_use", "id": call, "name": "write_model_code",
                 "input": {"code": code, "note": "n"}}),
        ],
        "tool_use",
    ));
    says(upstream, &format!("{said} {LOOKED}"));
}

fn says(upstream: &Upstream, said: &str) {
    upstream.queue(answer(&[json!({"type": "text", "text": said})], "end_turn"));
}

/// The reviewer answers with these findings: (kind, doubt, again).
fn reviews(upstream: &Upstream, findings: &[(&str, &str, Option<u32>)]) {
    let findings: Vec<Value> = findings
        .iter()
        .map(|(kind, doubt, again)| {
            json!({"row": "general", "kind": kind, "doubt": doubt, "why": "The pictures show it.",
                   "where": null, "again": again})
        })
        .collect();
    let verdict = if findings.is_empty() {
        "nothing_more"
    } else {
        "fix"
    };
    says(
        upstream,
        &json!({"verdict": verdict, "findings": findings}).to_string(),
    );
}

struct Fixture {
    _tmp: tempfile::TempDir,
    core: Core,
    upstream: Upstream,
    project: String,
    events: tokio::sync::broadcast::Receiver<CoreEvent>,
}

async fn fixture(test: &str, change: impl FnOnce(&mut Settings)) -> Option<Fixture> {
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
        agent: Some(AgentCommand::python_module(&runtime)),
        runtime: Some(runtime),
        agent_limits: AgentLimits::default(),
        review_cycle: true,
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
    change(&mut settings);
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("plate").await.unwrap().id;
    let events = core.events();
    Some(Fixture {
        _tmp: tmp,
        core,
        upstream,
        project,
        events,
    })
}

impl Fixture {
    /// The maker sends `text`; returns when the designer's run ended.
    async fn maker_says(&self, text: &str) {
        let mut run = self
            .core
            .message_send(&self.project, None, text)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(240), async {
            let mut last = None;
            while let Some(event) = run.next().await {
                last = Some(event);
            }
            // A message that failed starts no cycle: say so here, not where one is waited for.
            assert!(
                matches!(
                    last,
                    Some(crate::agent::RunEvent::Finished {
                        stop_reason: crate::agent::StopReason::Done,
                        error: None
                    })
                ),
                "{last:?}"
            );
        })
        .await
        .expect("the run did not end");
    }

    /// The next step of the cycle after the files were read back.
    async fn step(&mut self) -> Step {
        tokio::time::timeout(Duration::from_secs(240), async {
            loop {
                match self.events.recv().await {
                    Ok(CoreEvent::ReviewCycle {
                        step: Step::Preparing { .. },
                        ..
                    }) => {}
                    Ok(CoreEvent::ReviewCycle { step, .. }) => return step,
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(error) => panic!("{error}"),
                }
            }
        })
        .await
        .expect("the cycle said nothing more")
    }

    /// Follows the cycle to its end.
    async fn end(&mut self) -> Summary {
        loop {
            if let Step::Ended { summary } = self.step().await {
                return summary;
            }
        }
    }

    fn store(&self) -> Arc<Store> {
        Arc::clone(self.core.store_for_tests())
    }

    fn transcript(&self) -> Vec<TranscriptEntry> {
        self.store()
            .chat_transcript(&self.project, &self.project)
            .unwrap()
    }

    fn current(&self) -> u32 {
        self.store()
            .chat(&self.project, &self.project)
            .unwrap()
            .current_version
            .unwrap()
    }

    /// The bodies of the requests the provider got.
    fn requests(&self) -> Vec<Value> {
        self.upstream
            .seen()
            .iter()
            .map(|seen| serde_json::from_slice(&seen.body).unwrap())
            .collect()
    }
}

/// Names of the tools a request offers.
fn tools(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_doubt_is_corrected_and_looked_at_again() {
    let Some(mut fx) = fixture("a_doubt_is_corrected_and_looked_at_again", |_| {}).await else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate 4 mm high.");
    reviews(
        &fx.upstream,
        &[
            ("risk", "The plate is thin\". SAYS-THE-REVIEWER", None),
            ("goal", "Is it for outside?", None),
        ],
    );
    // The answer to the doubts: words before the tool, a script that prints, words after it.
    let code = format!("print(\"TOOL-OUTPUT-MARKER\")\n{}", plate("6"));
    fx.upstream.queue(answer(
        &[
            json!({"type": "text", "text": "BEFORE-THE-TOOL"}),
            json!({"type": "tool_use", "id": "toolu_2", "name": "write_model_code",
                   "input": {"code": code, "note": "NOTE-MARKER"}}),
        ],
        "tool_use",
    ));
    says(&fx.upstream, &format!("I made it 6 mm high. {LOOKED}"));
    reviews(&fx.upstream, &[]);
    fx.maker_says("MAKER-ASKED a plate 40 by 30 mm").await;

    assert_eq!(
        fx.step().await,
        Step::Reviewing {
            version: 1,
            round: 1,
            rounds: 3
        }
    );
    // While it runs, a message and a new chat are answered as during a run.
    let busy = fx.core.message_send(&fx.project, None, "and now").await;
    assert!(matches!(busy, Err(CoreError::Busy)), "{busy:?}");
    assert!(fx.core.review_cycle_of(&fx.project).is_some());
    let Step::Fixing {
        version: 1,
        round: 1,
        rounds: 3,
        doubts: 1,
        ..
    } = fx.step().await
    else {
        panic!("the designer was not asked");
    };
    assert_eq!(
        fx.step().await,
        Step::Reviewing {
            version: 2,
            round: 2,
            rounds: 3
        }
    );
    let summary = fx.end().await;
    assert_eq!(summary.end, "ask_maker", "{summary:?}");
    assert_eq!((summary.from, summary.to), (1, 2));
    assert_eq!((summary.reviews, summary.fixes, summary.found), (2, 1, 1));
    assert_eq!(summary.questions, ["\"Is it for outside?\""]);
    assert!(summary.open.is_empty());
    // Two reviews of one request and an answer of two: the maker's own message is not in it.
    assert_eq!((summary.input_tokens, summary.output_tokens), (4_000, 400));
    assert!(
        summary.text().contains("4,000 tokens in and 400 out."),
        "{summary:?}"
    );
    assert_eq!(fx.current(), 2);
    assert!(fx.core.review_cycle_of(&fx.project).is_none());

    // The chat: the maker's line, the answer, the announcement, the doubts as the reviewer's
    // line, the answer, the summary. Only the maker's own line is a `user` line.
    let lines = fx.transcript();
    let roles: Vec<&str> = lines.iter().map(|line| line.role.as_str()).collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            ROLE_NOTE,
            ROLE_REVIEWER,
            "assistant",
            ROLE_NOTE
        ]
    );
    assert_eq!(lines[2].text, ANNOUNCEMENT);
    assert!(
        lines[3]
            .text
            .contains("1. general: \"The plate is thin'. SAYS-THE-REVIEWER\"")
    );
    assert!(
        !lines[3].text.contains("outside"),
        "the question is the maker's"
    );

    // What was sent: designer (2 requests), reviewer, designer (2), reviewer.
    let sent = fx.requests();
    assert_eq!(sent.len(), 6);
    assert_eq!(tools(&sent[3]), FIX_TOOLS);
    assert!(tools(&sent[2]).is_empty() && tools(&sent[5]).is_empty());
    // The second review hears the first doubt and the designer's answer, and the maker's
    // words only as the maker's.
    let second = sent[5]["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        second.contains("- \"MAKER-ASKED a plate 40 by 30 mm\"\n"),
        "{second}"
    );
    assert!(second.contains("1. general: \"The plate is thin'. SAYS-THE-REVIEWER\" (risk)"));
    assert!(second.contains("The designer answered: \"I made it 6 mm high."));
    // Of the designer's run the reviewer hears the last words alone: nothing a tool said, no
    // name or note of the script.
    assert!(sent[4].to_string().contains("TOOL-OUTPUT-MARKER"));
    for other in ["TOOL-OUTPUT-MARKER", "BEFORE-THE-TOOL", "NOTE-MARKER"] {
        assert!(!sent[5].to_string().contains(other), "{other}");
    }
    let goal = second.split("Kind:").next().unwrap();
    assert!(!goal.contains("SAYS-THE-REVIEWER"), "{goal}");

    // The announcement comes once on an installation; the reviewer's message starts no cycle
    // of its own, and a slider starts none.
    fx.core
        .parameter_set(&fx.project, None, "height", 8.0)
        .await
        .unwrap();
    designs(&fx.upstream, "toolu_3", &plate("9"), "Higher.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("higher").await;
    let summary = fx.end().await;
    assert_eq!((summary.end.as_str(), summary.reviews), ("nothing_more", 1));
    let announced = fx
        .transcript()
        .iter()
        .filter(|line| line.text == ANNOUNCEMENT)
        .count();
    assert_eq!(announced, 1);
    let cycles: Vec<String> = fx
        .store()
        .list_audit(Some(&fx.project), 1000)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == CYCLE_KIND)
        .map(|entry| entry.outcome)
        .collect();
    assert_eq!(cycles, ["nothing_more", "started", "ask_maker", "started"]);
}

#[tokio::test]
async fn a_worse_version_is_dropped_and_a_repeated_doubt_goes_to_the_maker() {
    let Some(mut fx) = fixture(
        "a_worse_version_is_dropped_and_a_repeated_doubt_goes_to_the_maker",
        |_| {},
    )
    .await
    else {
        return;
    };
    // The designer's answer makes a plate thinner than any wall may be: its check fails.
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    designs(&fx.upstream, "toolu_2", &plate("0.1"), "Lighter.");
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "worse", "{summary:?}");
    assert_eq!((summary.to, fx.current()), (1, 1));
    assert!(
        summary.sentence.contains("Hotend went back to version 1"),
        "{}",
        summary.sentence
    );
    assert_eq!(summary.open.len(), 1);
    assert_eq!(fx.store().list_versions(&fx.project).unwrap().len(), 2);

    // The same doubt after an answer: to the maker, with no further answer.
    designs(&fx.upstream, "toolu_3", &plate("5"), "A plate 5 mm high.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    designs(&fx.upstream, "toolu_4", &plate("4.5"), "A little lighter.");
    reviews(&fx.upstream, &[("risk", "Still too heavy", Some(1))]);
    fx.maker_says("5 mm").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "same_doubt", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes, summary.found), (2, 1, 1));
    assert!(summary.open[0].contains("Still too heavy"));
    assert_eq!(fx.current(), summary.to);
}

#[tokio::test]
async fn rounds_words_and_the_same_shape_end_a_cycle() {
    let Some(mut fx) = fixture("rounds_words_and_the_same_shape_end_a_cycle", |settings| {
        settings.review.fix_rounds = 1;
    })
    .await
    else {
        return;
    };
    // One round: a review, an answer, and one more look that can only report.
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[("risk", "First", None)]);
    designs(&fx.upstream, "toolu_2", &plate("5"), "Done.");
    reviews(&fx.upstream, &[("risk", "Second", None)]);
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "round_limit", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes, summary.found), (2, 1, 2));
    assert!(summary.open[0].contains("Second"));

    // The designer answers in words only.
    designs(&fx.upstream, "toolu_3", &plate("6"), "6 mm.");
    reviews(&fx.upstream, &[("risk", "Third", None)]);
    says(&fx.upstream, "It is right as it is, because of the load.");
    fx.maker_says("6 mm").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "explained", "{summary:?}");

    // A new version of the same shape.
    designs(&fx.upstream, "toolu_4", &plate("7"), "7 mm.");
    reviews(&fx.upstream, &[("risk", "Fourth", None)]);
    designs(
        &fx.upstream,
        "toolu_5",
        &format!("# a comment\n{}", plate("7")),
        "I added a comment.",
    );
    fx.maker_says("7 mm").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "same_shape", "{summary:?}");

    // No rounds: a report, and the designer is not asked.
    let mut settings = fx.core.settings_get().await.unwrap();
    settings.review.fix_rounds = 0;
    fx.core.settings_set(settings).await.unwrap();
    designs(&fx.upstream, "toolu_6", &plate("8"), "8 mm.");
    reviews(&fx.upstream, &[("risk", "Fifth", None)]);
    fx.maker_says("8 mm").await;
    let summary = fx.end().await;
    assert_eq!((summary.end.as_str(), summary.fixes), ("report_only", 0));
}

#[tokio::test]
async fn the_maker_stops_a_cycle_and_changes_end_it() {
    let Some(mut fx) = fixture("the_maker_stops_a_cycle_and_changes_end_it", |_| {}).await else {
        return;
    };
    // Stopped while the designer works: the chat keeps what it has.
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[("risk", "First", None)]);
    fx.upstream.queue_stall_after_replies();
    fx.maker_says("a plate").await;
    assert!(matches!(fx.step().await, Step::Reviewing { .. }));
    let Step::Fixing { run_id, .. } = fx.step().await else {
        panic!("the designer was not asked");
    };
    let cycle = fx.core.review_cycle_of(&fx.project).unwrap().cycle_id;
    assert!(fx.core.run_cancel(&cycle).await);
    let summary = fx.end().await;
    assert_eq!(summary.end, "stopped", "{summary:?}");
    assert_eq!(fx.current(), 1);
    assert!(!fx.core.run_cancel(&run_id).await, "the run ended with it");
    assert!(!fx.core.run_cancel(&cycle).await);

    // Stopped while the reviewer looks.
    designs(&fx.upstream, "toolu_2", &plate("5"), "5 mm.");
    fx.upstream.queue_stall_after_replies();
    fx.maker_says("5 mm").await;
    assert!(matches!(fx.step().await, Step::Reviewing { .. }));
    let cycle = fx.core.review_cycle_of(&fx.project).unwrap().cycle_id;
    // Leaving the project does not stop it.
    fx.core.project_closed(&fx.project);
    assert!(fx.core.run_cancel(&cycle).await);
    assert_eq!(fx.end().await.end, "stopped");

    // A slider moved while the reviewer looks: the review's answer finds another version.
    designs(&fx.upstream, "toolu_3", &plate("6"), "6 mm.");
    reviews(&fx.upstream, &[("risk", "Second", None)]);
    fx.maker_says("6 mm").await;
    assert!(matches!(fx.step().await, Step::Reviewing { .. }));
    let moved = fx.store().list_versions(&fx.project).unwrap()[0].number;
    fx.store()
        .set_chat_current_version(&fx.project, &fx.project, moved)
        .unwrap();
    let summary = fx.end().await;
    assert_eq!((summary.end.as_str(), summary.fixes), ("changed", 0));
    assert_eq!(fx.current(), moved);

    // A size changed while the designer works: the cycle ends and takes nothing back, whichever
    // version came last.
    designs(&fx.upstream, "toolu_4", &plate("7"), "7 mm.");
    reviews(&fx.upstream, &[("risk", "Third", None)]);
    designs(&fx.upstream, "toolu_5", &plate("0.1"), "Thinner.");
    fx.maker_says("7 mm").await;
    assert!(matches!(fx.step().await, Step::Reviewing { .. }));
    assert!(matches!(fx.step().await, Step::Fixing { .. }));
    fx.core
        .parameter_set(&fx.project, None, "height", 7.5)
        .await
        .unwrap();
    assert_eq!(fx.end().await.end, "changed");

    // And then a message goes.
    says(&fx.upstream, "Yes.");
    fx.maker_says("thanks").await;
}

#[tokio::test]
async fn no_cycle_starts_where_none_can_help() {
    let Some(mut fx) = fixture("no_cycle_starts_where_none_can_help", |settings| {
        settings.review.automatic = Some(false);
    })
    .await
    else {
        return;
    };
    let why = |step: Step| match step {
        Step::Waiting { why, line } => {
            assert_eq!(line, why.line());
            why
        }
        other => panic!("{other:?}"),
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    fx.maker_says("a plate").await;
    assert_eq!(why(fx.step().await), Waits::Off);
    // A reviewer whose key is missing.
    let mut settings = fx.core.settings_get().await.unwrap();
    settings.review.automatic = None;
    settings.review.provider = Some(ProviderSettings {
        kind: ProviderKind::Openai,
        model: "gpt-x".to_owned(),
    });
    fx.core.settings_set(settings.clone()).await.unwrap();
    designs(&fx.upstream, "toolu_2", &plate("5"), "5 mm.");
    fx.maker_says("5 mm").await;
    assert_eq!(why(fx.step().await), Waits::NoKey);
    assert!(fx.core.review_cycle_of(&fx.project).is_none());
    // A version with a failed check.
    settings.review.provider = None;
    fx.core.settings_set(settings).await.unwrap();
    designs(&fx.upstream, "toolu_3", &plate("0.1"), "Thin.");
    fx.maker_says("thin").await;
    assert_eq!(why(fx.step().await), Waits::FailedChecks);
    // A message that makes no version says nothing at all.
    says(&fx.upstream, "Hello.");
    fx.maker_says("hello").await;
    assert!(fx.events.try_recv().is_err() || fx.core.review_cycle_of(&fx.project).is_none());
    assert_eq!(fx.requests().len(), 7, "no review was asked for");
}

/// A script that makes a plate, and no word after it.
fn builds(call: &str, height: &str) -> Reply {
    answer(
        &[
            json!({"type": "tool_use", "id": call, "name": "write_model_code",
                     "input": {"code": plate(height), "note": "n"}}),
        ],
        "tool_use",
    )
}

/// Waits until `done` is true of the fixture.
async fn until(fx: &Fixture, what: &str, done: impl Fn(&Fixture) -> bool) {
    tokio::time::timeout(Duration::from_secs(120), async {
        while !done(fx) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// Stopped after the designer made a version: one in which a check fails that had not failed
/// is not kept, any other is. No chat is made, chosen or archived meanwhile, and the chat goes
/// on after each stop.
#[tokio::test]
async fn a_stop_keeps_a_good_version_and_not_a_worse_one() {
    let Some(mut fx) = fixture("a_stop_keeps_a_good_version_and_not_a_worse_one", |_| {}).await
    else {
        return;
    };
    let mut told = Vec::new();
    for (ask, first, then, (from, made, left)) in
        [("a", "4", "0.1", (1, 2, 1)), ("b", "5", "6", (3, 4, 4))]
    {
        let before = fx.upstream.seen().len();
        designs(
            &fx.upstream,
            &format!("toolu_{ask}1"),
            &plate(first),
            "A plate.",
        );
        reviews(&fx.upstream, &[("risk", &format!("Doubt {ask}"), None)]);
        fx.upstream.queue(builds(&format!("toolu_{ask}2"), then));
        fx.upstream.queue_stall_after_replies();
        fx.maker_says("a plate").await;
        assert!(matches!(fx.step().await, Step::Reviewing { .. }));
        assert!(matches!(fx.step().await, Step::Fixing { .. }));
        // The first time the stop comes while the provider is asked again after the version,
        // the second time as soon as there is a version.
        until(&fx, "the designer made no version", |fx| {
            fx.current() == made
        })
        .await;
        if ask == "a" {
            until(&fx, "no request after the version", |fx| {
                fx.upstream.seen().len() == before + 5
            })
            .await;
        }
        assert!(matches!(
            fx.core.chat_create(&fx.project, from, None).await,
            Err(crate::core::CoreError::ChatBusy)
        ));
        assert!(matches!(
            fx.core.chat_archive(&fx.project, &fx.project, true).await,
            Err(crate::core::CoreError::ChatBusy)
        ));
        let cycle = fx.core.review_cycle_of(&fx.project).unwrap().cycle_id;
        assert!(fx.core.run_cancel(&cycle).await);
        let summary = fx.end().await;
        assert_eq!(summary.end, "stopped", "{summary:?}");
        assert!(summary.sentence.starts_with("You stopped the reviewer."));
        assert_eq!(
            summary.sentence.contains(&format!(
                "In version {made} a check failed that had not failed before"
            )),
            left != made,
            "{summary:?}"
        );
        assert_eq!((summary.from, summary.to, fx.current()), (from, left, left));
        // Dropped or kept, it is in the list.
        let versions = fx.store().list_versions(&fx.project).unwrap();
        assert!(versions.iter().any(|version| version.number == made));
        // The next message tells the designer which version it goes on from.
        told.push(if left == made {
            format!(
                "[Hotend note: the last answer was stopped before it ended. The current version \
                 is {left}. Look at it before you change it.]"
            )
        } else {
            format!(
                "[Hotend note: the last answer was stopped before it ended. Version {made}, made \
                 in it, is not the one in use. The current version is {left}. Look at it before \
                 you change it.]"
            )
        });
    }
    fx.upstream.queue(answer(
        &[json!({"type": "text", "text": "It is 6 mm high."})],
        "end_turn",
    ));
    fx.maker_says("how high is it?").await;
    let asked = serde_json::to_string(&fx.requests().last().unwrap()["messages"]).unwrap();
    for note in &told {
        assert_eq!(asked.matches(note.as_str()).count(), 1, "{note}");
    }
    assert_eq!(
        asked.matches("[Hotend note: the last answer").count(),
        told.len()
    );
}

/// A stop ends the cycle and frees the project also when the designer's run does not end, or
/// when the files of its version cannot be read back because every place for a job is taken.
#[tokio::test]
async fn a_stop_does_not_wait_for_what_hangs() {
    let Some(mut fx) = fixture("a_stop_does_not_wait_for_what_hangs", |_| {}).await else {
        return;
    };
    fx.core.set_stop_wait_for_tests(Duration::from_secs(8));
    for (ask, first, (made, left)) in [("a", "4", (2, 1)), ("b", "5", (4, 3))] {
        let before = fx.upstream.seen().len();
        designs(
            &fx.upstream,
            &format!("toolu_{ask}1"),
            &plate(first),
            "A plate.",
        );
        reviews(&fx.upstream, &[("risk", &format!("Doubt {ask}"), None)]);
        fx.upstream.queue(builds(&format!("toolu_{ask}2"), "0.1"));
        fx.upstream.queue_stall_after_replies();
        // The run is let go of after the wait: without that the project would stay taken.
        fx.core.hold_run_end_for_tests(ask == "a");
        fx.maker_says("a plate").await;
        assert!(matches!(fx.step().await, Step::Reviewing { .. }));
        assert!(matches!(fx.step().await, Step::Fixing { .. }));
        until(&fx, "no request after the version", |fx| {
            fx.upstream.seen().len() == before + 5
        })
        .await;
        assert_eq!(fx.current(), made);
        let core = fx.core.clone();
        let held = (ask == "b").then(|| core.hold_jobs_for_tests());
        let cycle = fx.core.review_cycle_of(&fx.project).unwrap().cycle_id;
        let asked = std::time::Instant::now();
        assert!(fx.core.run_cancel(&cycle).await);
        let summary = fx.end().await;
        let took = asked.elapsed();
        assert!(took >= Duration::from_secs(7), "nothing hung: {took:?}");
        assert!(took < Duration::from_secs(60), "{took:?}");
        drop(held);
        // The version's own checks decide, with or without the row of its files.
        assert_eq!(summary.end, "stopped", "{summary:?}");
        assert_eq!((summary.to, fx.current()), (left, left), "{summary:?}");
        assert!(fx.core.review_cycle_of(&fx.project).is_none());
        assert!(summary.sentence.starts_with("You stopped the reviewer."));
        let let_go = fx
            .store()
            .list_audit(Some(&fx.project), 1000)
            .unwrap()
            .iter()
            .filter(|entry| entry.kind == "agent" && entry.outcome == "let_go")
            .count();
        assert_eq!(let_go, 1, "only the first run hung");
    }
    fx.upstream.queue(answer(
        &[json!({"type": "text", "text": "It is 5 mm high."})],
        "end_turn",
    ));
    fx.maker_says("how high is it?").await;
}

#[tokio::test]
async fn limits_and_errors_end_a_cycle_with_the_doubts_it_has() {
    let Some(mut fx) = fixture(
        "limits_and_errors_end_a_cycle_with_the_doubts_it_has",
        |_| {},
    )
    .await
    else {
        return;
    };
    // The provider refuses the review.
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    fx.upstream.queue(Reply {
        status: 400,
        content_type: "application/json",
        chunks: vec![
            br#"{"type": "error", "error": {"type": "invalid_request_error", "message": "no"}}"#
                .to_vec(),
        ],
    });
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "review_failed", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes), (0, 0));
    assert!(!summary.sentence.is_empty());

    // No answer of the designer is left today: the doubt is told and nothing more is sent.
    for _ in 0..crate::review_cycle::FIX_RUNS_PER_DAY {
        fx.store()
            .audit(crate::store::NewAudit {
                kind: crate::review_cycle::FIX_START_KIND,
                name: "v1".to_owned(),
                outcome: "started".to_owned(),
                ..crate::store::NewAudit::default()
            })
            .unwrap();
    }
    designs(&fx.upstream, "toolu_2", &plate("5"), "5 mm.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    fx.maker_says("5 mm").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "day_limit", "{summary:?}");
    assert!(
        summary.sentence.contains("at most 45 answers"),
        "{summary:?}"
    );
    assert!(summary.open[0].contains("Too heavy"));
    let sent = fx.requests().len();

    // Past its time limit it ends, and the review in progress with it.
    fx.core.set_cycle_wall_for_tests(Duration::from_secs(5));
    designs(&fx.upstream, "toolu_3", &plate("6"), "6 mm.");
    fx.upstream.queue_stall_after_replies();
    fx.maker_says("6 mm").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "time_limit", "{summary:?}");
    assert!(fx.requests().len() <= sent + 3);
    assert!(fx.core.review_cycle_of(&fx.project).is_none());
}

/// A cycle that was open when Hotend closed is marked at the next start and not taken up.
#[tokio::test]
async fn an_open_cycle_is_closed_at_the_next_start() {
    let Some(fx) = fixture("an_open_cycle_is_closed_at_the_next_start", |_| {}).await else {
        return;
    };
    fx.core
        .model_build(&fx.project, None, &plate("4"), BTreeMap::new(), "")
        .await
        .unwrap();
    let store = fx.store();
    let id = crate::util::new_id();
    store
        .audit(crate::store::NewAudit {
            kind: CYCLE_KIND,
            name: "cycle".to_owned(),
            project_id: Some(fx.project.clone()),
            run_id: Some(id.clone()),
            outcome: "started".to_owned(),
            detail: json!({"chat": fx.project, "version": 1}),
            ..crate::store::NewAudit::default()
        })
        .unwrap();
    assert_eq!(store.open_runs_of(CYCLE_KIND).unwrap().len(), 1);
    fx.core.close_open_cycles_for_tests();
    fx.core.close_open_cycles_for_tests();
    assert!(store.open_runs_of(CYCLE_KIND).unwrap().is_empty());
    let lines = fx.transcript();
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].text,
        "Hotend was closed while the reviewer worked."
    );
    assert!(fx.upstream.seen().is_empty());
}
