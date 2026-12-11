//! The builder and reviewer cycle on the core ([`crate::review_cycle`]).
//!
//! Guarantees:
//! - One cycle per project, in the chat whose message made the version. It is listed before that
//!   message's run leaves the list of runs, so no message can slip in between: a message, a new
//!   chat or a change of chat is answered as during a run until the cycle ends.
//! - It starts only after a message of the maker that ended normally with a new version without
//!   a failed check; never after a slider, an edit, a revert or a message it sent itself.
//! - The designer's runs it starts have no web research and only the tools of
//!   [`crate::gateway::tools::FIX_TOOLS`]; their message is kept under the transcript role
//!   `reviewer`, never as the maker's words.
//! - Stopping it (`run_cancel` with its id) stops the review or the designer's run in progress
//!   and keeps the chat's current version. A version made by anyone else meanwhile ends it.
//! - Its start and its end are in the audit. Nothing resumes it: a cycle that was open when
//!   Hotend closed is marked as closed at the next start.

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};
use tokio::sync::watch;

use super::{Core, Inner, Voice};
use crate::agent::{RunEvent, StopReason};
use crate::engine::CheckResult;
use crate::printing::CoreEvent;
use crate::review::{self, EarlierRound, Finding};
use crate::review_cycle::{
    self as cycle, ANNOUNCED_KEY, ANNOUNCEMENT, CYCLE_KIND, End, FIX_START_KIND, ROLE_NOTE, Split,
    Step, Summary, Waits,
};
use crate::store::NewAudit;
use crate::util::{new_id, now_ms};

/// A cycle in progress.
pub(super) struct ActiveCycle {
    project_id: String,
    chat_id: String,
    stop: watch::Sender<bool>,
    /// The maker changed the design (a size, a script, a revert) since it started.
    touched: bool,
    /// What it is doing now, for a window that opens the project meanwhile.
    step: Option<Step>,
}

/// A cycle that is listed and can start.
pub(super) struct NewCycle {
    id: String,
    project_id: String,
    chat_id: String,
    version: u32,
    stop: watch::Receiver<bool>,
}

/// Takes the cycle off the list when it ends, on every path.
struct Listed<'a> {
    inner: &'a Inner,
    id: String,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.inner.cycles().remove(&self.id);
    }
}

/// What stands between two steps of a cycle.
struct State {
    version: u32,
    checks: Vec<CheckResult>,
    earlier: Vec<EarlierRound>,
    questions: Vec<Finding>,
    open: Vec<Finding>,
    summary: Summary,
}

/// How a designer's run of a cycle ended.
enum Fixed {
    Done { said: String },
    Stopped,
    Failed,
}

