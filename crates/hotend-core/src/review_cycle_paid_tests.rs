//! One message and its builder and reviewer cycle with the real provider, and the same code on
//! scripted answers.
//!
//! - `one_cycle_with_the_real_provider` makes paid requests. It is `ignore`d by a plain
//!   `cargo test` and runs only with `-- --ignored`, a key in `ANTHROPIC_API_KEY` and
//!   `HOTEND_REAL_PAID=1`; without all three it fails before anything is sent. It proves what
//!   scripted answers cannot: the provider takes the reviewer's request as it is, and a real
//!   reviewer's answer passes the strict reading. Run it with
//!   `HOTEND_REAL_PAID=1 cargo test -p hotend-core --lib one_cycle_with_the_real_provider
//!   -- --ignored --nocapture`.
//! - It adds up what every request cost at [`review::PRICES`], without cache prices, and stops
//!   the cycle once the sum passes [`LIMIT_DOLLARS`]. The sum is known when a request has ended,
//!   so it can pass the limit by that request and by the one that starts before the stop.
//! - The key is read by the core's environment secret store. This file reads the variable
//!   once, to check that the key is in nothing that is printed or stored.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::*;
use crate::agent::RunEvent;
use crate::core::SecretBackend;
use crate::review;
use crate::search::SearchSource;

const KEY_VARIABLE: &str = "ANTHROPIC_API_KEY";
/// A paid run is asked for by a person, not by a key that happens to be in the environment.
const PAID_VARIABLE: &str = "HOTEND_REAL_PAID";
const MODEL: &str = "claude-fable-5-2";
/// The most the paid run may cost before it is stopped.
const LIMIT_DOLLARS: f64 = 6.0;
/// The first message: every size is given, so that there is nothing to ask.
const MESSAGE: &str = "A flat rectangular plate to screw a small sign on a wall: 40 mm wide, \
    30 mm deep and 4 mm thick, with two round through holes of 4.5 mm diameter for 4 mm \
    screws, 24 mm apart, centred on the plate. That is all it needs: ask nothing and build it.";
/// The codes a cycle can end with (`crate::review_cycle::End::code`).
const ENDS: [&str; 17] = [
    "nothing_more",
    "ask_maker",
    "report_only",
    "explained",
    "same_shape",
    "same_doubt",
    "round_limit",
    "worse",
    "stopped",
    "closed",
    "changed",
    "review_failed",
    "fix_failed",
    "fix_cut",
    "fix_budget",
    "time_limit",
    "day_limit",
];

/// The same model in both roles, one round of answers, no web research.
fn settings() -> Settings {
    let mut settings = Settings {
        provider: Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: MODEL.into(),
        }),
        ..Settings::default()
    };
    settings.review.automatic = Some(true);
    settings.review.fix_rounds = 1;
    settings.research.source = SearchSource::Off;
    settings
}

/// Follows one message and its cycle, and keeps the bill.
struct Bill<'a> {
    core: &'a Core,
    project: &'a str,
    limit: f64,
    key: &'a str,
    /// The last running totals of each run of the designer.
    totals: HashMap<String, Value>,
    /// The audit entries of reviews that were counted.
    counted: HashSet<i64>,
    /// Who made each request.
    requests: Vec<&'static str>,
    dollars: f64,
    stopped: bool,
    /// How each review's answer was read.
    outcomes: Vec<String>,
}

impl<'a> Bill<'a> {
    fn new(core: &'a Core, project: &'a str, limit: f64, key: &'a str) -> Self {
        Self {
            core,
            project,
            limit,
            key,
            totals: HashMap::new(),
            counted: HashSet::new(),
            requests: Vec::new(),
            dollars: 0.0,
            stopped: false,
            outcomes: Vec::new(),
        }
    }

    fn say(&self, line: &str) {
        assert!(!line.contains(self.key), "a line holds the key");
        println!("{line}");
    }

