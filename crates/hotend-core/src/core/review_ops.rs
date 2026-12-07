//! The design review's operations on the core ([`crate::review`]): agreeing to reviews, running
//! one on a person's click, and what the print review shows of it.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Core, CoreError, Inner};
use crate::agent::{CancelHandle, ReviewAnswer, ReviewInput, RunRequest};
use crate::egress::Effort;
use crate::engine::{EngineResult, Section, SectionPlane};
use crate::review::{
    self, DesignReview, REVIEW_MAX_TOKENS, REVIEW_PROMPT, REVIEW_VIEW_PX, ReviewOffer,
    ReviewRecord, SECTIONS,
};
use crate::settings::Settings;
use crate::store::NewAudit;
use crate::util::{is_valid_id, now_ms};

/// The longest a review may take before it is stopped.
pub(super) const REVIEW_WALL: Duration = Duration::from_secs(600);

/// A review in progress, listed so that `run_cancel` and closing its project can stop it;
/// unlisted when the review ends, on every path.
struct ListedReview<'a> {
    inner: &'a Inner,
    run_id: String,
}

impl<'a> ListedReview<'a> {
    fn new(inner: &'a Inner, run_id: &str, project_id: &str, cancel: CancelHandle) -> Self {
        inner
            .reviews()
            .insert(run_id.to_owned(), (project_id.to_owned(), cancel));
        Self {
            inner,
            run_id: run_id.to_owned(),
        }
    }
}

impl Drop for ListedReview<'_> {
    fn drop(&mut self) {
        self.inner.reviews().remove(&self.run_id);
        // Its grant ends too when the caller went away half-way (a no-op once ended).
        self.inner.egress.end_run(&self.run_id);
    }
}

/// How a review's wait ended.
enum Waited {
    Answered(Result<ReviewAnswer, crate::agent::AgentError>),
    /// The time limit passed; the review was cancelled and has ended.
    TimedOut,
}

impl Core {
    /// `review_consent`: records that the person turns design reviews on for the provider and
    /// model chosen now (`agreed`), or off. Turning them on for a provider without pictures,
    /// or with no provider chosen, is refused. Only a person's own action in the native
    /// dialog may call this.
    pub async fn review_consent(&self, agreed: bool) -> Result<Settings, CoreError> {
        let mut settings = self.inner.modeler.settings()?;
        let provider = settings.provider.clone();
        if agreed {
            let Some(provider) = &provider else {
                return Err(CoreError::NotConfigured(
                    "choose an AI provider and a model in the settings first".to_owned(),
                ));
            };
            if !review::offered(provider.kind) {
                return Err(CoreError::InvalidInput(format!(
                    "design reviews need a model that takes pictures; {} is not offered",
                    review::provider_name(provider.kind)
                )));
            }
            settings.review.acknowledged_at_ms = Some(now_ms());
            settings.review.acknowledged_provider = Some(provider.kind);
            settings.review.acknowledged_model = Some(provider.model.clone());
        } else {
            settings.review = crate::settings::ReviewSettings::default();
        }
        self.save_settings(&settings)?;
        let _ = self.inner.store.audit(NewAudit {
            kind: "review_consent",
            name: "consent".to_owned(),
            outcome: if agreed { "agreed" } else { "withdrawn" }.to_owned(),
            detail: json!({
                "provider": provider.as_ref().map(|p| p.kind.as_str()),
                "model": provider.as_ref().map(|p| p.model.clone()),
            }),
            ..NewAudit::default()
        });
        Ok(settings)
    }

    /// The consent dialog's title and body for version `version` of a project (the one the
    /// print job at hand is bound to): what its review would send, to whom and at what cost
    /// ([`review::consent_body`]).
    pub async fn review_consent_text(
        &self,
        project_id: &str,
        version: u32,
    ) -> Result<(String, String), CoreError> {
        let settings = self.inner.modeler.settings()?;
        let provider = settings.provider.clone().ok_or_else(|| {
            CoreError::NotConfigured(
                "choose an AI provider and a model in the settings first".to_owned(),
            )
        })?;
        let detail = self.inner.modeler.version_detail(project_id, version)?;
        Ok((
            review::CONSENT_TITLE.to_owned(),
            review::consent_body(provider.kind, &provider.model, &detail.result),
        ))
    }

    /// The use table of version `version` of a project, with the guesses a person's own
    /// report of a print proves (`proven`) and what their reports say about each
    /// characteristic; `None` without a use contract.
    pub(crate) fn use_table_of(
        &self,
        project_id: &str,
        version: u32,
        result: &EngineResult,
        proven: &[crate::outcomes::ProvenGuess],
    ) -> Option<crate::purpose::UseTable> {
        let brief = result.use_brief.as_deref()?;
        let printed = self.inner.modeler.printed_of(project_id, version, result);
        crate::purpose::use_table(brief, proven, &printed)
    }

