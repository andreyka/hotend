//! The design review's operations on the core ([`crate::review`]): turning reviews off, running
//! one on a person's click, and what the print review shows of it.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Core, CoreError, Inner};
use crate::agent::{CancelHandle, ReviewAnswer, ReviewInput, RunRequest};
use crate::egress::{Effort, PictureGrant};
use crate::engine::EngineResult;
use crate::review::references;
use crate::review::{
    self, DesignReview, REVIEW_PROMPT, REVIEW_VIEW_PX, ReviewOffer, ReviewRecord, Sections,
};
use crate::settings::Settings;
use crate::store::NewAudit;
use crate::util::{is_valid_id, now_ms};

/// The longest a review may take before it is stopped.
pub(super) fn review_wall() -> Duration {
    Duration::from_secs(3600.max(crate::resources::geometry_seconds() + 600))
}

/// A review in progress, listed so that `run_cancel` and closing its project can stop it;
/// unlisted when the review ends, on every path.
struct ListedReview<'a> {
    inner: &'a Inner,
    run_id: String,
}

impl<'a> ListedReview<'a> {
    /// `project_id` is the project whose closing stops it; `None` for one that goes on.
    fn new(inner: &'a Inner, run_id: &str, project_id: Option<&str>, cancel: CancelHandle) -> Self {
        inner
            .reviews()
            .insert(run_id.to_owned(), (project_id.map(str::to_owned), cancel));
        Self {
            inner,
            run_id: run_id.to_owned(),
        }
    }
}

impl Drop for ListedReview<'_> {
    fn drop(&mut self) {
        self.inner.reviews().remove(&self.run_id);
    }
}

/// How a review's wait ended.
enum Waited {
    Answered(Result<ReviewAnswer, crate::agent::AgentError>),
    /// The time limit passed; the review was cancelled and has ended.
    TimedOut,
}

impl Inner {
    /// The CLI can request a review for just this invocation. Never write that
    /// choice back, or override a saved or historical opt-out.
    pub(super) fn review_settings(&self) -> Result<Settings, CoreError> {
        let mut settings = self.modeler.settings()?;
        if self.review_cycle
            && self.review_fix_rounds.is_some()
            && settings.review.automatic.is_none()
            && !settings.review.withdrawn
        {
            settings.review.automatic = Some(true);
        }
        if let Some(selective) = self.review_selective {
            settings.review.selective = selective;
        }
        Ok(settings)
    }
}

impl Core {
    /// Local vision reviewers use the same keyless loopback route as local designers.
    pub(super) async fn review_key_ready(
        &self,
        kind: crate::egress::ProviderKind,
    ) -> Result<bool, CoreError> {
        if kind.rule().auth == crate::egress::providers::Auth::None {
            return Ok(true);
        }
        self.provider_key_status(kind).await
    }

    /// `reviews_off`: turns design reviews off, by hand and automatic alike, and records that
    /// the person did.
    pub async fn reviews_off(&self) -> Result<Settings, CoreError> {
        let mut settings = self.inner.modeler.settings()?;
        settings.review.automatic = Some(false);
        self.save_settings(&settings)?;
        let (kind, name) = review::SWITCH_AUDIT;
        let _ = self.inner.store.audit(NewAudit {
            kind,
            name: name.to_owned(),
            outcome: "withdrawn".to_owned(),
            ..NewAudit::default()
        });
        Ok(settings)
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
        let evidence = crate::purpose::use_proofs(result, proven);
        crate::purpose::use_table(brief, &evidence, &printed)
    }