    /// Adds what `role` used since `before`, and stops the cycle, or the first answer, when the
    /// sum passed the limit.
    async fn add(&mut self, role: &'static str, usage: &Value, before: &Value, run: &str) {
        let used = |key: &str| {
            usage[key]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(before[key].as_u64().unwrap_or(0))
        };
        let (tokens_in, tokens_out) = (used("input_tokens"), used("output_tokens"));
        if tokens_in + tokens_out > 0 {
            let (_, price_in, price_out) = review::PRICES
                .iter()
                .find(|(name, _, _)| *name == MODEL)
                .unwrap();
            self.dollars +=
                (tokens_in as f64 * price_in + tokens_out as f64 * price_out) / 1_000_000.0;
            self.requests.push(role);
            self.say(&format!(
                "request {}: {role}, {tokens_in} tokens in ({} read from the cache, {} written \
                 to it), {tokens_out} out; ${:.3} so far",
                self.requests.len(),
                used("cache_read_tokens"),
                used("cache_write_tokens"),
                self.dollars
            ));
        }
        if self.dollars > self.limit && !self.stopped {
            self.stopped = true;
            let id = self
                .core
                .review_cycle_of(self.project)
                .map_or_else(|| run.to_owned(), |cycle| cycle.cycle_id);
            let found = self.core.run_cancel(&id).await;
            self.say(&format!(
                "the sum passed ${:.2}: stopped (found: {found})",
                self.limit
            ));
        }
    }

    /// Counts the reviews that ended since the last call, and says how they were read.
    async fn count_reviews(&mut self) {
        let entries = self.core.audit_log(Some(self.project), 1000).await.unwrap();
        for entry in entries.iter().rev() {
            if entry.kind != review::AUDIT_KIND || !self.counted.insert(entry.id) {
                continue;
            }
            self.say(&format!(
                "review of {}: read as {}, verdict {}, findings {}",
                entry.name, entry.outcome, entry.detail["verdict"], entry.detail["findings"]
            ));
            self.outcomes.push(entry.outcome.clone());
            self.add("reviewer", &entry.detail["usage"], &Value::Null, "")
                .await;
        }
    }

    /// Sends the message and follows the cycle to its end; `None` when none started.
    async fn follow(&mut self) -> Option<Summary> {
        let mut events = self.core.events();
        let mut run = self
            .core
            .message_send(self.project, None, MESSAGE)
            .await
            .unwrap();
        let first = run.run_id.clone();
        tokio::spawn(async move { while run.next().await.is_some() {} });
        // Longer than a cycle may take; short once the first answer ended without one.
        let mut until = tokio::time::Instant::now() + Duration::from_secs(75 * 60);
        let mut started = false;
        loop {
            let event = match tokio::time::timeout_at(until, events.recv()).await {
                Ok(Ok(event)) => event,
                // The totals are running ones: the next event makes up for a lost one.
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(error)) => panic!("{error}"),
                Err(_) => {
                    self.say("no cycle started, or it did not end");
                    return None;
                }
            };
            match event {
                CoreEvent::Run {
                    run_id,
                    event: RunEvent::Agent { event },
                    ..
                } if event["type"] == "usage" => {
                    let before = self.totals.insert(run_id.clone(), event.clone());
                    let before = before.unwrap_or(Value::Null);
                    self.add("designer", &event, &before, &run_id).await;
                }
                CoreEvent::Run { run_id, event, .. }
                    if !matches!(event, RunEvent::Agent { .. }) =>
                {
                    self.say(&format!("an answer of the designer ended: {event:?}"));
                    if run_id == first && !started {
                        until = tokio::time::Instant::now() + Duration::from_secs(20);
                    }
                }
                CoreEvent::ReviewCycle { step, .. } => {
                    if !started {
                        started = true;
                        until = tokio::time::Instant::now() + Duration::from_secs(60 * 60);
                    }
                    self.count_reviews().await;
                    match step {
                        Step::Ended { summary } => {
                            self.say(&format!("end: {}\n{}", summary.end, summary.text()));
                            self.say(&format!(
                                "{} requests, ${:.3} at the list prices, without cache prices",
                                self.requests.len(),
                                self.dollars
                            ));
                            return Some(*summary);
                        }
                        Step::Waiting { line, .. } => {
                            self.say(&format!("no review: {line}"));
                            return None;
                        }
                        step => self.say(&format!("step: {step:?}")),
                    }
                }
                _ => {}
            }
        }
    }
}