    /// What the print review offers: whether a review can run for the provider chosen now,
    /// and whether the person turned reviews on for it.
    pub(crate) fn review_offer(settings: &Settings) -> Option<ReviewOffer> {
        let provider = settings.provider.as_ref()?;
        review::offered(provider.kind).then(|| ReviewOffer {
            consented: review::consented(settings),
            model: crate::research::plain(&provider.model, 64),
        })
    }

    /// The stored review of a version, when its input is the version's input as built now.
    pub(crate) fn design_review_of(
        &self,
        project_id: &str,
        version: u32,
        result: &EngineResult,
        proven: &[crate::outcomes::ProvenGuess],
    ) -> Option<DesignReview> {
        let stored = review::stored(&self.inner.store, project_id, version)
            .ok()
            .flatten()?;
        let built = self.inner.store.version(project_id, version).ok()?;
        let entries = self.inner.store.asked_entries(project_id, version).ok()?;
        let asked = review::maker_asked(&entries, built.created_at_ms);
        let printed = self.inner.modeler.printed_of(project_id, version, result);
        let text = review::input_text(result, proven, &printed, &asked);
        review::shown(
            &stored,
            &review::input_hash(project_id, version, result, &text),
        )
        .then(|| DesignReview::of(&stored, result.use_brief.as_deref()))
    }

