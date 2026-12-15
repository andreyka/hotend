//! Relay a single run to its subscribers and the project event stream.
//! Only agent text counts toward time to first text. Job notices remain visible.

use std::collections::VecDeque;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::agent::{AgentError, AgentRun, RunEvent, RunOutcome, text_of};
use crate::jobs::JobNotice;
use crate::printing::CoreEvent;
use crate::store::Store;

const MAX_TRANSCRIPT_TEXT: usize = 200_000;

pub(super) struct Relay {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub all_events: broadcast::Sender<CoreEvent>,
    pub sender: broadcast::Sender<RunEvent>,
}

pub(super) struct Captured {
    pub outcome: Result<RunOutcome, AgentError>,
    pub said: String,
    pub partial_usage: Option<Value>,
}

impl Relay {
    pub fn forward(&self, event: RunEvent) {
        let _ = self.all_events.send(CoreEvent::Run {
            run_id: self.id.clone(),
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            event,
        });
    }

    pub async fn collect(
        &self,
        run: AgentRun,
        store: &Store,
        mut own_events: broadcast::Receiver<RunEvent>,
        mut notices: broadcast::Receiver<JobNotice>,
    ) -> Captured {
        let mut said = String::new();
        // Notices of the job runner come back through the run's own events like the
        // agent's text; they are not the model's words, so they never count as its
        // first text. The broadcast keeps their order.
        let mut notices_sent = VecDeque::new();
        let mut partial_usage = None;
        let mut note = |event: &RunEvent, sent: &mut VecDeque<RunEvent>| {
            if let Some(counts) = reported_counts(event) {
                partial_usage = Some(counts);
            }
            let notice = sent.front() == Some(event);
            if notice {
                sent.pop_front();
            }
            if let Some(text) = text_of(event) {
                if !notice && !text.trim().is_empty() {
                    store.timeline_first_text(&self.project_id, &self.id);
                }
                if said.len() + text.len() <= MAX_TRANSCRIPT_TEXT {
                    said.push_str(text);
                }
            }
            self.forward(event.clone());
        };
        // A notice of the job runner about this run (a restarted engine worker) is shown
        // to the person like the agent's text and kept in the transcript with it.
        let notice_event = |notice: JobNotice| {
            (notice.run_id.as_deref() == Some(self.id.as_str())).then(|| RunEvent::Agent {
                event: json!({"type": "text_delta", "text": format!("\n\n{}\n\n", notice.text)}),
            })
        };
        let mut notices_open = true;
        let wait = run.wait();
        tokio::pin!(wait);
        let outcome = loop {
            tokio::select! {
                outcome = &mut wait => break outcome,
                event = own_events.recv() => if let Ok(event) = event { note(&event, &mut notices_sent) },
                notice = notices.recv(), if notices_open => match notice {
                    Ok(notice) => if let Some(event) = notice_event(notice) {
                        notices_sent.push_back(event.clone());
                        let _ = self.sender.send(event);
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => notices_open = false,
                },
            }
        };
        while let Ok(notice) = notices.try_recv() {
            if let Some(event) = notice_event(notice) {
                notices_sent.push_back(event.clone());
                let _ = self.sender.send(event);
            }
        }
        while let Ok(event) = own_events.try_recv() {
            note(&event, &mut notices_sent);
        }
        Captured {
            outcome,
            said,
            partial_usage,
        }
    }
}

/// Agent events are untrusted. Store only cumulative token and request counters.
/// These can lag behind a final call. They never replace the core's own totals.
fn reported_counts(event: &RunEvent) -> Option<serde_json::Value> {
    let RunEvent::Agent { event } = event else {
        return None;
    };
    if event["type"] != "usage" || event["requests"].as_u64()? == 0 {
        return None;
    }
    let mut counts = json!({
        "requests": event["requests"].as_u64()?,
        "input_tokens": event["input_tokens"].as_u64()?,
        "output_tokens": event["output_tokens"].as_u64()?,
    });
    for key in [
        "cache_read_tokens",
        "cache_write_tokens",
        "cache_write_1h_tokens",
    ] {
        if let Some(n) = event[key].as_u64() {
            counts[key] = json!(n);
        }
    }
    Some(counts)
}