/// The key is in no file below `dir`.
fn assert_no_key(dir: &Path, key: &str) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            assert_no_key(&path, key);
        } else if let Ok(bytes) = std::fs::read(&path) {
            assert!(
                !bytes.windows(key.len()).any(|part| part == key.as_bytes()),
                "{} holds the key",
                path.display()
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes paid requests with ANTHROPIC_API_KEY; run by a person, with `-- --ignored`"]
async fn one_cycle_with_the_real_provider() {
    let test = "one_cycle_with_the_real_provider";
    let paid = std::env::var(PAID_VARIABLE).is_ok_and(|value| value == "1");
    let key = match std::env::var(KEY_VARIABLE) {
        Ok(key) if paid && !key.trim().is_empty() => key.trim().to_owned(),
        _ => panic!(
            "{test} did not run: it makes paid requests for up to about {LIMIT_DOLLARS} dollars, \
             and needs {PAID_VARIABLE}=1 and {KEY_VARIABLE}"
        ),
    };
    let runtime = sandboxed_python(test)
        .await
        .unwrap_or_else(|| panic!("{test} did not run: the sandbox is not usable here"));
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().to_path_buf()),
        runtime: Some(runtime),
        // The key stays where it is: the core reads it when it sends a request.
        secrets: SecretBackend::Environment,
        review_cycle: true,
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    core.settings_set(settings()).await.unwrap();
    let project = core.project_create("plate").await.unwrap().id;

    let mut bill = Bill::new(&core, &project, LIMIT_DOLLARS, &key);
    let summary = bill.follow().await;
    let outcomes = std::mem::take(&mut bill.outcomes);
    drop(core);
    assert_no_key(tmp.path(), &key);

    // Everything else is for reading.
    let summary = summary.expect("no cycle ran to its end; the lines above say why");
    assert!(ENDS.contains(&summary.end.as_str()), "{}", summary.end);
    assert!(
        !outcomes.iter().any(|outcome| outcome == "unreadable"),
        "the strict reading refused an answer of the reviewer: {outcomes:?}"
    );
}

/// The paid run's code on scripted answers: every request is counted once, by its role, at the
/// table's prices.
#[tokio::test]
async fn the_paid_run_counts_every_request_of_a_cycle() {
    let test = "the_paid_run_counts_every_request_of_a_cycle";
    let Some(fx) = fixture(test, |all| *all = settings()).await else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate 4 mm high.");
    reviews(&fx.upstream, &[("risk", "The plate is thin.", None)]);
    designs(&fx.upstream, "toolu_2", &plate("6"), "I made it 6 mm high.");
    reviews(&fx.upstream, &[]);
    let mut bill = Bill::new(&fx.core, &fx.project, LIMIT_DOLLARS, KEY);
    let summary = bill.follow().await.unwrap();
    assert_eq!(summary.end, "nothing_more", "{summary:?}");
    assert_eq!(
        bill.requests,
        [
            "designer", "designer", "reviewer", "designer", "designer", "reviewer"
        ]
    );
    assert_eq!(fx.requests().len(), 6);
    assert_eq!(bill.outcomes, ["ok", "ok"]);
    assert!(!bill.stopped);
    // Each scripted answer: 1,000 tokens in at 8 dollars and 100 out at 40 dollars a million.
    assert!((bill.dollars - 0.072).abs() < 1e-9, "{}", bill.dollars);
    // The chat's summary is of the cycle alone: without the two requests of the first answer.
    assert_eq!(summary.cents, Some(5));
    assert!(ENDS.contains(&summary.end.as_str()));
}

/// The stop at the limit, forced: the review takes the sum past it, so the designer's answer
/// to it is stopped while the provider still holds its request, and nothing more is sent.
#[tokio::test]
async fn the_paid_run_stops_when_the_sum_passes_its_limit() {
    let test = "the_paid_run_stops_when_the_sum_passes_its_limit";
    let Some(fx) = fixture(test, |all| *all = settings()).await else {
        return;
    };
    designs(&fx.upstream, "toolu_1", &plate("4"), "A plate 4 mm high.");
    reviews(&fx.upstream, &[("risk", "The plate is thin.", None)]);
    fx.upstream.queue_stall_after_replies();
    let mut bill = Bill::new(&fx.core, &fx.project, 0.03, KEY);
    let summary = bill.follow().await.unwrap();
    assert!(bill.stopped);
    assert_eq!(summary.end, "stopped", "{summary:?}");
    assert_eq!(bill.requests, ["designer", "designer", "reviewer"]);
    assert!((bill.dollars - 0.036).abs() < 1e-9, "{}", bill.dollars);
    assert!(fx.requests().len() <= 4);
    assert_eq!((summary.from, summary.to), (1, 1));
    assert!(fx.core.review_cycle_of(&fx.project).is_none());
}