impl Inner {
    pub(super) fn cycles(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, ActiveCycle>> {
        self.cycles.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The chat of the cycle in progress in a project.
    pub(super) fn cycling(&self, project_id: &str) -> Option<String> {
        self.cycles()
            .values()
            .find(|cycle| cycle.project_id == project_id)
            .map(|cycle| cycle.chat_id.clone())
    }

    /// Tells the cycle in progress in a project that the maker changes the design: it ends
    /// after the step it is in, and takes nothing back.
    pub(super) fn touch_cycle(&self, project_id: &str) {
        for cycle in self.cycles().values_mut() {
            cycle.touched |= cycle.project_id == project_id;
        }
    }

    /// Stops the cycle `id`; false when there is none.
    pub(super) fn stop_cycle(&self, id: &str) -> bool {
        self.cycles().get(id).is_some_and(|cycle| {
            cycle.stop.send_replace(true);
            true
        })
    }

    /// After a message of the maker that ended normally: lists a cycle for the chat's version
    /// when the message made one (`before` is the version the chat had when it was sent) and a
    /// reviewer can look at it, or says why none does. Called before the message's run leaves
    /// the list of runs.
    pub(super) fn cycle_after(
        &self,
        project_id: &str,
        chat_id: &str,
        before: Option<u32>,
    ) -> Option<NewCycle> {
        if !self.review_cycle {
            return None;
        }
        let version = self.modeler.current_version(project_id, chat_id).ok()?;
        if before.is_some_and(|before| version.number <= before) {
            return None;
        }
        let settings = self.modeler.settings().ok()?;
        let detail = self
            .modeler
            .version_detail(project_id, version.number)
            .ok()?;
        let waits = if !settings.review.on() {
            Some(Waits::Off)
        } else if review::reviewer(&settings).is_none() {
            Some(Waits::NoReviewer)
        } else if cycle::fails(&detail.result.checks) {
            Some(Waits::FailedChecks)
        } else {
            None
        };
        let id = new_id();
        if let Some(why) = waits {
            self.cycle_step(project_id, chat_id, &id, waiting(why));
            return None;
        }
        let (stop, stopped) = watch::channel(false);
        self.cycles().insert(
            id.clone(),
            ActiveCycle {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
                stop,
                touched: false,
                step: None,
            },
        );
        Some(NewCycle {
            id,
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            version: version.number,
            stop: stopped,
        })
    }

    /// Says where a cycle is, and keeps it for a window that asks later.
    fn cycle_step(&self, project_id: &str, chat_id: &str, id: &str, step: Step) {
        if let Some(cycle) = self.cycles().get_mut(id) {
            cycle.step = Some(step.clone());
        }
        let _ = self.events.send(CoreEvent::ReviewCycle {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            cycle_id: id.to_owned(),
            step,
        });
    }

    /// Marks the cycles that were open when Hotend closed, with a line in their chats.
    pub(super) fn close_open_cycles(&self) {
        for entry in self.store.open_runs_of(CYCLE_KIND).unwrap_or_default() {
            let (Some(project), Some(run)) = (&entry.project_id, &entry.run_id) else {
                continue;
            };
            let _ = self.store.audit(NewAudit {
                kind: CYCLE_KIND,
                name: "cycle".to_owned(),
                project_id: Some(project.clone()),
                run_id: Some(run.clone()),
                outcome: End::Closed.code().to_owned(),
                detail: json!({"chat": entry.detail["chat"]}),
                ..NewAudit::default()
            });
            if let Some(chat) = entry.detail["chat"].as_str() {
                let _ = self.store.append_chat_transcript(
                    project,
                    chat,
                    run,
                    ROLE_NOTE,
                    &End::Closed.sentence(),
                );
            }
        }
    }
}

fn waiting(why: Waits) -> Step {
    Step::Waiting {
        why,
        line: why.line().to_owned(),
    }
}

/// Resolves when the maker stops the cycle.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|stop| *stop).await.is_err() {
        // The list entry is gone with its sender: nobody can stop it any more.
        std::future::pending::<()>().await;
    }
}

impl Core {
    /// The cycle in progress in a project: its id, its chat and where it is.
    pub fn review_cycle_of(&self, project_id: &str) -> Option<(String, String, Option<Step>)> {
        self.inner
            .cycles()
            .iter()
            .find(|(_, cycle)| cycle.project_id == project_id)
            .map(|(id, cycle)| (id.clone(), cycle.chat_id.clone(), cycle.step.clone()))
    }

