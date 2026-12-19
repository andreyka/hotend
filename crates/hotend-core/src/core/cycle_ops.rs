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
//!   and keeps the chat's current version, unless a check fails in it that did not fail before
//!   the designer's answer: the chat then goes back, as at every other end. A change the maker
//!   makes meanwhile ends the cycle, and nothing is taken back.
//! - Nothing in Hotend deletes a project, a chat or a version. Making, choosing and archiving a
//!   chat is refused while a cycle runs in the project, as during a run.
//! - Its start and its end are in the audit. Nothing resumes it: a cycle that was open when
//!   Hotend closed is marked as closed at the next start.

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};
use tokio::sync::watch;

use super::{Core, Inner};
use crate::agent::{RunEvent, StopReason};
use crate::printing::CoreEvent;
use crate::review::{self, EarlierRound, Finding};
use crate::review_cycle::{
    self as cycle, ANNOUNCED_KEY, ANNOUNCEMENT, CYCLE_KIND, End, FIX_START_KIND, ROLE_NOTE, Split,
    Step, Summary, Waits,
};
use crate::store::NewAudit;
use crate::util::{new_id, now_ms};

/// What is said when a review could not even be asked for.
const COULD_NOT: &str = "The review could not be made, so the reviewer stopped.";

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
    selective: Option<&'static str>,
    scope: super::MessageScope,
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
    baseline: crate::engine::EngineResult,
    earlier: Vec<EarlierRound>,
    questions: Vec<Finding>,
    /// The doubts of the last review that are not settled: about `reviewed`, or answered in a
    /// version made after it.
    open: Vec<Finding>,
    /// The version the last review that gave an answer looked at.
    reviewed: u32,
    /// The tokens in and out of each side, as the providers counted them.
    reviewer: [u64; 2],
    designer: [u64; 2],
    summary: Summary,
}

/// How a designer's run of a cycle ended.
enum Fixed {
    Done {
        said: String,
    },
    Stopped,
    Failed,
    /// It ended at the provider's output limit: half a script, or half of its last words.
    Cut,
    Budget,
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

