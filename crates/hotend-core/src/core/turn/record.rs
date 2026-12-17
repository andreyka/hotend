//! Close the history and audit record of a single turn. The transcript remains
//! available even when a failed or cancelled run cannot contribute to history.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Weak;

use serde_json::{Value, json};

use super::super::{Inner, MessageScope};
use super::events::{Captured, Relay};
use crate::agent::{AgentError, RunEvent, StopReason};
use crate::egress::{ProviderKind, RunTotals};
use crate::research::{RunPlan, SearchKeyState};
use crate::settings::Settings;
use crate::store::{NewAudit, Store};
use crate::util::truncate;

pub(super) struct Record {
    pub provider: ProviderKind,
    pub settings: Settings,
    pub research: RunPlan,
    pub started_with: Vec<Value>,
    pub picture_known: BTreeSet<String>,
    pub picture_markers: BTreeMap<String, String>,
    pub brief_hash: Option<String>,
    pub results_hash: Option<String>,
}

impl Record {
    pub fn finish(
        self,
        store: &Store,
        weak: &Weak<Inner>,
        relay: &Relay,
        scope: &MessageScope,
        totals: RunTotals,
        captured: Captured,
    ) -> (RunEvent, Option<String>) {
        let Self {
            provider,
            settings,
            research,
            started_with,
            picture_known,
            picture_markers,
            brief_hash,
            results_hash,
        } = self;
        let Captured {
            outcome,
            said,
            partial_usage,
        } = captured;
        let Relay {
            id,
            project_id,
            chat_id,
            ..
        } = relay;
        let research_sink = research.sink;
        let research_service = research.service;
        let research_shown = research.shown;
        let research_keeps_pdf = research.status.project.allow_pdf;
        let research_state = research.status.state;
        let research_key = research.key;
        let mut web = totals.research;
        // Through a search service the core made the calls itself and counted them.
        if let Some(service) = &research_service {
            let used = service.used();
            web.searches += used.searches;
            web.fetches += used.fetches;
            web.result_bytes += used.result_bytes;
        }
        let mut usage = json!({"llm_requests": totals.requests,
            "refused_requests": totals.refused,
            "request_bytes": totals.request_bytes, "response_bytes": totals.response_bytes,
            "web_searches": web.searches, "web_fetches": web.fetches,
            "billed_web_searches": web.billed_searches,
            "web_result_bytes": web.result_bytes,
            "research": research_state,
            "chat": chat_id,
            "sandbox": crate::jobs::sandbox_detail()});
        // A response held a web result Hotend does not keep, and the agent is to take
        // it out of the conversation. When it is still there, the conversation of this
        // run is not stored: the egress would refuse to send it again.
        let outcome = outcome.and_then(|outcome| {
            let left = totals.research_block.and_then(|_| {
                crate::research::unkept_in_history(
                    &outcome.history,
                    research_keeps_pdf,
                    settings.research.max_result_bytes,
                )
            });
            match left {
                Some(block) => Err(AgentError::WebResultNotKept {
                    block,
                    page: crate::research::unkept_page(store, project_id, id),
                }),
                None => Ok(outcome),
            }
        });
        // The conversation is stored with markers in place of the pictures this run was
        // given, and never with any other picture kept in the project.
        let outcome = outcome.and_then(|mut outcome| {
            crate::egress::pictures::scrub(&mut outcome.history, &picture_known, &picture_markers)
                .map_err(|_| AgentError::PictureNotKept)?;
            Ok(outcome)
        });
        // The transcript is what the user saw; the history is what the agent will be
        // given next time. A run whose conversation does not reach the history (it
        // failed, reported an error or was stopped before it answered) keeps its
        // lines in the transcript, marked as not remembered.
        let remembered = outcome.as_ref().is_ok_and(|outcome| {
            outcome.stop_reason != StopReason::Error && outcome.history != started_with
        });
        let stored = outcome
            .map_err(|e| (e.code().to_owned(), e.to_string()))
            .and_then(|outcome| {
                if outcome.stop_reason != StopReason::Error {
                    // Any future path that empties or replaces a stored history must also
                    // forget the brief's shown hash (docs/PROTOCOL.md section 5.1).
                    store
                        .set_chat_history(project_id, chat_id, provider.as_str(), &outcome.history)
                        .map_err(|e| ("storage_error".to_owned(), e.to_string()))?;
                    // The history now holds the brief it was given (or the one it had).
                    if let (Some(hash), Some(inner)) = (&brief_hash, weak.upgrade()) {
                        inner.brief_shown().mark(chat_id, provider.as_str(), hash);
                    }
                    // And the print results it was given.
                    if let (Some(hash), Some(inner)) = (&results_hash, weak.upgrade()) {
                        inner.results_shown().mark(chat_id, provider.as_str(), hash);
                    }
                    // The model has now seen the notes it was given, and the next run
                    // learns which instructions and tools this history was made with.
                    let _ = crate::research::remember_run(
                        store,
                        project_id,
                        chat_id,
                        &research_shown,
                        outcome.shape.as_deref(),
                    );
                }
                Ok(outcome)
            });
        // What the run looked up, for the person: counts, the fee and the pages.
        if let Some(sink) = &research_sink {
            let sources = sink.sources();
            if web.searches + web.fetches > 0 || !sources.is_empty() {
                let event = RunEvent::Agent {
                    event: research_event(
                        store,
                        &settings,
                        research_key,
                        project_id,
                        &web,
                        &sources,
                    ),
                };
                relay.forward(event.clone());
                let _ = relay.sender.send(event);
            }
        }
        if !said.trim().is_empty() {
            let _ = store.append_chat_transcript(project_id, chat_id, id, "assistant", said.trim());
        }
        if !remembered || stored.is_err() {
            let _ = store.mark_run_not_remembered(project_id, id);
        }
        // A failed, partial, or forgotten run can still appear in the chat.
        // Only a completed run with stored history can deliver an answer.
        let mut answer = None;
        let (code, event) = match stored {
            Ok(outcome) => {
                if remembered && outcome.stop_reason == StopReason::Done && outcome.error.is_none()
                {
                    answer = outcome.final_answer;
                }
                (
                    format!("{:?}", outcome.stop_reason).to_lowercase(),
                    RunEvent::Finished {
                        stop_reason: outcome.stop_reason,
                        error: outcome.error.map(|e| truncate(&e, 2000)),
                    },
                )
            }
            Err((code, message)) => (
                code.clone(),
                RunEvent::Failed {
                    code,
                    message: truncate(&message, 2000),
                },
            ),
        };
        relay.forward(event.clone());
        store.timeline_run_ended(
            project_id,
            id,
            matches!(&event, RunEvent::Finished { error: None, stop_reason } if *stop_reason != StopReason::Error),
        );
        // Failed runs can lose their history even after many successful requests.
        // Keep the last reported counters separate from the core's egress count.
        if !matches!(
            event,
            RunEvent::Finished {
                stop_reason: StopReason::Done,
                error: None
            }
        ) && let Some(counts) = partial_usage
        {
            usage["partial_usage"] = counts;
        }
        scope.budget.audit(&mut usage);
        let _ = store.audit(NewAudit {
            project_id: Some(project_id.clone()),
            run_id: Some(id.clone()),
            kind: "agent",
            name: provider.as_str().to_owned(),
            args_sha256: None,
            outcome: code,
            detail: usage,
        });
        (event, answer)
    }
}