    /// `review_run`: a design review of version `version` of a project (the one the print job
    /// at hand is bound to), by the model chosen now, on the person's click. `run_id` is a
    /// new UUID the caller chose, so that it can stop the review with `run_cancel`. It needs
    /// their agreement for that provider and model ([`review::consented`]), and at most
    /// [`review::REVIEWS_PER_DAY`] reviews may have started on this installation in the last
    /// 24 hours ([`review::ceiling`]). One request: the version's pictures and text as
    /// [`review::input_text`] builds them, the fixed instructions, effort medium, at most
    /// [`REVIEW_MAX_TOKENS`] tokens out. The answer is read strictly and kept as an audit
    /// entry; a review that could not run (no agreement, no pictures, the agent failed) or
    /// was stopped (its time limit, `run_cancel`, its project closed) keeps nothing but the
    /// record that it started. Nothing of it changes the job, its checks or the
    /// confirmation's gate.
    pub async fn review_run(
        &self,
        project_id: &str,
        version: u32,
        run_id: &str,
    ) -> Result<DesignReview, CoreError> {
        let inner = &self.inner;
        if !is_valid_id(run_id)
            || inner.runs().contains_key(run_id)
            || inner.reviews().contains_key(run_id)
        {
            return Err(CoreError::InvalidInput(
                "a review needs a new run id (a UUID)".to_owned(),
            ));
        }
        let settings = inner.modeler.settings()?;
        let provider = settings.provider.clone().ok_or_else(|| {
            CoreError::NotConfigured(
                "choose an AI provider and a model in the settings first".to_owned(),
            )
        })?;
        if !review::offered(provider.kind) {
            return Err(CoreError::InvalidInput(format!(
                "design reviews need a model that takes pictures; {} is not offered",
                review::provider_name(provider.kind)
            )));
        }
        if !review::consented(&settings) {
            return Err(CoreError::NotConfigured(format!(
                "design reviews are off for {}: turn them on first",
                crate::research::plain(&provider.model, 64)
            )));
        }
        let now = now_ms();
        let started = inner
            .store
            .audit_times(review::START_KIND, now - review::DAY_MS)?;
        review::ceiling(&started, now).map_err(CoreError::InvalidInput)?;
        let project_id = inner.store.project(project_id)?.id;
        let detail = inner.modeler.version_detail(&project_id, version)?;
        let result = detail.result;
        let (_, proven) = inner.modeler.guesses_of(&project_id, version, &result);
        let entries = inner.store.asked_entries(&project_id, version)?;
        let asked = review::maker_asked(&entries, detail.version.created_at_ms);
        let printed = inner.modeler.printed_of(&project_id, version, &result);
        let text = review::input_text(&result, &proven, &printed, &asked);
        let hash = review::input_hash(&project_id, version, &result, &text);
        let (views, _) = review::views_for(&result);

        // Held for the whole review, in the reviewed version's chat: no message runs in this
        // project meanwhile, and the active chat does not change.
        let chat_id = inner.store.version_chat(&project_id, version)?;
        let reservation = inner.reserve_run(&project_id, &chat_id)?;
        let scope = Self::scope(&project_id);
        let size = [REVIEW_VIEW_PX, REVIEW_VIEW_PX];
        let mut images: Vec<(String, Vec<u8>)> = inner
            .modeler
            .render_version_views(&scope, &project_id, version, views.clone(), None, size)
            .await?
            .into_iter()
            .map(|view| (view.name, view.png))
            .collect();
        let (y, x) = review::section_offsets(&result);
        for (name, view, plane, offset) in [
            (SECTIONS[0], "front", SectionPlane::XZ, y),
            (SECTIONS[1], "left", SectionPlane::YZ, x),
        ] {
            let section = Some(Section { plane, offset });
            let cut = inner
                .modeler
                .render_version_views(
                    &scope,
                    &project_id,
                    version,
                    vec![view.to_owned()],
                    section,
                    size,
                )
                .await?;
            images.extend(cut.into_iter().map(|cut| (name.to_owned(), cut.png)));
        }

        let run_id = run_id.to_owned();
        let grant = inner
            .egress
            .begin_run_with_effort(
                &run_id,
                Some(&project_id),
                provider.kind,
                &provider.model,
                None,
                Some(Effort::Medium),
            )
            .await?;
        let request = RunRequest {
            run_id: run_id.clone(),
            project_id: project_id.clone(),
            chat_id,
            provider: provider.kind,
            model: provider.model.clone(),
            base_url: grant.base_url.to_owned(),
            egress_token: grant.token,
            history: Vec::new(),
            user_text: String::new(),
            max_turns: 1,
            research: Value::Null,
            research_tools: false,
            web: None,
            max_output_tokens: REVIEW_MAX_TOKENS.min(grant.max_output_tokens),
            brief: None,
            review: Some(ReviewInput {
                instructions: REVIEW_PROMPT.to_owned(),
                text,
                images,
            }),
            pictures: crate::agent::RunPictures::default(),
        };
        let run = match inner.supervisor.start_review(request) {
            Ok(run) => run,
            Err(error) => {
                inner.egress.end_run(&run_id);
                return Err(error.into());
            }
        };
        // Counted against the ceiling from here on, whatever the review's outcome.
        let _ = inner.store.audit(NewAudit {
            kind: review::START_KIND,
            name: format!("v{version}"),
            project_id: Some(project_id.clone()),
            run_id: Some(run_id.clone()),
            outcome: "started".to_owned(),
            detail: json!({"provider": provider.kind.as_str(), "model": provider.model}),
            ..NewAudit::default()
        });
        let cancel = run.cancel_handle();
        let listed = ListedReview::new(inner, &run_id, &project_id, cancel.clone());
        let wall = inner.review_wall();
        // Dropping this future (the caller went away) drops the run, which stops the agent
        // and its request.
        let wait = run.wait();
        tokio::pin!(wait);
        let waited = tokio::select! {
            answered = &mut wait => Waited::Answered(answered),
            () = tokio::time::sleep(wall) => {
                // Asked to stop, then killed after the grace period: its request ends with it.
                cancel.cancel();
                let _ = wait.await;
                Waited::TimedOut
            }
        };
        let totals = inner.egress.end_run(&run_id);
        drop(listed);
        drop(reservation);
        let answer: ReviewAnswer = match waited {
            Waited::Answered(Ok(answer)) if !answer.cancelled => answer,
            Waited::Answered(Ok(_)) => {
                return Err(CoreError::InvalidInput("the review was stopped".to_owned()));
            }
            Waited::Answered(Err(error)) => return Err(error.into()),
            Waited::TimedOut => {
                return Err(CoreError::Setup(format!(
                    "the review took longer than {} seconds and was stopped",
                    wall.as_secs()
                )));
            }
        };
        let brief = result.use_brief.as_deref();
        let (outcome, findings, dropped) = review::outcome_of(&answer, brief, &views);
        let mut usage = match &answer.usage {
            Value::Object(map) => Value::Object(map.clone()),
            _ => json!({}),
        };
        usage["llm_requests"] = json!(totals.requests);
        usage["refused_requests"] = json!(totals.refused);
        let record = ReviewRecord {
            version,
            provider: provider.kind.as_str().to_owned(),
            model: provider.model.clone(),
            views,
            input_sha256: hash,
            outcome,
            findings,
            dropped,
            usage,
            at_ms: now_ms(),
        };
        inner
            .store
            .audit(review::audit_entry(&project_id, &run_id, &record))?;
        Ok(DesignReview::of(&record, brief))
    }
}