    /// Lets go of a run that did not end after it was cancelled: its task is dropped, which
    /// ends its agent and its jobs, and the project is free again. Nothing when it ended after all.
    fn let_go(&self, project_id: &str, chat_id: &str, run_id: &str) {
        let Some(run) = self.runs().remove(run_id) else {
            return;
        };
        run.task.abort();
        let _ = self.egress.end_run(run_id);
        let _ = self.store.mark_run_not_remembered(project_id, run_id);
        self.store.timeline_run_ended(project_id, run_id, false);
        let _ = self.store.audit(NewAudit {
            kind: "agent",
            name: "run".to_owned(),
            project_id: Some(project_id.to_owned()),
            run_id: Some(run_id.to_owned()),
            outcome: "let_go".to_owned(),
            detail: json!({"chat": chat_id}),
            ..NewAudit::default()
        });
        let _ = self.events.send(CoreEvent::Run {
            run_id: run_id.to_owned(),
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            event: RunEvent::Finished {
                stop_reason: StopReason::Cancelled,
                error: None,
            },
        });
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
        scope: super::MessageScope,
    ) -> Option<Result<NewCycle, Step>> {
        if !self.review_cycle {
            return None;
        }
        let version = self.modeler.current_version(project_id, chat_id).ok()?;
        if before.is_some_and(|before| version.number <= before) {
            return None;
        }
        let settings = self.review_settings().ok()?;
        let detail = self
            .modeler
            .version_detail(project_id, version.number)
            .ok()?;
        let selective = settings.review.selective && settings.review.on();
        let reason = selective
            .then(|| review::selective::reason(&detail.result, scope.visual))
            .flatten();
        let waits = if !settings.review.on() {
            Some(Waits::Off)
        } else if selective && reason.is_none() && detail.result.design_eligible() {
            Some(Waits::NotNeeded)
        } else if review::reviewer(&settings).is_none() {
            Some(Waits::NoReviewer)
        } else if !detail.result.design_eligible() {
            Some(Waits::FailedChecks)
        } else {
            None
        };
        let id = new_id();
        if let Some(why) = waits {
            let step = waiting(why);
            self.cycle_step(project_id, chat_id, &id, step.clone());
            return Some(Err(step));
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
        Some(Ok(NewCycle {
            selective: reason,
            scope,
            id,
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            version: version.number,
            stop: stopped,
        }))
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

    /// Tells the end of a cycle that ended before its first review: nothing was sent, so
    /// neither the chat nor the audit has a line of it.
    fn never_started(&self, new: &NewCycle, listed: Listed<'_>, end: &End) -> Step {
        drop(listed);
        let summary = Summary {
            end: end.code().to_owned(),
            sentence: end.sentence(),
            from: new.version,
            to: new.version,
            ..Summary::default()
        };
        let step = Step::Ended {
            summary: Box::new(summary),
        };
        self.cycle_step(&new.project_id, &new.chat_id, &new.id, step.clone());
        step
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
    /// The cycle in progress in a project.
    pub fn review_cycle_of(&self, project_id: &str) -> Option<cycle::Active> {
        self.inner
            .cycles()
            .iter()
            .find(|(_, cycle)| cycle.project_id == project_id)
            .map(|(id, cycle)| cycle::Active {
                cycle_id: id.clone(),
                chat_id: cycle.chat_id.clone(),
                step: cycle.step.clone(),
            })
    }

    /// Runs a listed cycle to its end. Boxed, because a step of it sends a message, whose run
    /// may start a cycle.
    pub(super) fn run_cycle(self, new: NewCycle) -> Pin<Box<dyn Future<Output = Step> + Send>> {
        Box::pin(async move { self.cycle(new).await })
    }

    async fn cycle(&self, mut new: NewCycle) -> Step {
        let inner = &self.inner;
        let listed = Listed {
            inner,
            id: new.id.clone(),
        };
        let version = new.version;
        inner.cycle_step(
            &new.project_id,
            &new.chat_id,
            &new.id,
            Step::Preparing { version },
        );
        let Ok(detail) = inner.modeler.version_detail(&new.project_id, version) else {
            let end = End::ReviewFailed(COULD_NOT.to_owned());
            return inner.never_started(&new, listed, &end);
        };
        let mut baseline = detail.result;
        let files = tokio::select! {
            biased;
            () = stopped(&mut new.stop) => return inner.never_started(&new, listed, &End::Stopped),
            files = self.files_for_review(&new.project_id, version, detail.files) => files.ok(),
        };
        if files.as_ref().is_none_or(|row| !row.step_verified()) {
            let step = waiting(Waits::FailedFiles);
            drop(listed);
            inner.cycle_step(&new.project_id, &new.chat_id, &new.id, step.clone());
            return step;
        }
        baseline.checks.extend(files);
        // The key is asked for here: the key store may take a moment, and the message's run
        // has already ended for the maker.
        let key = match inner.modeler.settings() {
            Ok(settings) => match review::reviewer(&settings) {
                Some(reviewer) => self.review_key_ready(reviewer.kind).await,
                None => Ok(false),
            },
            Err(error) => Err(error.into()),
        };
        if !matches!(key, Ok(true)) {
            drop(listed);
            let step = waiting(Waits::NoKey);
            inner.cycle_step(&new.project_id, &new.chat_id, &new.id, step.clone());
            return step;
        }
        self.cycle_audit(
            &new,
            "started",
            json!({"version": new.version, "selective_reason":new.selective}),
        );
        self.announce(&new);
        let mut state = State {
            version: new.version,
            baseline,
            earlier: Vec::new(),
            questions: Vec::new(),
            open: Vec::new(),
            reviewed: new.version,
            reviewer: [0; 2],
            designer: [0; 2],
            summary: Summary {
                from: new.version,
                ..Summary::default()
            },
        };
        let deadline = tokio::time::Instant::now() + inner.cycle_wall();
        let end = self.rounds(&mut new, &mut state, deadline).await;
        let reviewed = inner
            .modeler
            .version_detail(&new.project_id, state.reviewed)
            .ok();
        let brief = reviewed
            .as_ref()
            .and_then(|detail| detail.result.use_brief.as_deref());
        let mut summary = state.summary;
        summary.set_end(&end);
        summary.to = inner
            .modeler
            .current_version(&new.project_id, &new.chat_id)
            .map_or(state.version, |version| version.number);
        let lines = state
            .open
            .iter()
            .map(|finding| review::finding_line(finding, brief))
            .collect();
        // Doubts about the version the chat has are still open; those the designer answered in
        // a version nobody looked at since are told apart, and so are those about a version the
        // maker changed since.
        let evidence = if summary.to == state.reviewed {
            summary.open = lines;
            reviewed.as_ref().map(|detail| &detail.result)
        } else if matches!(end, End::VerifiedCorrection) && summary.to == state.version {
            // Only the selected discrepancy has been independently resolved.
            summary.open = lines;
            Some(&state.baseline)
        } else {
            summary.answered = lines;
            if matches!(end, End::Changed) || self.touched(&new) {
                summary.open.clear();
                summary.before_change = Some(state.reviewed);
                None
            } else if matches!(end, End::Returned(_)) {
                Some(&state.baseline)
            } else {
                None
            }
        };
        if let Some(result) = evidence {
            if new.selective.is_some() {
                summary.open.extend(review::selective::unresolved(result));
            }
            summary.open.extend(
                review::evidence_limits(result)
                    .into_iter()
                    .map(|line| format!("Hotend check: {line}")),
            );
        }
        summary.questions = state.questions.iter().map(cycle::question_line).collect();
        summary.cents = inner
            .modeler
            .settings()
            .ok()
            .and_then(|settings| cycle::cents(&settings, state.reviewer, state.designer));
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
        let step = Step::Ended {
            summary: Box::new(summary),
        };
        inner.cycle_step(&new.project_id, &new.chat_id, &new.id, step.clone());
        inner.read_back_chat(&new.project_id, &new.chat_id);
        step
    }

    /// One deadline for all read-backs in a correction, including after a stop.
    async fn correction_timeout(&self, new: &NewCycle, deadline: tokio::time::Instant) {
        let wait = self.inner.stop_wait();
        let mut stop = new.stop.clone();
        let until = deadline.max(tokio::time::Instant::now() + wait);
        tokio::select! {
            () = async { stopped(&mut stop).await; tokio::time::sleep(wait).await } => {}
            () = tokio::time::sleep_until(until) => {}
        }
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
            Ok(settings) => inner
                .review_fix_rounds
                .unwrap_or(settings.review.fix_rounds)
                .min(if new.selective.is_some() {
                    1
                } else {
                    crate::settings::MAX_FIX_ROUNDS
                }),
            Err(_) => 0,
        };
        // Only successful reviews that triggered a correction, at most MAX_FIX_ROUNDS.
        let mut previous = Vec::new();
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
                    &new.project_id, state.version, &run, &state.earlier, Some(new.scope.budget.clone()), new.selective.is_some(),
                ) => reviewed,
            };
            let (record, brief) = match reviewed {
                Ok(reviewed) => reviewed,
                Err(_) => {
                    return End::ReviewFailed(COULD_NOT.to_owned());
                }
            };
            count_tokens(&mut state.summary, &mut state.reviewer, &record.usage);
            if let Some(sentence) = record.sentence() {
                return End::ReviewFailed(sentence);
            }
            state.summary.reviews += 1;
            state.reviewed = state.version;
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

            // A reviewer's prose cannot turn a guess into a defect. Allow only
            // a local repair of a specific failed measurement on this version.
            let selected = if new.selective.is_some() {
                let Some((target, index)) =
                    review::selective::select(state.version, &state.baseline, &fix)
                else {
                    return End::Advisory;
                };
                new.scope.target = Some(target);
                Some(index)
            } else {
                None
            };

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
            // The person may have turned reviews off or switched to a
            // report-only workflow while the model was thinking.
            if !inner.review_settings().is_ok_and(|s| {
                s.review.on()
                    && s.review.selective == new.selective.is_some()
                    && inner.review_fix_rounds.unwrap_or(s.review.fix_rounds) >= round
            }) {
                return End::ReportOnly;
            }
            let allowed = selected.map_or(fix.as_slice(), |i| std::slice::from_ref(&fix[i]));
            let mut message = cycle::fix_message(state.version, allowed, brief.as_deref());
            if let Some(target) = new.scope.target {
                message.push_str(&target.instruction(&state.baseline));
            }
            let fixed = self
                .fix(
                    new,
                    state,
                    &message,
                    (round, rounds),
                    allowed.len(),
                    deadline,
                )
                .await;
            let current = match inner.modeler.current_version(&new.project_id, &new.chat_id) {
                Ok(version) => version.number,
                Err(_) => return End::FixFailed,
            };
            if self.touched(new) && !matches!(fixed, Fixed::Stopped) {
                return End::Changed;
            }
            let said = match &fixed {
                Fixed::Done { said } => said.clone(),
                // The chat stays where the maker stopped it, unless what is there is worse.
                Fixed::Stopped => {
                    let left = if self.touched(new) {
                        None
                    } else {
                        self.keep_or_drop(new, state, current, deadline).await
                    };
                    return match left {
                        Some(End::Worse {
                            says,
                            dropped,
                            back_to,
                        }) => End::StoppedWorse {
                            says,
                            dropped,
                            back_to,
                        },
                        _ => End::Stopped,
                    };
                }
                Fixed::Failed | Fixed::Cut | Fixed::Budget => {
                    let left = self.keep_or_drop(new, state, current, deadline).await;
                    return left.unwrap_or(if tokio::time::Instant::now() >= deadline {
                        End::TimeLimit
                    } else if matches!(fixed, Fixed::Cut) {
                        End::FixCut
                    } else if matches!(fixed, Fixed::Budget) {
                        End::FixBudget
                    } else {
                        End::FixFailed
                    });
                }
            };
            state.summary.fixes += 1;
            if current == state.version {
                return if selected.is_some() {
                    End::Unchanged
                } else {
                    End::Explained
                };
            }
            let before = state.version;
            if let Some(end) = self.keep_or_drop(new, state, current, deadline).await {
                return end;
            }
            if let Some(index) = selected {
                let resolved = state.open.remove(index);
                state
                    .summary
                    .answered
                    .push(review::finding_line(&resolved, brief.as_deref()));
                return End::VerifiedCorrection;
            }
            previous.push(record);
            if let Some(old) = self.repeated_review(&new.project_id, current, &previous) {
                if old.version == before {
                    return End::SameShape;
                }
                // A → B → A. Keep B's answered doubts distinct from A's
                // still-open ones. Questions have already gone to the maker.
                let brief = state.baseline.use_brief.as_deref();
                state.summary.open = old
                    .findings
                    .iter()
                    .filter(|finding| !finding.is_goal())
                    .map(|finding| review::finding_line(finding, brief))
                    .collect();
                return End::Returned(old.version);
            }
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

    /// A correction may publish several versions. Follow parents from the
    /// actual head, never version numbers from a different branch. Promote
    /// each verified improvement in order, skipping broken attempts.
    async fn keep_or_drop(
        &self,
        new: &NewCycle,
        state: &mut State,
        current: u32,
        deadline: tokio::time::Instant,
    ) -> Option<End> {
        if current == state.version {
            return None;
        }
        let modeler = &self.inner.modeler;
        let mut path = Vec::new();
        let mut cursor = current;
        while cursor != state.version {
            let Ok(version) = self.inner.store.version(&new.project_id, cursor) else {
                return Some(End::FixFailed);
            };
            let Some(parent) = version.parent.filter(|&p| p >= state.version && p < cursor) else {
                return Some(End::Changed);
            };
            path.push(cursor);
            cursor = parent;
        }

        let timeout = self.correction_timeout(new, deadline);
        tokio::pin!(timeout);
        let mut reason = (
            "version".to_owned(),
            crate::purpose::quoted("Hotend could not verify the corrected version."),
        );
        for number in path.into_iter().rev() {
            if self.touched(new) {
                return Some(End::Changed);
            }
            let Ok(detail) = modeler.version_detail(&new.project_id, number) else {
                continue;
            };
            let mut candidate = detail.result;
            // Always finish the head's file check, even when another check
            // already failed. Broken intermediate drafts need no read-back.
            if number == current || candidate.design_eligible() {
                let files = tokio::select! {
                    biased;
                    row = self.files_for_review(&new.project_id, number, detail.files) => row.ok(),
                    () = &mut timeout => if number == current { None } else { break },
                };
                candidate.checks.extend(files);
            }
            let problem = cycle::regression(&state.baseline, &candidate).or_else(|| {
                new.scope
                    .target
                    .filter(|t| {
                        t.version != state.version || !t.improved(&state.baseline, &candidate)
                    })
                    .map(|_| {
                        (
                            "review".into(),
                            "The selected check did not improve.".into(),
                        )
                    })
            });
            if let Some(problem) = problem {
                if number == current {
                    reason = problem;
                }
            } else {
                state.version = number;
                state.baseline = candidate;
            }
        }
        // Do not overwrite a maker edit made during read-back. Hold the
        // cycle guard until the revert so touch_cycle cannot race this check.
        let cycles = self.inner.cycles();
        let now = modeler.current_version(&new.project_id, &new.chat_id);
        if cycles.get(&new.id).is_some_and(|c| c.touched)
            || !now.is_ok_and(|version| version.number == current)
        {
            return Some(End::Changed);
        }
        if current == state.version {
            return None;
        }
        let (check, says) = reason;
        let back_to = state.version;
        if self
            .inner
            .store
            .set_chat_current_version(&new.project_id, &new.chat_id, back_to)
            .is_err()
        {
            return Some(End::FixFailed);
        }
        drop(cycles);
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
                Some(new.scope.clone()),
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
        let mut cut = false;
        let mut usage = Value::Null;
        let mut asked_to_stop = false;
        let mut out_of_time = false;
        // When to go on without the run, once it was cancelled.
        let mut last_wait = deadline;
        let last = loop {
            tokio::select! {
                biased;
                () = stopped(&mut new.stop), if !asked_to_stop => {
                    asked_to_stop = true;
                    last_wait = tokio::time::Instant::now() + inner.stop_wait();
                    self.run_cancel(&id).await;
                }
                () = tokio::time::sleep_until(deadline), if !out_of_time && !asked_to_stop => {
                    out_of_time = true;
                    last_wait = tokio::time::Instant::now() + inner.stop_wait();
                    self.run_cancel(&id).await;
                }
                () = tokio::time::sleep_until(last_wait), if asked_to_stop || out_of_time => {
                    inner.let_go(&new.project_id, &new.chat_id, &id);
                    break None;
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
                        Some("answer_cut") => cut = true,
                        _ => {}
                    },
                    other => break other,
                },
            }
        };
        count_tokens(&mut state.summary, &mut state.designer, &usage);
        match last {
            _ if asked_to_stop => Fixed::Stopped,
            _ if out_of_time => Fixed::Failed,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Cancelled,
                ..
            }) => Fixed::Stopped,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Error,
                error: Some(error),
            }) if cycle::quota_refusal(&error) => {
                state.summary.fix_provider_quota = true;
                Fixed::Failed
            }
            Some(RunEvent::Finished { .. }) if cut => Fixed::Cut,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Budget,
                ..
            }) => Fixed::Budget,
            Some(RunEvent::Finished {
                stop_reason: StopReason::Done,
                ..
            }) => Fixed::Done { said },
            _ => Fixed::Failed,
        }
    }
}

/// Adds the tokens of a review or a run, as the provider counted them, to its side's and to
/// the cycle's.
fn count_tokens(summary: &mut Summary, side: &mut [u64; 2], usage: &Value) {
    let used = ["input_tokens", "output_tokens"].map(|key| usage[key].as_u64().unwrap_or(0));
    side[0] += used[0];
    side[1] += used[1];
    summary.input_tokens += used[0];
    summary.output_tokens += used[1];
}

#[cfg(test)]
#[path = "cycle_checkpoint_tests.rs"]
mod checkpoint_tests;
