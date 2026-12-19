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

#[path = "review_selective_flow_tests.rs"]
mod selective;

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

/// Use an actual design failure in rollback tests. A thin but correct plate
/// is a printer constraint and must now reach review.
fn overlapping_plate() -> String {
    plate("4").replace("return {", r#"return {"intrusion": Box(5, 5, 5), "#)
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
    fixture_with_review_limit(test, None, change).await
}

async fn fixture_with_review_limit(
    test: &str,
    review_fix_rounds: Option<u32>,
    change: impl FnOnce(&mut Settings),
) -> Option<Fixture> {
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
        review_fix_rounds,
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
    async fn maker_says(&self, text: &str) -> crate::core::MessageRun {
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
        run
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
                return *summary;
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
    let maker = fx.maker_says("MAKER-ASKED a plate 40 by 30 mm").await;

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
    assert!(
        matches!(maker.review_result().await.unwrap(), Some(Step::Ended {summary: kept}) if *kept == summary)
    );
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
    // A new script can change the footprint without discarding the maker's slider.
    let wider = plate("6").replace("Box(40,", "Box(50,");
    designs(&fx.upstream, "toolu_3", &wider, "Wider.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("wider").await;
    let summary = fx.end().await;
    assert_eq!(fx.current(), 4);
    assert_eq!(
        fx.core
            .version_get(&fx.project, 4)
            .await
            .unwrap()
            .result
            .params["height"],
        8.0
    );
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
    // The correction introduces unintended overlap between two parts.
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    designs(&fx.upstream, "toolu_2", &overlapping_plate(), "Two parts.");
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
    // Answered in a version of the same shape, which nobody looked at again.
    assert!(
        summary.open.is_empty() && summary.before_change.is_none(),
        "{summary:?}"
    );
    assert!(summary.answered[0].contains("Fourth"), "{summary:?}");
    assert!(summary.text().contains(&format!(
        "The designer answered these in version {}; nobody has looked at them again:",
        summary.to
    )));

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
async fn a_correction_loop_keeps_the_original_doubts_without_a_third_review() {
    let Some(mut fx) = fixture("a_correction_loop", |_| {}).await else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(
        &fx.upstream,
        &[
            ("risk", "Too thin", None),
            ("goal", "What is the load?", None),
        ],
    );
    designs(&fx.upstream, "toolu_2", &plate("5"), "Thicker.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    designs(
        &fx.upstream,
        "toolu_3",
        &format!("# revised\n{}", plate("4")),
        "Lighter.",
    );
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "same_shape", "{summary:?}");
    assert!(summary.sentence.contains("version 1"));
    assert_eq!((summary.to, fx.current()), (3, 3));
    assert_eq!((summary.reviews, summary.fixes, summary.found), (2, 2, 2));
    assert_eq!((summary.input_tokens, summary.output_tokens), (6_000, 600));
    assert_eq!(summary.open.len(), 1);
    assert!(summary.open[0].contains("Too thin"));
    assert_eq!(summary.answered.len(), 1);
    assert!(summary.answered[0].contains("Too heavy"));
    assert_eq!(summary.questions, ["\"What is the load?\""]);
    assert_eq!(fx.requests().len(), 8);
    assert!(
        crate::review::stored(&fx.store(), &fx.project, 3)
            .unwrap()
            .is_none()
    );
    let starts = fx
        .store()
        .audit_times(crate::review::START_KIND, 0)
        .unwrap();
    assert_eq!(starts.len(), 2);

    // A manual review of exactly this version is always a real request.
    reviews(&fx.upstream, &[]);
    fx.core
        .review_run(&fx.project, 3, &crate::util::new_id())
        .await
        .unwrap();
    assert_eq!(fx.requests().len(), 9);
    assert!(
        crate::review::stored(&fx.store(), &fx.project, 3)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn changing_the_slider_range_needs_review_even_with_the_same_shape() {
    let Some(mut fx) = fixture("same_shape_new_evidence", |_| {}).await else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(
        &fx.upstream,
        &[("risk", "Maximum height is too high", None)],
    );
    let narrower = plate("4").replace("60.0", "40.0");
    designs(&fx.upstream, "toolu_2", &narrower, "Limited the range.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "nothing_more", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes), (2, 1));
    let sent = fx.requests();
    assert_eq!(sent.len(), 6);
    assert!(sent[2].to_string().contains("max 60]"));
    assert!(sent[5].to_string().contains("max 40]"));

    // Even the same output gets a first review in the next maker message.
    designs(
        &fx.upstream,
        "toolu_3",
        &format!("# again\n{narrower}"),
        "Again.",
    );
    reviews(&fx.upstream, &[]);
    fx.maker_says("rebuild the same design").await;
    assert_eq!(fx.end().await.reviews, 1);
    assert_eq!(fx.requests().len(), 9);
}

/// Moving an off-centre square opening changes neither the extents and volume
/// nor the round bore measurements. The reviewer's text alone cannot detect it.
#[tokio::test]
async fn identical_review_text_never_hides_a_different_body() {
    let Some(mut fx) = fixture("identical_review_text", |_| {}).await else {
        return;
    };
    let slot = |x: i32| {
        plate("4").replace(
            "Align.MIN))}",
            &format!("Align.MIN)) - Pos({x}, 0, 2) * Box(5, 5, 10)}}"),
        )
    };
    designs(&fx.upstream, "toolu_1", &slot(-8), "A slotted plate.");
    reviews(
        &fx.upstream,
        &[("risk", "The opening is on the wrong side", None)],
    );
    designs(&fx.upstream, "toolu_2", &slot(8), "Moved the opening.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("a plate with a square opening").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "nothing_more", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes), (2, 1));
    let sent = fx.requests();
    let input = |i: usize| {
        sent[i]["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
    };
    let (second, _) = input(5).split_once(crate::review::EARLIER_HEADING).unwrap();
    assert_eq!(input(2).trim(), second.trim());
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
    let reviewed = fx.current();
    fx.core
        .parameter_set(&fx.project, None, "height", 7.5)
        .await
        .unwrap();
    let summary = fx.end().await;
    assert_eq!(summary.end, "changed");
    // The chat has the maker's version: the doubt is told as raised before that change.
    assert_eq!(summary.before_change, Some(reviewed), "{summary:?}");
    assert!(summary.open.is_empty() && summary.answered[0].contains("Third"));
    assert!(
        summary.text().contains(&format!(
            "Raised about version {reviewed}, before your change:"
        )),
        "{}",
        summary.text()
    );

    // And then a message goes.
    says(&fx.upstream, "Yes.");
    fx.maker_says("thanks").await;
}

#[tokio::test]
async fn a_rewrite_retains_an_active_slider_across_a_new_script() {
    let Some(fx) = fixture(
        "a_rewrite_retains_an_active_slider_across_a_new_script",
        |settings| {
            settings.review.automatic = Some(false);
        },
    )
    .await
    else {
        return;
    };
    designs(&fx.upstream, "toolu_a", &plate("4"), "A plate.");
    fx.maker_says("make a plate").await;
    fx.core
        .parameter_set(&fx.project, None, "height", 7.0)
        .await
        .unwrap();
    let wider = plate("4").replace("Box(40,", "Box(50,");
    designs(&fx.upstream, "toolu_b", &wider, "Made it wider.");
    fx.maker_says("widen to 50, keep my height").await;
    assert_eq!(fx.current(), 3);
    let revised = fx.core.version_get(&fx.project, 3).await.unwrap();
    assert_eq!(revised.result.params["height"], 7.0);
    assert_eq!(revised.result.parts[0].bbox.max[2], 7.0);
    assert!(
        fx.requests()
            .iter()
            .any(|body| body.to_string().contains("height=7 mm"))
    );
    assert!(
        !fx.transcript()
            .iter()
            .any(|row| row.role == "user" && row.text.contains("height=7 mm"))
    );
}

#[tokio::test]
async fn changing_a_measured_size_rolls_back_even_when_both_versions_pass() {
    let Some(mut fx) = fixture(
        "changing_a_measured_size_rolls_back_even_when_both_versions_pass",
        |_| {},
    )
    .await
    else {
        return;
    };
    let measured = |size| plate(size).replace("\"style\"", "\"measured\"");
    designs(
        &fx.upstream,
        "toolu_first",
        &measured("4"),
        "Measured plate.",
    );
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    designs(
        &fx.upstream,
        "toolu_fix",
        &measured("3"),
        "Made it thinner.",
    );
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "worse", "{summary:?}");
    assert_eq!((summary.to, fx.current()), (1, 1));
    assert!(summary.sentence.contains("height"));
    let candidate = fx.core.version_get(&fx.project, 2).await.unwrap();
    assert!(!crate::review_cycle::fails(&candidate.result.checks));
}

#[tokio::test]
async fn a_turn_budget_is_not_an_explanation() {
    let Some(mut fx) = fixture("a_turn_budget_is_not_an_explanation", |settings| {
        settings.max_turns = 2
    })
    .await
    else {
        return;
    };
    designs(&fx.upstream, "toolu_first", &plate("4"), "Plate.");
    reviews(&fx.upstream, &[("risk", "Too heavy", None)]);
    for id in ["toolu_1", "toolu_2"] {
        fx.upstream.queue(answer(
            &[json!({"type":"tool_use","id":id,"name":"list_cards","input":{}})],
            "tool_use",
        ));
    }
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "fix_budget", "{summary:?}");
    assert_eq!(summary.open.len(), 1);
}

#[tokio::test]
async fn explicit_cli_review_is_scoped_and_respects_opt_out() {
    let Some(mut fx) = fixture_with_review_limit("explicit_cli_review", Some(0), |settings| {
        settings.review.automatic = None;
    })
    .await
    else {
        return;
    };

    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("a plate").await;
    assert_eq!(fx.end().await.reviews, 1);
    let settings = fx.core.settings_get().await.unwrap();
    assert_eq!(settings.review.automatic, None);
    assert!(!settings.review.on());

    fx.core.reviews_off().await.unwrap();
    designs(&fx.upstream, "toolu_2", &plate("5"), "5 mm.");
    let run = fx.maker_says("5 mm").await;
    assert!(matches!(
        run.review_result().await.unwrap(),
        Some(Step::Waiting {
            why: Waits::Off,
            ..
        })
    ));
    assert_eq!(fx.requests().len(), 5);
}

#[tokio::test]
async fn no_cycle_starts_where_none_can_help() {
    let Some(mut fx) = fixture("no_cycle_starts_where_none_can_help", |settings| {
        settings.review.automatic = None;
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
    let run = fx.maker_says("a plate").await;
    assert_eq!(why(fx.step().await), Waits::Off);
    assert_eq!(why(run.review_result().await.unwrap().unwrap()), Waits::Off);
    // A reviewer whose key is missing.
    let mut settings = fx.core.settings_get().await.unwrap();
    settings.review.automatic = Some(true);
    settings.review.provider = Some(ProviderSettings {
        kind: ProviderKind::Openai,
        model: "gpt-x".to_owned(),
    });
    fx.core.settings_set(settings).await.unwrap();
    designs(&fx.upstream, "toolu_2", &plate("5"), "5 mm.");
    fx.maker_says("5 mm").await;
    assert_eq!(why(fx.step().await), Waits::NoKey);
    assert!(fx.core.review_cycle_of(&fx.project).is_none());
    assert_eq!(fx.requests().len(), 4, "no review was asked for");

    // A failed check can be saved on the first draft, before a good version
    // exists. Limit the builder to one attempt so the failure reaches review.
    let Some(mut fx) = fixture("no_cycle_for_failed_checks", |_| {}).await else {
        return;
    };
    designs(&fx.upstream, "toolu_3", &overlapping_plate(), "Two parts.");
    let run = fx.maker_says("Two separate parts. One attempt only.").await;
    assert_eq!(why(fx.step().await), Waits::FailedChecks);
    assert_eq!(
        why(run.review_result().await.unwrap().unwrap()),
        Waits::FailedChecks
    );
    assert!(fx.core.review_cycle_of(&fx.project).is_none());
    // A message that makes no version says nothing at all.
    says(&fx.upstream, "Hello.");
    let run = fx.maker_says("hello").await;
    assert!(run.review_result().await.unwrap().is_none());
    assert!(fx.events.try_recv().is_err() || fx.core.review_cycle_of(&fx.project).is_none());
    assert_eq!(fx.requests().len(), 3, "no review was asked for");
}

/// A script that makes a plate, and no word after it.
fn builds(call: &str, height: &str) -> Reply {
    let code = if height == "overlap" {
        overlapping_plate()
    } else {
        plate(height)
    };
    answer(
        &[
            json!({"type": "tool_use", "id": call, "name": "write_model_code",
                     "input": {"code": code, "note": "n"}}),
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
        [("a", "4", "overlap", (1, 2, 1)), ("b", "5", "6", (3, 4, 4))]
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
                "Hotend rejected the correction in version {made}. The reason was"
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
        fx.upstream
            .queue(builds(&format!("toolu_{ask}2"), "overlap"));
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

/// An answer of the designer that ends at the output limit: the pieces as they came.
fn cut(block: Value, delta: Value) -> Reply {
    let mut events = vec![json!({"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-fable-5-2",
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 1000, "output_tokens": 1}}})];
    events.push(json!({"type": "content_block_start", "index": 0, "content_block": block}));
    events.push(json!({"type": "content_block_delta", "index": 0, "delta": delta}));
    events.push(json!({"type": "content_block_stop", "index": 0}));
    events.push(
        json!({"type": "message_delta", "usage": {"output_tokens": 32000},
                       "delta": {"stop_reason": "max_tokens", "stop_sequence": null}}),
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

/// Half a tool call: the script breaks off in the middle of its text.
fn cut_call(call: &str) -> Reply {
    let whole = json!({"code": plate("9"), "note": "n"}).to_string();
    cut(
        json!({"type": "tool_use", "id": call, "name": "write_model_code", "input": {}}),
        json!({"type": "input_json_delta", "partial_json": whole[..whole.len() / 2]}),
    )
}

/// Nothing but thinking, up to the limit.
fn cut_thoughts() -> Reply {
    cut(
        json!({"type": "thinking", "thinking": "", "signature": "s"}),
        json!({"type": "thinking_delta", "thinking": "hmm"}),
    )
}

/// Half a last answer.
fn cut_words(said: &str) -> Reply {
    cut(
        json!({"type": "text", "text": ""}),
        json!({"type": "text_delta", "text": said}),
    )
}

/// An answer of the designer that ends at the output limit ends the cycle with its own words:
/// half a script is never a version, half of the last words is not taken for an answer, and a
/// version made before it is kept or dropped as at every end.
#[tokio::test]
async fn an_answer_cut_at_its_length_ends_the_cycle_and_says_so() {
    let half = format!("1. I made it 5 mm thick. {LOOKED} 2. The rim is");
    // (what happens, the answers, the height of a version made first, requests in all)
    let cases: [(&str, Vec<Reply>, Option<&str>, usize); 5] = [
        // Sent back to the designer twice, then given up.
        (
            "a script",
            vec![cut_call("c1"), cut_call("c2"), cut_call("c3")],
            None,
            6,
        ),
        ("words", vec![cut_words(&half)], None, 4),
        ("thoughts", vec![cut_thoughts()], None, 4),
        (
            "words after a version",
            vec![cut_words(&half)],
            Some("5"),
            6,
        ),
        (
            "words after a worse one",
            vec![cut_words(&half)],
            Some("overlap"),
            6,
        ),
    ];
    for (case, answers, built, requests) in cases {
        let Some(mut fx) = fixture(
            "an_answer_cut_at_its_length_ends_the_cycle_and_says_so",
            |_| {},
        )
        .await
        else {
            return;
        };
        designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
        reviews(&fx.upstream, &[("risk", "Too thin", None)]);
        if let Some(height) = built {
            fx.upstream.queue(builds("toolu_2", height));
        }
        for answer in answers {
            fx.upstream.queue(answer);
        }
        fx.maker_says("a plate").await;
        let summary = fx.end().await;
        let sent = fx.requests().len();
        let versions = fx.store().list_versions(&fx.project).unwrap().len();
        match built {
            Some("overlap") => {
                assert_eq!(summary.end, "worse", "{case}: {summary:?}");
                assert_eq!((fx.current(), versions), (1, 2), "{case}");
            }
            _ => {
                assert_eq!(summary.end, "fix_cut", "{case}: {summary:?}");
                assert_eq!(
                    summary.sentence,
                    "The designer's answer was cut off at its length limit, so the reviewer \
                     stopped."
                );
                let kept = if built.is_some() { 2 } else { 1 };
                assert_eq!((fx.current() as usize, versions), (kept, kept), "{case}");
            }
        }
        // Answered in a version nobody looked at again, or still open.
        let (open, answered) = if built == Some("5") { (0, 1) } else { (1, 0) };
        assert_eq!(
            (summary.open.len(), summary.answered.len()),
            (open, answered),
            "{case}: {summary:?}"
        );
        assert!(sent <= requests, "{case}: {sent} requests");
        assert!(fx.core.review_cycle_of(&fx.project).is_none(), "{case}");
    }
}

/// A provider that refuses the review says why in the cycle's end and in the window, in our
/// words alone: nothing it wrote, no link and nothing like a key.
#[tokio::test]
async fn a_refused_review_is_told_in_one_plain_sentence() {
    const THEIRS: &str = "See https://example.com/billing for sk-ant-invented-0000";
    for (provider, model, name) in [
        (ProviderKind::Anthropic, "claude-fable-5-2", "Anthropic"),
        (ProviderKind::Google, "gemini-4-neon", "Google"),
    ] {
        let Some(mut fx) = fixture(
            "a_refused_review_is_told_in_one_plain_sentence",
            |settings| {
                settings.review.provider = Some(ProviderSettings {
                    kind: provider,
                    model: model.into(),
                });
            },
        )
        .await
        else {
            return;
        };
        fx.core
            .provider_key_set(provider, KEY.to_owned())
            .await
            .unwrap();
        for (index, (status, says)) in [
            (401, "did not accept the key"),
            (
                402,
                "the credit or the billing of the key does not cover it",
            ),
            (403, "the key may not use this model"),
            (404, "does not know this model for the key"),
            (
                429,
                "the plan, the quota or the rate limit of the key does not cover it",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let height = format!("{}", 4 + index);
            designs(
                &fx.upstream,
                &format!("t{index}"),
                &plate(&height),
                "A plate.",
            );
            // Anthropic's library asks again twice after a 429, a limit that may pass.
            let asked = if (provider, status) == (ProviderKind::Anthropic, 429) {
                3
            } else {
                1
            };
            for _ in 0..asked {
                fx.upstream.queue(Reply {
                    status,
                    content_type: "application/json",
                    chunks: vec![
                        json!({"type": "error", "error": {"type": "e", "code": status,
                           "status": "E", "message": THEIRS}})
                        .to_string()
                        .into_bytes(),
                    ],
                });
            }
            let before = fx.requests().len();
            fx.maker_says("a plate").await;
            let summary = fx.end().await;
            assert_eq!(summary.end, "review_failed", "{summary:?}");
            let start = format!("The review got no answer: {name} ");
            assert!(summary.sentence.starts_with(&start), "{summary:?}");
            assert!(summary.sentence.contains(says), "{status}: {summary:?}");
            assert_eq!(fx.requests().len(), before + 2 + asked, "{status}");
            let told: String = fx.transcript().iter().map(|e| e.text.clone()).collect();
            let stored = crate::review::stored(&fx.store(), &fx.project, fx.current())
                .unwrap()
                .unwrap();
            assert_eq!(stored.status, Some(status));
            let kept = serde_json::to_string(&stored).unwrap();
            let lines = crate::review::DesignReview::of(&stored, None).lines;
            assert_eq!(lines[1], summary.sentence);
            for theirs in ["example.com", "sk-ant-"] {
                assert!(!told.contains(theirs) && !kept.contains(theirs), "{status}");
            }
        }
    }
}

/// A doubt the designer answered in a new version is not told as still open while nobody looked
/// at that version, and does not vanish when the next look fails.
#[tokio::test]
async fn a_doubt_answered_and_not_looked_at_again_is_told_apart() {
    let Some(mut fx) = fixture(
        "a_doubt_answered_and_not_looked_at_again_is_told_apart",
        |_| {},
    )
    .await
    else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate.");
    reviews(&fx.upstream, &[("risk", "Too thin", None)]);
    designs(
        &fx.upstream,
        "toolu_2",
        &plate("5"),
        "I made it 5 mm thick.",
    );
    fx.upstream.queue(Reply {
        status: 500,
        content_type: "application/json",
        chunks: vec![
            br#"{"type": "error", "error": {"type": "api_error", "message": "no"}}"#.to_vec(),
        ],
    });
    fx.maker_says("a plate").await;
    let summary = fx.end().await;
    assert_eq!(summary.end, "review_failed", "{summary:?}");
    assert_eq!((summary.to, fx.current()), (2, 2));
    assert!(summary.open.is_empty(), "{summary:?}");
    assert_eq!(summary.answered.len(), 1, "{summary:?}");
    assert!(
        summary
            .text()
            .contains("The designer answered these in version 2; nobody has looked at them again:\n- general: \"Too thin\""),
        "{}",
        summary.text()
    );
}

/// Exercise the real agent process and the Rust gateway with prerecorded responses.
/// A maker lock is checked before the first version, survives a new message, and
/// accepts a specific correction. Neither a bad preview nor a failed edit is saved.
#[tokio::test]
async fn an_omitted_drive_check_gets_one_designer_repair_with_review_off() {
    let Some(fx) = fixture("omitted_drive_check", |s| s.review.automatic = Some(false)).await
    else {
        return;
    };
    // No CONTRACT or motion declaration, and no dimensions from the maker.
    // Only the assembled shapes can distinguish these two versions.
    let loose = crate::purpose::with_test_use(
        r#"
from build123d import Box, Cylinder, Pos
PARAMS = {}
def build(p, ctx):
    pin = Cylinder(4, 16) - Pos(9,0,0)*Box(12,24,26)
    bore = Cylinder(4.1, 12)
    return {"pin":pin, "knob":Cylinder(10, 8) - bore}
"#,
    );
    let keyed = loose.replace(
        "bore = Cylinder(4.1, 12)",
        "bore = Cylinder(4.1, 12) - Pos(9.1,0,0)*Box(12,24,26)",
    );
    designs(
        &fx.upstream,
        "toolu_first",
        &loose,
        "The parts are aligned.",
    );
    designs(
        &fx.upstream,
        "toolu_second",
        &keyed,
        "I keyed the mating face.",
    );
    fx.maker_says("Make a knob that turns the shaft.").await;
    assert_eq!(fx.current(), 2);
    let requests = fx.requests();
    assert_eq!(requests.len(), 4);
    assert!(
        requests[2]
            .to_string()
            .contains("repair only the mating feature")
    );
    for (n, met) in [(1, false), (2, true)] {
        let v = fx.core.version_get(&fx.project, n).await.unwrap();
        let probe = v
            .result
            .checks
            .iter()
            .find(|c| c.id == "fit_pairs" && c.data["kind"] == "functional_probe")
            .unwrap();
        assert_eq!(probe.data["met"], met);
        assert_eq!(probe.data["actionable"], !met);
    }
    // A local settings change must not lose an inferred functional requirement.
    let rebuilt = fx.core.version_rebuild(&fx.project, None, 2).await.unwrap();
    assert!(rebuilt.result.checks.iter().any(|row| {
        row.id == "fit_pairs"
            && row.data["kind"] == "functional_probe"
            && row.data["behavior"] == "drive"
            && row.data["met"] == true
    }));
    assert_eq!(fx.requests().len(), 4);
}

#[tokio::test]
async fn maker_dimensions_survive_new_messages_and_failed_drafts() {
    let Some(fx) = fixture(
        "maker_dimensions_survive_new_messages_and_failed_drafts",
        |s| s.review.automatic = Some(false),
    )
    .await
    else {
        return;
    };
    says(&fx.upstream, "Which shape should the base have?");
    fx.maker_says("lock height = 4 mm").await;
    let build = |h| plate(h).replace("\"style\"", "\"measured\"");
    designs(
        &fx.upstream,
        "toolu_wrong",
        &build("3"),
        "Here is the plate.",
    );
    designs(
        &fx.upstream,
        "toolu_fixed",
        &build("4"),
        "Corrected the plate.",
    );
    fx.maker_says("Make the plate.").await;
    assert_eq!(fx.current(), 1);
    assert_eq!(
        fx.core
            .version_get(&fx.project, 1)
            .await
            .unwrap()
            .result
            .params["height"],
        4.0
    );
    assert!(
        fx.requests()
            .iter()
            .any(|request| request.to_string().contains("design_conflict"))
    );
    designs(
        &fx.upstream,
        "toolu_other",
        &build("5"),
        "Should I change the measured height?",
    );
    fx.maker_says("Keep its thickness. Change only the corner styling.")
        .await;
    assert_eq!(fx.current(), 1);
    designs(
        &fx.upstream,
        "toolu_change",
        &build("7"),
        "I changed the height.",
    );
    fx.maker_says("Set height to 7 mm").await;
    assert_eq!(fx.current(), 2);
    assert_eq!(
        fx.core
            .version_get(&fx.project, 2)
            .await
            .unwrap()
            .result
            .params["height"],
        7.0
    );
}

#[tokio::test]
async fn automatic_review_shares_the_designers_message_limit() {
    let Some(mut fx) = fixture(
        "automatic_review_shares_the_designers_message_limit",
        |settings| {
            settings.max_message_requests = Some(2);
        },
    )
    .await
    else {
        return;
    };
    designs(&fx.upstream, "toolu_plate", &plate("4"), "A plate.");
    fx.maker_says("make a plate").await;
    let summary = fx.end().await;
    assert_eq!(fx.requests().len(), 2);
    assert_eq!(summary.end, "review_failed", "{summary:?}");
    assert!(summary.sentence.contains("message budget"), "{summary:?}");
    assert_eq!(fx.current(), 1);
}

#[tokio::test]
async fn final_answer_is_separate_from_print_notices_and_bound_to_the_design() {
    let Some(mut fx) = fixture("final_answer_with_print_hold", |_| {}).await else {
        return;
    };
    let reply = "```json\n{\"width\":40}\n```";
    says(&fx.upstream, reply);
    let first = fx
        .maker_says("Give me a dimension.")
        .await
        .completion()
        .await
        .unwrap();
    assert!(first.review.is_none());
    assert_eq!(first.answer_for(None), Some(reply));
    assert_eq!(first.answer_for(Some(1)), None);

    fx.upstream.queue(answer(
        &[
            json!({"type": "text", "text": "Checking the plate."}),
            json!({"type": "tool_use", "id": "toolu_plate", "name": "write_model_code",
                   "input": {"code": plate("0.3"), "note": "n"}}),
        ],
        "tool_use",
    ));
    let body = format!("{LOOKED}\n{reply}");
    says(&fx.upstream, &body);
    reviews(&fx.upstream, &[]);
    let run = fx.maker_says("Draw a 40 by 30 by 0.3 mm plate.").await;
    let id = run.run_id.clone();
    let result = run.completion().await.unwrap();
    assert_eq!(fx.end().await.end, "nothing_more");
    assert_eq!(result.answer_version(), Some(1));
    assert_eq!(result.answer_for(Some(fx.current())), Some(body.as_str()));
    assert_eq!(result.answer_for(None), None);
    assert!(fx.transcript().iter().any(|line| {
        line.run_id == id
            && line.role == "assistant"
            && line.text.contains("Checking the plate.")
            && line.text.contains(&body)
            && line
                .text
                .ends_with("Printer checks block printing the saved version.")
    }));
}

/// A valid master CAD model stays at its requested scale. A profile hold
/// must allow a reviewer to inspect and correct it, but never grant a slice.
#[tokio::test]
async fn printer_limits_allow_design_review_and_still_block_slicing() {
    let Some(mut fx) = fixture("printer_limits_allow_design_review", |_| {}).await else {
        return;
    };
    designs(&fx.upstream, "toolu_plate", &plate("0.3"), "Thin plate.");
    reviews(
        &fx.upstream,
        &[("missing", "Restore the specified length.", None)],
    );
    let large = plate("0.3").replace("Box(40,", "Box(600,");
    designs(&fx.upstream, "toolu_length", &large, "Length restored.");
    reviews(&fx.upstream, &[]);
    let run = fx
        .maker_says("Draw a 600 by 30 by 0.3 mm plate. Keep its scale.")
        .await;
    let summary = fx.end().await;
    let result = run.completion().await.unwrap();
    assert_eq!(result.answer_version(), Some(1));
    // No pairing of the stale 40 mm reply or the correction's prose with the new model.
    assert_eq!(result.answer_for(Some(fx.current())), None);
    assert_eq!(
        (summary.end.as_str(), summary.reviews, summary.fixes),
        ("nothing_more", 2, 1),
        "{summary:?}"
    );
    assert_eq!(fx.current(), 2);
    let version = fx.core.version_get(&fx.project, 2).await.unwrap();
    assert_eq!(
        version.result.status,
        crate::engine::EngineStatus::CheckError
    );
    assert!(version.result.design_eligible());
    let part = &version.result.parts[0];
    assert!((part.bbox.max[0] - part.bbox.min[0] - 600.0).abs() < 0.001);
    for id in ["fits_build_volume", "min_wall"] {
        assert!(
            version
                .result
                .checks
                .iter()
                .any(|c| c.id == id && c.status == crate::engine::CheckStatus::Fail)
        );
    }
    let err = fx
        .core
        .slice_run(&fx.project, None, "0.20mm", None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, crate::core::CoreError::Slice(e) if e.code() == "failed_checks"));
    assert!(fx.core.print_jobs(&fx.project).await.unwrap().is_empty());
    // A later change of equipment or layout must never rewrite the master.
    let first = fx.core.version_get(&fx.project, 1).await.unwrap();
    assert!((first.result.parts[0].volume - 40.0 * 30.0 * 0.3).abs() < 0.001);
}

/// A STEP may be valid at an assembly offset beyond the viewing reader's
/// coordinate range. Both the first review and its correction must work.
#[tokio::test]
async fn verified_step_survives_a_viewer_failure_through_two_reviews() {
    let Some(mut fx) = fixture("verified_step_survives_viewer", |_| {}).await else {
        return;
    };
    let offset = |height| plate(height).replace("Box(40,", "Pos(125000, 0, 0) * Box(40,");
    designs(&fx.upstream, "toolu_plate", &offset("4"), "Plate.");
    reviews(
        &fx.upstream,
        &[("missing", "Restore the specified height.", None)],
    );
    designs(
        &fx.upstream,
        "toolu_taller",
        &offset("6"),
        "Height restored.",
    );
    reviews(&fx.upstream, &[]);
    fx.maker_says("Make a 40 by 30 by 6 mm plate in the assembly.")
        .await;
    let summary = fx.end().await;
    assert_eq!(
        (summary.end.as_str(), summary.reviews, summary.fixes),
        ("nothing_more", 2, 1),
        "{summary:?}"
    );
    assert_eq!(fx.current(), 2);
    for number in [1, 2] {
        let version = fx.core.version_get(&fx.project, number).await.unwrap();
        assert!(version.result.design_eligible());
        assert!(
            version
                .result
                .checks
                .iter()
                .any(|row| row.viewer_only_failure())
        );
        assert!(!version.result.is_split_candidate());
    }
    let bodies = fx.requests();
    let reviews: Vec<_> = bodies
        .iter()
        .map(Value::to_string)
        .filter(|body| body.contains("Measured in the verified STEP"))
        .collect();
    assert_eq!(reviews.len(), 2);
    for text in reviews {
        assert!(text.contains("viewing 3MF"));
        assert!(!text.contains("a closed surface in the 3MF file"));
    }
    assert!(fx.core.print_jobs(&fx.project).await.unwrap().is_empty());
}

#[tokio::test]
async fn manual_review_refreshes_incomplete_evidence_and_refuses_mismatched_step() {
    let Some(mut fx) = fixture("manual_review_requires_step", |_| {}).await else {
        return;
    };
    fx.core
        .model_build(&fx.project, None, &plate("4"), BTreeMap::new(), "Plate")
        .await
        .unwrap();
    let dir = fx
        .core
        .data_dir()
        .join("projects")
        .join(&fx.project)
        .join("versions/1");
    let mut row = json!({
        "id":"exported_files", "part":null, "severity":"error", "status":"fail",
        "message":"Comparison incomplete",
        "data":{"could_not_run":true,"formats":{"step":"unverified","threemf":"pass"}}
    });
    let incomplete = dir.join("readback-v2-incomplete.json");
    std::fs::write(&incomplete, row.to_string()).unwrap();
    // A new comparison should run before manual review. It must also
    // notify the window so its existing proof and export menu refresh.
    reviews(&fx.upstream, &[]);
    fx.core
        .review_run(&fx.project, 1, &crate::util::new_id())
        .await
        .unwrap();
    assert!(
        std::iter::from_fn(|| fx.events.try_recv().ok())
            .any(|event| matches!(event, CoreEvent::VersionFiles { version: 1, .. }))
    );
    assert_eq!(fx.requests().len(), 1);

    // A completed mismatch must stop a review before sending any request.
    fx.core
        .model_build(&fx.project, None, &plate("5"), BTreeMap::new(), "Taller")
        .await
        .unwrap();
    row["data"] = json!({"formats":{"step":"fail","threemf":"pass"}});
    std::fs::write(
        dir.with_file_name("2").join("readback-v2.json"),
        row.to_string(),
    )
    .unwrap();
    let error = fx
        .core
        .review_run(&fx.project, 2, &crate::util::new_id())
        .await
        .unwrap_err();
    assert!(
        matches!(error, CoreError::InvalidInput(ref text) if text.contains("verified STEP")),
        "{error}"
    );
    assert_eq!(fx.requests().len(), 1);
}

/// The central cuts miss both blind pockets. Looking at the correct cut
/// from the exterior also hides both, so inspect the actual reviewer PNG.
#[tokio::test]
async fn review_sections_reveal_two_off_centre_blind_pockets() {
    use base64::Engine as _;
    let Some(mut fx) = fixture("off_centre_pockets", |_| {}).await else {
        return;
    };
    let code = plate("10").replace(
        "Align.MIN))}",
        "Align.MIN)) - Pos(8, -7, 8)*Cylinder(3, 8) - Pos(8, 7, 8)*Cylinder(3, 8)}",
    );
    designs(&fx.upstream, "toolu_1", &code, "Two blind pockets.");
    reviews(&fx.upstream, &[]);
    fx.maker_says("A plate with two blind pockets on the right.")
        .await;
    let summary = fx.end().await;
    assert_eq!((summary.reviews, summary.fixes), (1, 0), "{summary:?}");
    let sent = fx.requests();
    let blocks = sent[2]["messages"][0]["content"].as_array().unwrap();
    assert!(
        blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("section XZ at Y=0 mm (front), section YZ at X=8 mm (right)")
    );
    let sections: Vec<_> = blocks
        .windows(2)
        .filter(|pair| {
            pair[0]["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("Picture: section "))
        })
        .collect();
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[1][0]["text"], "Picture: section YZ");
    let image = &sections[1][1]["source"];
    assert_eq!(image["media_type"], "image/png");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image["data"].as_str().unwrap())
        .unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    // Across the interior, above the pocket floors, both halves must show
    // edges. An uncut side of this plate is uniformly shaded there.
    let middle = pixels
        .chunks_exact(info.line_size)
        .nth(info.height as usize * 2 / 5)
        .unwrap();
    let stride = info.line_size / info.width as usize;
    for half in middle.chunks_exact(info.line_size / 2) {
        let inside = &half[half.len() / 5..half.len() * 4 / 5];
        assert!(
            inside
                .iter()
                .zip(inside.iter().skip(stride))
                .any(|(a, b)| a.abs_diff(*b) > 20),
            "a pocket is hidden"
        );
    }
    let detail = fx
        .core
        .version_get(&fx.project, fx.current())
        .await
        .unwrap();
    assert!(
        fx.core
            .design_review_of(&fx.project, fx.current(), &detail.result, &detail.proven)
            .is_some()
    );
}

/// A displaced bolt pattern changes neither stock dimensions nor total volume.
/// Only the scripted model answers are simulated. All CAD, STEP and preservation
/// checks run in the same workers as a normal automatic review.
#[tokio::test]
async fn off_register_plate_is_repaired_locally_and_measured_again() {
    let Some(mut fx) = fixture("off_register_plate", |_| {}).await else {
        return;
    };
    let code = r#"
from build123d import Box, Cylinder, Pos
PARAMS = {}
CONTRACT = {"name":"Spaced plates","parts":["base","cap"], "requirements":[
    {"kind":"offset","id":"gap","between":["base","cap"],"bounds":["max","min"],
     "axis":"z","value":6,"provenance":"measured"}]}
USE = {"kind":"other","purpose":"Pair of spaced guide plates","characteristics":[
    {"id":"spacing","feature":"gap","part":"cap","what":"Keep six millimetres between plates",
     "proof":{"requirement":"gap"}}]}
def plate(dx):
    return Box(40,30,4) - Pos(-10+dx,4,0)*Cylinder(2,8) - Pos(10+dx,4,0)*Cylinder(2,8)
def upper():
    return Pos(0,0,12)*plate(0.6)
def build(p, ctx):
    return {"base":Pos(0,0,2)*plate(0), "cap":upper()}
"#;
    designs(&fx.upstream, "toolu_1", code, "Spaced plates.");
    reviews(
        &fx.upstream,
        &[("contradiction", "Cap bores shifted 0.6 mm along X.", None)],
    );
    for (id, name, input) in [
        ("toolu_2", "list_features", json!({})),
        (
            "toolu_3",
            "edit_features",
            json!({"version":1,"preserve_parts":["base"],"edits":[
            {"kind":"function","name":"upper","replacement":"def upper():\n    return Pos(0,0,12)*plate(0)"}]}),
        ),
    ] {
        fx.upstream.queue(answer(
            &[json!({"type":"tool_use","id":id,"name":name,"input":input})],
            "tool_use",
        ));
    }
    says(
        &fx.upstream,
        &format!("I aligned the cap holes and preserved the base. {LOOKED}"),
    );
    reviews(&fx.upstream, &[]);
    fx.maker_says("Two 40 by 30 by 4 mm guide plates with a 6 mm gap. Align both pairs of 4 mm through holes.").await;
    let summary = fx.end().await;
    assert_eq!(
        (
            summary.end.as_str(),
            summary.reviews,
            summary.fixes,
            summary.to
        ),
        ("nothing_more", 2, 1, 2),
        "{summary:?}"
    );
    let requests = fx.requests();
    assert_eq!(requests.len(), 7);
    let evidence = |i: usize| {
        requests[i]["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
    };
    assert!(
        evidence(2).contains("Largest centre shift") && evidence(2).contains("distance 0.6"),
        "{}",
        evidence(2)
    );
    for round in [2, 6] {
        assert!(
            evidence(round).contains("STEP 6, target 6 +/- 0.1, within"),
            "{}",
            evidence(round)
        );
    }
    assert!(
        requests[4]
            .to_string()
            .contains("may affect cap | recheck gap")
    );
    assert!(
        !evidence(6).contains("Largest centre shift"),
        "{}",
        evidence(6)
    );
    let final_version = fx.core.version_get(&fx.project, 2).await.unwrap();
    assert_eq!(final_version.version.origin, "edit_features");
    assert!(
        final_version
            .result
            .checks
            .iter()
            .any(|c| c.id == "preserved_part"
                && c.part.as_deref() == Some("base")
                && c.data["removed_mm3"] == 0.0
                && c.data["added_mm3"] == 0.0)
    );
}