/// The summary of what one run looked up on the web, sent as an event of type `research`
/// just before the run's last event (docs/WEB_RESEARCH.md). It comes from the core's own
/// counters and stored pages, never from the agent. `key` is what the key store said when
/// the run was planned: the project's state is the one the run had, a stored key included.
fn research_event(
    store: &Store,
    settings: &Settings,
    key: SearchKeyState,
    project_id: &str,
    used: &crate::egress::ResearchUse,
    sources: &[(String, String)],
) -> serde_json::Value {
    let provider = settings.provider.as_ref().map(|provider| provider.kind);
    let price = provider
        .and_then(|kind| kind.rule().body.research)
        .map_or(0, |rule| u64::from(rule.search_price_micro_usd));
    let project = store
        .research_row(project_id)
        .ok()
        .map(|row| crate::research::status_with_key_state(settings, &row, key));
    json!({
        "type": "research",
        "source": settings.research.source.as_str(),
        "searches": used.searches,
        "fetches": used.fetches,
        "billed_searches": used.billed_searches,
        "search_fee_micro_usd": u64::from(used.billed_searches) * price,
        "result_bytes": used.result_bytes,
        "result_tokens_estimate": used.result_bytes / 4,
        "sources": sources.iter().map(|(url, title)| json!({"url": url, "title": title}))
            .collect::<Vec<_>>(),
        "project": project,
    })
}
