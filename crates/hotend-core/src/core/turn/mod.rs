//! One conversation turn. This module owns the run reservation, provider access,
//! handoff to the agent and transfer to a review cycle. Context construction,
//! event collection and history each have their own inputs and lifetime.

mod context;
mod events;
mod record;

use std::sync::Arc;

use serde_json::json;
use tokio::sync::broadcast;

use super::{
    ActiveRun, Core, CoreError, EVENT_BUFFER, MAX_MESSAGE_BYTES, MessageCompletion, MessageRun,
    MessageScope, Voice,
};
use crate::agent::{RunEvent, RunRequest, StopReason};
use crate::egress::{Egress, RunTotals};
use crate::search::SearchSource;
use crate::store::NewAudit;
use crate::util::new_id;

use events::Relay;
use record::Record;

/// Revoke access on every exit, including a failure to write the transcript
/// or cancellation before the spawned task has run.
pub(super) struct RunAccess {
    egress: Arc<Egress>,
    run_id: String,
    closed: bool,
}

impl RunAccess {
    pub(super) fn new(egress: &Arc<Egress>, run_id: &str) -> Self {
        Self {
            egress: Arc::clone(egress),
            run_id: run_id.to_owned(),
            closed: false,
        }
    }

    pub(super) fn finish(mut self) -> RunTotals {
        self.closed = true;
        self.egress.end_run(&self.run_id)
    }
}

impl Drop for RunAccess {
    fn drop(&mut self) {
        if !self.closed {
            self.egress.end_run(&self.run_id);
        }
    }
}