    /// What the print review offers: whether there is a reviewer, whether reviews are on, and
    /// the reviewer's model.
    pub(crate) fn review_offer(settings: &Settings) -> Option<ReviewOffer> {
        let provider = review::reviewer(settings)?;
        Some(ReviewOffer {
            consented: settings.review.on(),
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
        let settings = self.inner.modeler.settings().ok()?;
        let (mut text, refs, sections) = self.saved_review_input(
            project_id,
            version,
            result,
            proven,
            &settings,
            references::Budget::stored(&stored.views),
        )?;
        if stored.usage["selective"] == true {
            text = review::selective::input(result, text);
        }
        review::shown(
            &stored,
            &refs.hash(review::input_hash_at(
                project_id, version, result, &text, sections,
            )),
        )
        .then(|| DesignReview::of(&stored, result.use_brief.as_deref()))
    }

    /// Detect a correction that returned to a design this cycle already reviewed.
    /// The geometry must match byte for byte *and* the reviewer's evidence must match.
    /// A new maker message or a manual review never consults this history.
    pub(super) fn repeated_review<'a>(
        &self,
        project_id: &str,
        version: u32,
        previous: &'a [ReviewRecord],
    ) -> Option<&'a ReviewRecord> {
        let settings = self.inner.review_settings().ok()?;
        let provider = review::reviewer(&settings).filter(|_| settings.review.on())?;
        let detail = self
            .inner
            .modeler
            .version_detail(project_id, version)
            .ok()?;
        if !detail.files.as_ref()?.step_verified() {
            return None;
        }
        let (text, refs, sections) = self.saved_review_input(
            project_id,
            version,
            &detail.result,
            &detail.proven,
            &settings,
            // Check every eligible reference. If a previous request left one out
            // for lack of room, err on the side of a fresh review.
            references::Budget::remaining(usize::MAX, &[]),
        )?;
        previous.iter().rev().find(|old| {
            if old.outcome != "ok"
                || old.dropped != 0
                || old.provider != provider.kind.as_str()
                || old.model != provider.model
            {
                return false;
            }
            // Normalize only the version number for this comparison. The stored
            // hash and the display of a review remain bound to its actual version.
            let hash =
                review::input_hash_at(project_id, old.version, &detail.result, &text, sections);
            review::shown(old, &refs.hash(hash))
                && self
                    .inner
                    .modeler
                    .same_shape(project_id, old.version, version)
        })
    }

    /// Rebuild the version's own review input, without any earlier rounds.
    fn saved_review_input(
        &self,
        project_id: &str,
        version: u32,
        result: &EngineResult,
        proven: &[crate::outcomes::ProvenGuess],
        settings: &Settings,
        budget: references::Budget,
    ) -> Option<(String, references::References, Sections)> {
        let built = self.inner.store.version(project_id, version).ok()?;
        let entries = self.inner.store.asked_entries(project_id, version).ok()?;
        let mut goal = review::maker_goal(&entries, built.created_at_ms);
        let chat_id = self.inner.store.version_chat(project_id, version).ok()?;
        let refs = references::load(
            &self.inner.data,
            project_id,
            &chat_id,
            settings,
            &mut goal,
            budget,
        );
        let printed = self.inner.modeler.printed_of(project_id, version, result);
        let files = self.inner.modeler.review_files_of(project_id, version)?;
        let samples = review::sampled_settings(&self.inner.store, project_id, version).ok()?;
        let source = self.inner.modeler.step_summary(project_id).ok()?;
        let text = review::input_for_project(
            result,
            proven,
            &printed,
            &goal.lines,
            Some(&files),
            &samples,
            source.as_deref(),
        );
        Some((text, refs, Sections::for_model(result, Some(&files))))
    }

    /// `review_run`: a design review of version `version` of a project (the one the print job
    /// at hand is bound to), by the reviewer's model ([`review::reviewer`]), on the person's
    /// click. `run_id` is a new UUID the caller chose, so that it can stop the review with
    /// `run_cancel`. It is refused while reviews are off, and at most
    /// [`review::REVIEWS_PER_DAY`] reviews may have started on this installation in the last
    /// 24 hours ([`review::ceiling`]). One request: the version's pictures and text as
    /// [`review::input_text`] builds them, the fixed instructions, effort medium, at most
    /// [`review::limits_of`] tokens out. The answer is read strictly and kept as an audit
    /// entry; a review that could not run (reviews off, no pictures, the agent failed) or
    /// was stopped (its time limit, `run_cancel`, its project closed) keeps nothing but the
    /// record that it started. Nothing of it changes the job, its checks or the
    /// confirmation's gate.
    pub async fn review_run(
        &self,
        project_id: &str,
        version: u32,
        run_id: &str,
    ) -> Result<DesignReview, CoreError> {
        let (record, brief) = self
            .review_version(project_id, version, run_id, &[], None, false)
            .await?;
        Ok(DesignReview::of(&record, brief.as_deref()))
    }