    /// Runs a listed cycle to its end. Boxed, because a step of it sends a message, whose run
    /// may start a cycle.
    pub(super) fn run_cycle(self, new: NewCycle) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move { self.cycle(new).await })
    }

    async fn cycle(&self, mut new: NewCycle) {
        let inner = &self.inner;
        let listed = Listed {
            inner,
            id: new.id.clone(),
        };
        let Ok(detail) = inner.modeler.version_detail(&new.project_id, new.version) else {
            return;
        };
        let mut checks = detail.result.checks;
        let files = tokio::select! {
            biased;
            () = stopped(&mut new.stop) => return,
            files = self.files_row(&new.project_id, new.version) => files,
        };
        checks.extend(files);
        if cycle::fails(&checks) {
            let step = waiting(Waits::FailedFiles);
            inner.cycle_step(&new.project_id, &new.chat_id, &new.id, step);
            return;
        }
        // The key is asked for here: the key store may take a moment, and the message's run
        // has already ended for the maker.
        let key = match inner.modeler.settings() {
            Ok(settings) => match review::reviewer(&settings) {
                Some(reviewer) => self.provider_key_status(reviewer.kind).await,
                None => Ok(false),
            },
            Err(error) => Err(error.into()),
        };
        if !matches!(key, Ok(true)) {
            inner.cycle_step(
                &new.project_id,
                &new.chat_id,
                &new.id,
                waiting(Waits::NoKey),
            );
            return;
        }
        self.cycle_audit(&new, "started", json!({"version": new.version}));
        self.announce(&new);
        let mut state = State {
            version: new.version,
            checks,
            earlier: Vec::new(),
            questions: Vec::new(),
            open: Vec::new(),
            summary: Summary {
                from: new.version,
                ..Summary::default()
            },
        };
        let deadline = tokio::time::Instant::now() + inner.cycle_wall();
        let end = self.rounds(&mut new, &mut state, deadline).await;
        let brief = inner
            .modeler
            .version_detail(&new.project_id, state.version)
            .ok()
            .and_then(|detail| detail.result.use_brief);
        let mut summary = state.summary;
        summary.end = end.code().to_owned();
        summary.sentence = end.sentence();
        summary.to = inner
            .modeler
            .current_version(&new.project_id, &new.chat_id)
            .map_or(state.version, |version| version.number);
        summary.open = state
            .open
            .iter()
            .map(|finding| review::finding_line(finding, brief.as_deref()))
            .collect();
        summary.questions = state.questions.iter().map(cycle::question_line).collect();
        self.cycle_audit(&new, end.code(), json!(summary));
        let _ = inner.store.append_chat_transcript(
            &new.project_id,
            &new.chat_id,
            &new.id,
            ROLE_NOTE,
            &summary.text(),
        );
        // Off the list before the end is told: a message sent on that news goes.
        drop(listed);
        inner.cycle_step(
            &new.project_id,
            &new.chat_id,
            &new.id,
            Step::Ended { summary },
        );
        inner.read_back_chat(&new.project_id, &new.chat_id);
    }

    /// The row of a version's exported files, read back now when it is not there yet; a window
    /// is told of a new one. `None` when the read-back failed, which says nothing about them.
    async fn files_row(&self, project_id: &str, version: u32) -> Option<CheckResult> {
        if let Some(row) = self.inner.modeler.files_of(project_id, version) {
            return Some(row);
        }
        let row = self.files_read_back(project_id, version).await.ok()?;
        let _ = self.inner.events.send(CoreEvent::VersionFiles {
            project_id: project_id.to_owned(),
            version,
        });
        Some(row)
    }

    /// The line that says the reviewer is on, in the chat of the first cycle of this
    /// installation.
    fn announce(&self, new: &NewCycle) {
        let store = &self.inner.store;
        if !matches!(store.setting(ANNOUNCED_KEY), Ok(None)) {
            return;
        }
        if store
            .append_chat_transcript(
                &new.project_id,
                &new.chat_id,
                &new.id,
                ROLE_NOTE,
                ANNOUNCEMENT,
            )
            .is_ok()
        {
            let _ = store.set_setting(ANNOUNCED_KEY, &json!(now_ms()));
        }
    }

    fn cycle_audit(&self, new: &NewCycle, outcome: &str, mut detail: Value) {
        detail["chat"] = json!(new.chat_id);
        let _ = self.inner.store.audit(NewAudit {
            kind: CYCLE_KIND,
            name: "cycle".to_owned(),
            project_id: Some(new.project_id.clone()),
            run_id: Some(new.id.clone()),
            outcome: outcome.to_owned(),
            detail,
            ..NewAudit::default()
        });
    }

    /// The rounds of a cycle: a review, then the designer's answer, and again.
    async fn rounds(
        &self,
        new: &mut NewCycle,
        state: &mut State,
        deadline: tokio::time::Instant,
    ) -> End {
        let inner = &self.inner;
        let rounds = match inner.modeler.settings() {
            Ok(settings) => settings.review.fix_rounds,
            Err(_) => 0,
        };
        let mut round = 1;
        loop {
            // ---- the reviewer looks -------------------------------------------------------
            if let Some(end) = self.changed(new, state) {
                return end;
            }
            inner.cycle_step(
                &new.project_id,
                &new.chat_id,
                &new.id,
                Step::Reviewing {
                    version: state.version,
                    round,
                    rounds,
                },
            );
            let now = now_ms();
            let started = inner
                .store
                .audit_times(review::START_KIND, now - review::DAY_MS)
                .unwrap_or_default();
            if let Err(why) = review::ceiling(&started, now) {
                return End::DayLimit(why);
            }
            let run = new_id();
            let reviewed = tokio::select! {
                biased;
                // Dropping the review ends its request and its agent.
                () = stopped(&mut new.stop) => return End::Stopped,
                () = tokio::time::sleep_until(deadline) => return End::TimeLimit,
                reviewed = self.review_version(
                    &new.project_id, state.version, &run, &state.earlier, true,
                ) => reviewed,
            };
            let (record, brief) = match reviewed {
                Ok(reviewed) => reviewed,
                Err(_) => {
                    return End::ReviewFailed(
                        "The review could not be made, so the reviewer stopped.".to_owned(),
                    );
                }
            };
            count_tokens(&mut state.summary, &record.usage);
            if let Some(sentence) = review::outcome_sentence(&record.outcome) {
                return End::ReviewFailed(sentence.to_owned());
            }
            state.summary.reviews += 1;
            let Split { fix, again, goals } = cycle::split(&record.findings, &state.earlier);
            state.summary.found += fix.len();
            cycle::add_questions(&mut state.questions, goals);
            state.open = fix.iter().chain(&again).cloned().collect();
            if fix.is_empty() {
                return if !again.is_empty() {
                    End::SameDoubt
                } else if state.questions.is_empty() {
                    End::NothingMore
                } else {
                    End::AskMaker
                };
            }
            if rounds == 0 {
                return End::ReportOnly;
            }
            if round > rounds {
                return End::RoundLimit(rounds);
            }

            // ---- the designer answers -----------------------------------------------------
            if let Some(end) = self.changed(new, state) {
                return end;
            }
            let now = now_ms();
            let started = inner
                .store
                .audit_times(FIX_START_KIND, now - review::DAY_MS)
                .unwrap_or_default();
            if let Err(why) = cycle::fix_ceiling(&started, now) {
                return End::DayLimit(why);
            }
            let message = cycle::fix_message(state.version, &fix, brief.as_deref());
            let fixed = self
                .fix(new, state, &message, (round, rounds), fix.len(), deadline)
                .await;
            let current = match inner.modeler.current_version(&new.project_id, &new.chat_id) {
                Ok(version) => version.number,
                Err(_) => return End::FixFailed,
            };
            if self.touched(new) && !matches!(fixed, Fixed::Stopped) {
                return End::Changed;
            }
            let said = match fixed {
                Fixed::Done { said } => said,
                // The chat stays where the maker stopped it.
                Fixed::Stopped => return End::Stopped,
                Fixed::Failed => {
                    let left = self.keep_or_drop(new, state, current).await;
                    return left.unwrap_or(if tokio::time::Instant::now() >= deadline {
                        End::TimeLimit
                    } else {
                        End::FixFailed
                    });
                }
            };
            state.summary.fixes += 1;
            if current == state.version {
                return End::Explained;
            }
            let before = state.version;
            if let Some(end) = self.keep_or_drop(new, state, current).await {
                return end;
            }
            if inner.modeler.same_shape(&new.project_id, before, current) {
                return End::SameShape;
            }
            state.open.clear();
            state.earlier.push(EarlierRound {
                findings: fix,
                answer: said,
            });
            round += 1;
        }
    }

    /// Whether the maker changed the design since the cycle started.
    fn touched(&self, new: &NewCycle) -> bool {
        let cycles = self.inner.cycles();
        cycles.get(&new.id).is_some_and(|cycle| cycle.touched)
    }

    /// Whether somebody else changed the chat's current version since the cycle's last step.
    fn changed(&self, new: &NewCycle, state: &State) -> Option<End> {
        if self.touched(new) {
            return Some(End::Changed);
        }
        let current = self
            .inner
            .modeler
            .current_version(&new.project_id, &new.chat_id)
            .ok()?
            .number;
        (current != state.version).then_some(End::Changed)
    }

    /// Takes the designer's version `current` as the one to go on from, or, when a check fails
    /// in it that did not fail before, puts the chat back and says so.
    async fn keep_or_drop(&self, new: &NewCycle, state: &mut State, current: u32) -> Option<End> {
        if current == state.version {
            return None;
        }
        let modeler = &self.inner.modeler;
        let mut checks = match modeler.version_detail(&new.project_id, current) {
            Ok(detail) => detail.result.checks,
            Err(_) => return Some(End::FixFailed),
        };
        checks.extend(self.files_row(&new.project_id, current).await);
        let failed = cycle::worse(&state.checks, &checks)
            .map(|check| (check.id.clone(), crate::purpose::quoted(&check.message)));
        let Some((check, says)) = failed else {
            state.version = current;
            state.checks = checks;
            return None;
        };
        let back_to = state.version;
        if self
            .inner
            .store
            .set_chat_current_version(&new.project_id, &new.chat_id, back_to)
            .is_err()
        {
            return Some(End::FixFailed);
        }
        let _ = self.inner.store.audit(NewAudit {
            project_id: Some(new.project_id.clone()),
            run_id: Some(new.id.clone()),
            kind: "version",
            name: "revert".to_owned(),
            outcome: "ok".to_owned(),
            detail: json!({"version": back_to, "chat": new.chat_id, "by": "reviewer",
                           "dropped": current, "check": check}),
            ..NewAudit::default()
        });
        Some(End::Worse {
            says,
            dropped: current,
            back_to,
        })
    }

    /// Sends the doubts to the designer and waits for the run to end.
    async fn fix(
        &self,
        new: &mut NewCycle,
        state: &mut State,
        message: &str,
        (round, rounds): (u32, u32),
        doubts: usize,
        deadline: tokio::time::Instant,
    ) -> Fixed {
        let inner = &self.inner;
        let sent = self
            .send(
                &new.project_id,
                Some(&new.chat_id),
                message,
                None,
                &[],
                Voice::Reviewer,
            )
            .await;
        let mut run = match sent {
            Ok(run) => run,
            Err(error) => {
                let _ = inner.store.audit(NewAudit {
                    kind: FIX_START_KIND,
                    name: format!("v{}", state.version),
                    project_id: Some(new.project_id.clone()),
                    outcome: "failed".to_owned(),
                    detail: json!({"cycle": new.id, "round": round, "error": error.to_string()}),
                    ..NewAudit::default()
                });
                return Fixed::Failed;
            }
        };
        let _ = inner.store.audit(NewAudit {
            kind: FIX_START_KIND,
            name: format!("v{}", state.version),
            project_id: Some(new.project_id.clone()),
            run_id: Some(run.run_id.clone()),
            outcome: "started".to_owned(),
            detail: json!({"cycle": new.id, "round": round, "doubts": doubts}),
            ..NewAudit::default()
        });
        inner.cycle_step(
            &new.project_id,
            &new.chat_id,
            &new.id,
            Step::Fixing {
                version: state.version,
                round,
                rounds,
                doubts: u32::try_from(doubts).unwrap_or(u32::MAX),
                run_id: run.run_id.clone(),
            },
        );
        let id = run.run_id.clone();
        let mut said = String::new();
        let mut usage = Value::Null;
        let mut asked_to_stop = false;
        let mut out_of_time = false;
        let last = loop {
            tokio::select! {
                biased;
                () = stopped(&mut new.stop), if !asked_to_stop => {
                    asked_to_stop = true;
                    self.run_cancel(&id).await;
                }
                () = tokio::time::sleep_until(deadline), if !out_of_time && !asked_to_stop => {
                    out_of_time = true;
                    self.run_cancel(&id).await;
                }
                event = run.next() => match event {
                    Some(RunEvent::Agent { event }) => match event["type"].as_str() {
                        Some("usage") => {
                            usage = event;
                            // One answer ended here; what follows is a line of its own.
                            said.push('\n');
                        }
                        Some("text_delta") => {
                            if let Some(text) = event["text"].as_str()
                                && said.len() < 64 * 1024
                            {
                                said.push_str(text);
                            }
                        }
                        // What it says last, after its last tool, is its answer.
                        Some("tool_start") => said.clear(),
                        _ => {}
                    },
                    other => break other,
                },
            }
        };
        count_tokens(&mut state.summary, &usage);
        match last {
            _ if asked_to_stop => Fixed::Stopped,
            _ if out_of_time => Fixed::Failed,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Cancelled,
                ..
            }) => Fixed::Stopped,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Done | StopReason::Budget,
                ..
            }) => Fixed::Done { said },
            _ => Fixed::Failed,
        }
    }
}

/// Adds a request's tokens, as the provider counted them, to the cycle's.
fn count_tokens(summary: &mut Summary, usage: &Value) {
    summary.input_tokens += usage["input_tokens"].as_u64().unwrap_or(0);
    summary.output_tokens += usage["output_tokens"].as_u64().unwrap_or(0);
}