impl Core {
    /// [`Core::message_send_with`] for a message of the maker, or of Hotend for the reviewer
    /// ([`Voice::Reviewer`], from the cycle in progress alone): such a run has no web research
    /// and uses [`crate::gateway::tools::FIX_TOOLS`] plus read-only design studies for
    /// a selected measurement. It names no chat and starts no cycle.
    pub(super) async fn send(
        &self,
        project_id: &str,
        chat_id: Option<&str>,
        text: &str,
        answers: Option<&str>,
        attachments: &[crate::chat_pictures::Chosen],
        cycle: Option<MessageScope>,
    ) -> Result<MessageRun, CoreError> {
        let voice = if cycle.is_some() {
            Voice::Reviewer
        } else {
            Voice::Maker
        };
        // The person's wait starts here: settings, the grant, the history and starting the
        // agent are part of the run's time.
        let wait_started = std::time::Instant::now();
        let inner = &self.inner;
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_MESSAGE_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "a message must have between 1 and {MAX_MESSAGE_BYTES} bytes"
            )));
        }
        let project = inner.store.project(project_id)?;
        let chat = self.chat_to_write(&project.id, chat_id)?;
        let answered = match answers {
            None => None,
            Some(report_id) => {
                match crate::outcomes::checked_fix(&inner.store, &project.id, report_id, text) {
                    Ok(report) => Some(report),
                    Err(crate::outcomes::FixError::Invalid(message)) => {
                        return Err(CoreError::InvalidInput(message));
                    }
                    Err(crate::outcomes::FixError::Store(error)) => return Err(error.into()),
                }
            }
        };
        let mut settings = inner.modeler.settings()?;
        if voice == Voice::Reviewer {
            // An answer to the reviewer reaches no website.
            settings.research.source = SearchSource::Off;
        }
        let provider = settings.provider.clone().ok_or_else(|| {
            CoreError::NotConfigured(
                "choose an AI provider and a model in the settings first".to_owned(),
            )
        })?;
        let history = match inner.store.chat_history(&project.id, &chat.id)? {
            Some((kind, history)) if kind == provider.kind.as_str() => history,
            Some((kind, history)) if !history.is_empty() => {
                return Err(CoreError::InvalidInput(format!(
                    "this chat was held with {kind}; switch the provider back or start a new \
                     chat"
                )));
            }
            _ => Vec::new(),
        };
        // The pictures of this message and the earlier ones of the chat, decided from the
        // core's own record before anything starts. The model is asked about only when there
        // is a picture to send or carry.
        let sight =
            if attachments.is_empty() && crate::chat_pictures::markers_in(&history).is_empty() {
                crate::vision::Sight::Blind(String::new())
            } else {
                crate::vision::sight(provider.kind, &provider.model).await
            };
        let mut pictures = crate::chat_pictures::plan(&crate::chat_pictures::Ask {
            data: &inner.data,
            project_id: &project.id,
            chat_id: &chat.id,
            history: &history,
            chosen: attachments,
            sight: &sight,
            consented: settings.pictures.consented(provider.kind),
            provider_name: crate::review::provider_name(provider.kind),
            max_request_bytes: inner.egress.max_request_bytes(),
        })?;
        let notes = std::mem::take(&mut pictures.notes);
        // Held until the run is listed in `runs` (or the start failed): a second message to
        // this project meanwhile is answered `Busy` (`ChatBusy` in another chat).
        let reservation = inner.reserve_run(&project.id, &chat.id, voice)?;
        inner.stop_read_back(&project.id);
        // The version a message of the maker starts from: one made after it starts a cycle.
        let version_before = chat.current_version;

        let run_id = new_id();
        // Whether this run may search the web, and what it is told about earlier finds. A
        // search service as the source needs its client (with the key, when one is stored);
        // the provider's own search needs nothing more.
        let search = self.search_client(settings.research.source).await;
        let mut research = crate::research::plan_with(
            &inner.store,
            &settings,
            &project.id,
            &chat.id,
            &run_id,
            search,
            text,
        )?;
        let mut scope = cycle.unwrap_or_else(|| MessageScope {
            budget: crate::egress::MessageBudget::new(&settings),
            export_target: crate::modeling::DesignTurn::target(text),
            visual: !attachments.is_empty() || crate::review::selective::visual_goal(text),
            intent: None,
            target: None,
        });
        let mut design = if voice == Voice::Maker {
            crate::modeling::DesignTurn::for_maker(text)
                .with_pending(inner.store.pending_measurements(&project.id, &chat.id)?)
        } else {
            crate::modeling::DesignTurn::for_correction(scope.intent, scope.target)
        };
        scope.intent = design.interface_intent;
        let context = self.turn_context(&chat, provider.kind, history.is_empty(), text, &design)?;
        let grant = inner
            .egress
            .begin_run_with_effort(
                &run_id,
                Some(project_id),
                provider.kind,
                &provider.model,
                research.grant.clone(),
                Some(settings.effort),
            )
            .await?;
        let access = RunAccess::new(&inner.egress, &run_id);
        design.export_target.clone_from(&scope.export_target);
        inner.egress.bind_budget(&run_id, scope.budget.clone())?;
        // From here on the run may carry a picture of the project only if this message put
        // it there.
        inner.egress.grant_pictures(&run_id, pictures.grant.clone());
        let (sender, receiver) = broadcast::channel(EVENT_BUFFER);
        let (completion_tx, completion) = tokio::sync::oneshot::channel();
        let own_events = sender.subscribe();
        let notices = inner.job_notices.subscribe();
        let started_with = history.clone();
        let request = RunRequest {
            run_id: run_id.clone(),
            project_id: project.id.clone(),
            chat_id: chat.id.clone(),
            provider: provider.kind,
            model: provider.model.clone(),
            base_url: grant.base_url.to_owned(),
            egress_token: grant.token,
            history,
            user_text: context.user_text,
            design: Arc::new(design),
            max_turns: settings.max_turns,
            research_tools: research.grant.is_some() || research.service.is_some(),
            web: research.service.clone(),
            research: std::mem::take(&mut research.agent),
            max_output_tokens: grant.max_output_tokens,
            brief: context.brief,
            review: None,
            fix: voice == Voice::Reviewer,
            pictures: crate::agent::RunPictures {
                attachments: std::mem::take(&mut pictures.attachments),
                carry: std::mem::take(&mut pictures.carry),
            },
        };
        // The link to the report this message answers is written before the run starts: a
        // version the run makes can then always be traced to it.
        if let Some(report) = &answered
            && let Err(error) = inner.store.audit(NewAudit {
                project_id: Some(project.id.clone()),
                run_id: Some(run_id.clone()),
                kind: crate::outcomes::FIX_AUDIT_KIND,
                name: crate::outcomes::FIX_AUDIT_NAME.to_owned(),
                args_sha256: Some(crate::util::sha256_hex(text.as_bytes())),
                outcome: "ok".to_owned(),
                detail: json!({
                    "report": report.id,
                    "job": report.job_id,
                    "version": report.version,
                }),
            })
        {
            return Err(error.into());
        }
        // A fix whose message did not go: its link is marked as not started, so that it is not
        // counted as asked and no version is said to answer it.
        let not_started = || {
            if let Some(report) = &answered {
                let _ = inner.store.audit(NewAudit {
                    project_id: Some(project.id.clone()),
                    run_id: Some(run_id.clone()),
                    kind: crate::outcomes::FIX_AUDIT_KIND,
                    name: crate::outcomes::FIX_NOT_STARTED_NAME.to_owned(),
                    args_sha256: None,
                    outcome: "ok".to_owned(),
                    detail: json!({"report": report.id}),
                });
            }
        };
        // The core's record of the pictures this message sends, written before the run can
        // make its first request: a picture never goes out without it, and if it cannot be
        // written nothing is sent. A run that then fails to start leaves them recorded as
        // sent: the person pressed Send with them.
        if !pictures.sends.is_empty()
            && let Err(error) = crate::attachments::mark_sent_for(
                &inner.data,
                &project.id,
                &chat.id,
                &run_id,
                &pictures.sends,
                settings
                    .pictures
                    .review_since(provider.kind)
                    .map(|_| provider.kind),
            )
        {
            not_started();
            return Err(error.into());
        }
        if !pictures.audit["sent"].as_array().is_none_or(Vec::is_empty)
            || pictures.audit["carried"].as_u64().unwrap_or(0) > 0
            || pictures.audit["lines"].as_u64().unwrap_or(0) > 0
        {
            let mut detail = pictures.audit.clone();
            detail["run"] = json!(run_id);
            detail["provider"] = json!(provider.kind.as_str());
            detail["model"] = json!(provider.model);
            self.audit_chat(&chat, "attachments_send", detail);
        }
        let run = match inner.supervisor.start(request, sender.clone()) {
            Ok(run) => run,
            Err(error) => {
                not_started();
                return Err(error.into());
            }
        };
        inner.store.timeline_run_started(&run_id, wait_started);
        let role = match voice {
            Voice::Maker => "user",
            Voice::Reviewer => crate::review_cycle::ROLE_REVIEWER,
        };
        if let Err(error) =
            inner
                .store
                .append_chat_transcript(&project.id, &chat.id, &run_id, role, text)
        {
            inner.store.timeline_run_forget(&run_id);
            not_started();
            return Err(error.into());
        }
        // A chat Hotend still names is named after its first message, once.
        if voice == Voice::Maker {
            let _ = inner
                .store
                .chat_name_from_message(&project.id, &chat.id, text);
        }
        let cancel = run.cancel_handle();

        let record = Record {
            provider: provider.kind,
            settings,
            research,
            started_with,
            picture_known: pictures.grant.known,
            picture_markers: pictures.markers,
            brief_hash: context.brief_hash,
            results_hash: context.results_hash,
        };
        let relay = Relay {
            id: run_id.clone(),
            project_id: project.id.clone(),
            chat_id: chat.id.clone(),
            all_events: inner.events.clone(),
            sender,
        };
        let weak = Arc::downgrade(inner);
        let store = Arc::clone(&inner.store);
        // Hold the map lock across the spawn so the task cannot finish before it is listed.
        let mut runs = inner.runs();
        let task = tokio::spawn(async move {
            let captured = relay.collect(run, &store, own_events, notices).await;
            #[cfg(test)]
            if voice == Voice::Reviewer
                && weak.upgrade().is_some_and(|inner| {
                    inner
                        .hold_run_end
                        .load(std::sync::atomic::Ordering::Relaxed)
                })
            {
                std::future::pending::<()>().await;
            }
            let totals = access.finish();
            let (event, answer) = record.finish(&store, &weak, &relay, &scope, totals, captured);
            let Relay {
                id,
                project_id,
                chat_id,
                sender,
                ..
            } = relay;
            // Bind before the review can publish a different revision. A storage
            // error must not masquerade as a reply in a chat without a model.
            let answer = answer.and_then(|text| {
                let chat = store.chat(&project_id, &chat_id).ok()?;
                Some((chat.current_version, text))
            });
            // A cycle is listed before the run leaves its list: nothing starts in between.
            let done = matches!(
                &event,
                RunEvent::Finished {
                    stop_reason: StopReason::Done,
                    error: None
                }
            );
            let cycle = weak
                .upgrade()
                .filter(|_| done && voice == Voice::Maker)
                .and_then(|inner| inner.cycle_after(&project_id, &chat_id, version_before, scope));
            if let Some(inner) = weak.upgrade() {
                inner.runs().remove(&id);
            }
            let _ = sender.send(event);
            if let Some(inner) = weak.upgrade() {
                match cycle {
                    Some(Ok(cycle)) => {
                        let completion = Core { inner }.run_cycle(cycle);
                        drop(tokio::spawn(async move {
                            let _ = completion_tx.send(MessageCompletion {
                                review: Some(completion.await),
                                answer,
                            });
                        }));
                    }
                    immediate => {
                        let _ = completion_tx.send(MessageCompletion {
                            review: immediate.and_then(Result::err),
                            answer,
                        });
                        if voice == Voice::Maker {
                            inner.read_back_chat(&project_id, &chat_id);
                        }
                    }
                }
            }
        });
        runs.insert(
            run_id.clone(),
            ActiveRun {
                project_id: project.id,
                chat_id: chat.id.clone(),
                cancel,
                task,
            },
        );
        drop(runs);
        drop(reservation);
        Ok(MessageRun {
            run_id,
            chat_id: chat.id,
            notes,
            completion,
            events: receiver,
            done: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::RunAccess;
    use crate::egress::{ProviderKind, tests::fixture};

    #[tokio::test]
    async fn abandoning_a_turn_before_start_revokes_its_provider_grant()
    -> Result<(), crate::egress::EgressError> {
        let f = fixture(Default::default()).await;
        let id = "abandoned-start";
        f.egress
            .begin_run(id, None, ProviderKind::Anthropic, "test", None)
            .await?;
        let access = RunAccess::new(&f.egress, id);
        assert!(f.egress.grant_pictures(id, Default::default()));
        drop(access);
        assert!(!f.egress.grant_pictures(id, Default::default()));
        assert!(f.upstream.seen().is_empty());
        Ok(())
    }
}