    /// One review of a version as [`Core::review_run`] describes it, with the earlier rounds
    /// of the same cycle (`earlier`, none for a review on a click) after the version's own
    /// input; what was kept, and the version's brief. A review of a cycle (`in_cycle`) goes
    /// on when the person leaves the project.
    pub(crate) async fn review_version(
        &self,
        project_id: &str,
        version: u32,
        run_id: &str,
        earlier: &[review::EarlierRound],
        cycle_budget: Option<std::sync::Arc<crate::egress::MessageBudget>>,
        selective: bool,
    ) -> Result<(ReviewRecord, Option<Box<crate::engine::UseBrief>>), CoreError> {
        let inner = &self.inner;
        if !is_valid_id(run_id)
            || inner.runs().contains_key(run_id)
            || inner.reviews().contains_key(run_id)
        {
            return Err(CoreError::InvalidInput(
                "a review needs a new run id (a UUID)".to_owned(),
            ));
        }
        let settings = inner.review_settings()?;
        let provider = match (review::reviewer(&settings), &settings.provider) {
            (Some(reviewer), _) => reviewer.clone(),
            (None, None) => {
                return Err(CoreError::NotConfigured(
                    "choose an AI provider and a model in the settings first".to_owned(),
                ));
            }
            (None, Some(provider)) => {
                return Err(CoreError::InvalidInput(format!(
                    "choose an image-capable model explicitly in reviewer settings for {}",
                    review::provider_name(provider.kind)
                )));
            }
        };
        if !settings.review.on() {
            return Err(CoreError::NotConfigured(
                "design reviews are off: turn them on in the settings first".to_owned(),
            ));
        }
        let now = now_ms();
        let started = inner
            .store
            .audit_times(review::START_KIND, now - review::DAY_MS)?;
        review::ceiling(&started, now).map_err(CoreError::InvalidInput)?;
        // The reviewer may have a provider of its own, whose key is another one than the
        // designer's: asked for before anything is drawn or sent.
        if !self.review_key_ready(provider.kind).await? {
            return Err(CoreError::NotConfigured(format!(
                "there is no key for {}, the reviewer's AI provider: add it in the settings first",
                review::provider_name(provider.kind)
            )));
        }
        let project_id = inner.store.project(project_id)?.id;
        let detail = inner.modeler.version_detail(&project_id, version)?;
        let result = detail.result;
        let (_, proven) = inner.modeler.guesses_of(&project_id, version, &result);
        let entries = inner.store.asked_entries(&project_id, version)?;
        let mut goal = review::maker_goal(&entries, detail.version.created_at_ms);
        let printed = inner.modeler.printed_of(&project_id, version, &result);
        let files = self
            .files_for_review(&project_id, version, detail.files)
            .await?;
        if !files.step_verified() {
            return Err(CoreError::InvalidInput(
                "The reviewer needs a verified STEP. Check the file comparison and retry."
                    .to_owned(),
            ));
        }
        let samples = review::sampled_settings(&inner.store, &project_id, version)?;
        let source = inner.modeler.step_summary(&project_id)?;
        let (mut views, _) = review::views_for(&result);

        // Held for the whole review, in the reviewed version's chat: no message runs in this
        // project meanwhile, and the active chat does not change.
        let chat_id = inner.store.version_chat(&project_id, version)?;
        let in_cycle = cycle_budget.is_some();
        let voice = if in_cycle {
            super::Voice::Reviewer
        } else {
            super::Voice::Maker
        };
        let reservation = inner.reserve_run(&project_id, &chat_id, voice)?;
        let scope = Self::scope(&project_id);
        let size = [REVIEW_VIEW_PX, REVIEW_VIEW_PX];
        let mut images: Vec<(String, Vec<u8>)> = inner
            .modeler
            .render_version_views(&scope, &project_id, version, views.clone(), None, size)
            .await?
            .into_iter()
            .map(|view| (view.name, view.png))
            .collect();
        let sections = Sections::for_model(&result, Some(&files));
        for (name, view, section) in sections.views() {
            let cut = inner
                .modeler
                .render_version_views(
                    &scope,
                    &project_id,
                    version,
                    vec![view.to_owned()],
                    Some(section),
                    size,
                )
                .await?;
            images.extend(cut.into_iter().map(|cut| (name.to_owned(), cut.png)));
        }

        let known = crate::attachments::project_known(&inner.data, &project_id)?;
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
        let access = super::turn::RunAccess::new(&inner.egress, &run_id);

        // Rendering and credential lookup can be slow. Recheck both the
        // destination and photo agreement after the last await before launch.
        let current = inner.review_settings()?;
        if !current.review.on()
            || review::reviewer(&current) != Some(&provider)
            || (in_cycle && selective != current.review.selective)
        {
            return Err(CoreError::InvalidInput(
                "Review settings changed. Start the review again.".to_owned(),
            ));
        }
        let refs = references::load(
            &inner.data,
            &project_id,
            &chat_id,
            &current,
            &mut goal,
            references::Budget::remaining(inner.egress.max_request_bytes(), &images),
        );
        let mut text = review::input_for_project(
            &result,
            &proven,
            &printed,
            &goal.lines,
            Some(&files),
            &samples,
            source.as_deref(),
        );
        if selective {
            text = review::selective::input(&result, text);
        }
        // Earlier rounds belong to the cycle, not to the version's own input.
        let hash = refs.hash(review::input_hash_at(
            &project_id,
            version,
            &result,
            &text,
            sections,
        ));
        text.push_str(&review::earlier_text(earlier, result.use_brief.as_deref()));
        let pictures = PictureGrant {
            known,
            granted: refs.digests.into_iter().collect(),
        };
        views.extend(refs.images.iter().map(|(name, _)| name.clone()));
        images.extend(refs.images);

        if !inner.egress.grant_pictures(&run_id, pictures) {
            return Err(crate::egress::EgressError::NotAuthorised.into());
        }
        let budget = cycle_budget.unwrap_or_else(|| crate::egress::MessageBudget::new(&current));
        inner.egress.bind_budget(&run_id, budget.clone())?;
        let (max_tokens, thinking_level) = review::limits_of(provider.kind, &provider.model);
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
            design: Default::default(),
            max_turns: 1,
            research: Value::Null,
            research_tools: false,
            web: None,
            max_output_tokens: max_tokens.min(grant.max_output_tokens),
            brief: None,
            review: Some(ReviewInput {
                instructions: if selective {
                    review::selective::INSTRUCTIONS.to_owned()
                } else {
                    REVIEW_PROMPT.to_owned()
                },
                text,
                images,
                thinking_level,
            }),
            pictures: crate::agent::RunPictures::default(),
            fix: false,
        };
        let run = inner.supervisor.start_review(request)?;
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
        let closes_with = (!in_cycle).then_some(project_id.as_str());
        let listed = ListedReview::new(inner, &run_id, closes_with, cancel.clone());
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
        let totals = access.finish();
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
        let mut places = views.clone();
        if selective {
            places.extend(review::selective::labels(&result));
        }
        let (outcome, read) =
            review::outcome_of(&answer, brief, &places, review::earlier_count(earlier));
        let mut usage = match &answer.usage {
            Value::Object(map) => Value::Object(map.clone()),
            _ => json!({}),
        };
        if selective {
            usage["selective"] = json!(true);
        }
        usage["llm_requests"] = json!(totals.requests);
        usage["refused_requests"] = json!(totals.refused);
        budget.audit(&mut usage);
        let record = ReviewRecord {
            version,
            provider: provider.kind.as_str().to_owned(),
            model: provider.model.clone(),
            views,
            input_sha256: hash,
            outcome,
            verdict: read.verdict.to_owned(),
            findings: read.findings,
            dropped: read.dropped,
            usage,
            status: answer.status,
            at_ms: now_ms(),
        };
        inner
            .store
            .audit(review::audit_entry(&project_id, &run_id, &record))?;
        Ok((record, result.use_brief))
    }
}
