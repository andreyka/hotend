//! The tool gateway: the only place an agent's tool call turns into an action.
//!
//! For every call the gateway, in this order:
//! 1. counts it against the run's total, whatever becomes of it;
//! 2. looks the tool up in the registry ([`tools::tool_specs`]); there is no other tool,
//!    and none that starts a print, runs a command or reads a file. A run with web research
//!    has one more, [`tools::research_tool_spec`], which stores a checked note and nothing
//!    else; for every other run it does not exist;
//! 3. caps the size of the arguments and validates them against the tool's JSON Schema;
//! 4. applies the tool's own cap per run;
//! 5. checks state preconditions (the project exists, there is a current version);
//! 6. executes the tool through [`crate::modeling::Modeler`] or [`crate::slicing`];
//! 7. writes one audit entry with the SHA-256 of the canonical arguments and the outcome,
//!    whether the call was executed, refused, cancelled with its run or abandoned.
//!
//! The look review's views ([`Gateway::look_views`]) take another path: after a build whose
//! status is `ok` the agent process may ask once for Hotend's standard views of the new
//! version. That call is not the model's: it counts against no cap, can never be a refusal
//! and is audited with `auto: true`.
//!
//! A run may be refused only so often ([`GatewayPolicy::max_refusals_per_run`]). Beyond
//! that the session is exhausted: the agent supervisor ends the run, and until it has,
//! further refusals are only counted and reported in one summary entry
//! ([`Gateway::close_session`]), so a hostile agent cannot grow the audit log without
//! bound.
//!
//! The result is a [`ToolOutcome`]: compact text for the model, images as separate content
//! items. A failed build is a normal (`ok: true`) result that says what to fix; `ok: false`
//! means the call itself was refused or could not run.

mod compare;
mod planner;
pub mod render;
mod slicing;
pub mod tools;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

// Preserve the original gateway paths for embedders.
pub use crate::slicer as slice;
use crate::slicing::Slicing;
pub use crate::slicing::{
    PROJECT_DIR, ReviewSentence, STAND_IN_WARNING, SliceFailure, SliceOutcome, summary,
};
pub use slice::{
    CatalogueEntry, ChosenPrograms, FilamentUse, HOTEND_MADE_PREVIEWS, PlacedPiece, PlateRenders,
    ProjectExportSummary, ProjectKeys, SUPPORTS_AT_EDGE, SettingRefusal, SettingsAnswer,
    SettingsCheck, SliceBackend, SliceBed, SliceError, SliceRequest, SliceSummary, SliceWarning,
    SlicerCatalogue, SlicerInfo, SlicerInstallation,
};
pub use tools::{CHECK_IDS, RECORD_SOURCE, ToolSpec, WEB_FETCH, WEB_SEARCH};

use crate::search::run::ServiceGrant;

use crate::engine::Section;
use crate::jobs::JobScope;
use crate::modeling::{BuildReport, DesignTurn, Modeler, ModelingError};
use crate::store::{NewAudit, OTHER, PendingAudit, Step, StepKind};
use crate::util::{canonical_json, sha256_hex, truncate};

/// Longest search text the engine's `docs` op accepts (`docs.query`), in characters.
pub const MAX_DOCS_QUERY_CHARS: usize = 400;

/// The first `max` characters of `text`.
fn truncate_chars(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// Limits that apply to every tool.
#[derive(Debug, Clone)]
pub struct GatewayPolicy {
    /// Largest canonical JSON of one call's arguments.
    pub max_args_bytes: usize,
    /// Tool calls per agent run, over all tools, refused ones included.
    pub max_calls_per_run: u32,
    /// Refused calls (tool calls the gateway turned away and model requests the egress
    /// turned away) a run may make before it is ended.
    pub max_refusals_per_run: u32,
}

impl Default for GatewayPolicy {
    fn default() -> Self {
        Self {
            max_args_bytes: 256 * 1024,
            max_calls_per_run: 200,
            max_refusals_per_run: 20,
        }
    }
}

/// The look review's views, shown after every build whose status is `ok`.
pub const LOOK_VIEWS: [&str; 3] = ["iso", "front", "top"];
/// Their size in pixels. Three images of 512 x 512 are about 1 050 input tokens (a provider
/// counts about width x height / 750 per image), against about 2 360 at 768 x 768.
pub const LOOK_VIEW_PX: u32 = 512;
/// The size of the views the model asks for itself.
pub const VIEW_PX: u32 = 768;

/// The codes of calls the gateway itself turned away before anything ran.
const REFUSAL_CODES: [&str; 4] = [
    "unknown_tool",
    "arguments_too_large",
    "invalid_arguments",
    "rate_limited",
];

/// One item of a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ContentItem {
    /// Text for the model.
    Text { text: String },
    /// An image, already inlined: the agent process never reads files.
    Image {
        /// Where the image belongs in the version folder (informational).
        path: String,
        media_type: String,
        data_b64: String,
    },
}

/// Why a call was refused or could not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolFailure {
    /// Stable code: `unknown_tool`, `invalid_arguments`, `arguments_too_large`,
    /// `rate_limited`, `no_current_version`, `not_found`, `not_configured`, `no_slice`,
    /// `design_conflict`, `timeout`, `crashed`, `sandbox_unavailable`, ... (job and storage codes).
    pub code: String,
    /// What happened and what to do next, for the model.
    pub message: String,
}

/// The answer to a `tool.call`, in the wire shape of PROTOCOL.md section 5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutcome {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<ContentItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolFailure>,
}

impl ToolOutcome {
    fn text(text: String) -> Self {
        Self {
            ok: true,
            content: vec![ContentItem::Text { text }],
            error: None,
        }
    }

    fn failure(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            content: Vec::new(),
            error: Some(ToolFailure {
                code: code.to_owned(),
                message: truncate(&message.into(), 2000),
            }),
        }
    }

    /// All text items joined; handy for tests and the CLI.
    pub fn text_content(&self) -> String {
        self.content
            .iter()
            .filter_map(|item| match item {
                ContentItem::Text { text } => Some(text.as_str()),
                ContentItem::Image { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl From<ModelingError> for ToolOutcome {
    fn from(error: ModelingError) -> Self {
        Self::failure(error.code(), error.to_string())
    }
}

#[derive(Debug, Default)]
struct Counts {
    /// Calls per tool that passed the checks.
    per_tool: HashMap<&'static str, u32>,
    /// Every call received.
    total: u32,
    /// Refused calls and refused model requests.
    refused: u32,
    /// Refusals past the limit, by code: counted, not audited one by one.
    unrecorded: BTreeMap<String, u32>,
    /// The last build made a version whose status is `ok` and its views were not shown yet.
    look_pending: bool,
}

/// The calls made by one agent run in one chat of a project: its rate counters, its refusal
/// count and the switch that stops its jobs when the run ends. The run works on its chat's
/// current version from start to end, whichever chat is the active one meanwhile.
#[derive(Debug)]
pub struct RunSession {
    run_id: String,
    project_id: String,
    chat_id: String,
    counts: Mutex<Counts>,
    stop: watch::Sender<bool>,
    exhausted: watch::Sender<bool>,
    /// The run has web research: it is offered `record_source`.
    research: bool,
    /// The run's web research through a search service: it is offered `web_search` (and
    /// `web_fetch` when the grant has page reads), and the core makes the calls.
    web: Option<Arc<ServiceGrant>>,
    /// The run answers the reviewer: it is offered [`tools::FIX_TOOLS`] alone.
    fix: bool,
    /// Successive drafts in one maker message share their protected design constraints.
    design: Arc<DesignTurn>,
    /// The lines about web numbers last given to the model in this run. They are given
    /// again only when they changed.
    web_given: Mutex<String>,
}

impl RunSession {
    /// A session for one run in chat `chat_id` of a project. Create one per `agent.run`.
    pub fn new(
        run_id: impl Into<String>,
        project_id: impl Into<String>,
        chat_id: impl Into<String>,
    ) -> Self {
        Self {
            run_id: run_id.into(),
            project_id: project_id.into(),
            chat_id: chat_id.into(),
            counts: Mutex::new(Counts::default()),
            stop: watch::channel(false).0,
            exhausted: watch::channel(false).0,
            research: false,
            web: None,
            fix: false,
            design: Default::default(),
            web_given: Mutex::new(String::new()),
        }
    }

    /// Bind the maker's measurements to every design edit and comparison.
    pub(crate) fn with_design(mut self, design: Arc<DesignTurn>) -> Self {
        self.design = design;
        self
    }

    /// Says whether the run has web research. Only then the gateway knows the tool
    /// `record_source`.
    pub fn with_research(mut self, research: bool) -> Self {
        self.research = research;
        self
    }

    /// Gives the run web research through a search service: the gateway then knows
    /// `web_search` and `web_fetch`, and `record_source`.
    pub(crate) fn with_web(mut self, web: Option<Arc<ServiceGrant>>) -> Self {
        if web.is_some() {
            self.research = true;
        }
        self.web = web;
        self
    }

    /// Says whether the run answers the reviewer: the gateway then knows
    /// [`tools::FIX_TOOLS`] and no other tool, whatever else the run was given.
    pub fn with_fix(mut self, fix: bool) -> Self {
        self.fix = fix;
        self
    }

    /// Whether the run has web research.
    pub fn has_research(&self) -> bool {
        self.research
    }

    /// The run this session belongs to.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// The project the run works on.
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// The chat the run works in.
    pub fn chat_id(&self) -> &str {
        &self.chat_id
    }

    /// Ends the session: engine jobs of calls still in flight are stopped and those calls
    /// return `cancelled`. Call it when the run is over.
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }

    /// Resolves when [`Self::stop`] has been called.
    pub async fn stopped(&self) {
        let mut stop = self.stop.subscribe();
        let _ = stop.wait_for(|stop| *stop).await;
    }

    /// Resolves when the run has used up its refusals and must be ended.
    pub async fn exhausted(&self) {
        let mut exhausted = self.exhausted.subscribe();
        let _ = exhausted.wait_for(|exhausted| *exhausted).await;
    }

    /// Whether the run has used up its refusals.
    pub fn is_exhausted(&self) -> bool {
        *self.exhausted.borrow()
    }

    fn counts(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Counts one refusal. Returns whether it should still get its own audit entry.
    fn note_refusal(&self, code: &str, limit: u32) -> bool {
        let mut counts = self.counts();
        counts.refused = counts.refused.saturating_add(1);
        if counts.refused >= limit {
            self.exhausted.send_replace(true);
        }
        if counts.refused <= limit {
            return true;
        }
        let key = truncate(code, 64);
        *counts.unrecorded.entry(key).or_insert(0) += 1;
        false
    }

    fn scope(&self) -> JobScope {
        JobScope {
            project_id: Some(self.project_id.clone()),
            run_id: Some(self.run_id.clone()),
            cancel: Some(self.stop.subscribe()),
        }
    }
}

/// Whether a build earns the look review: it made a version whose status is `ok`.
fn looks_for(report: &BuildReport) -> bool {
    report.version.is_some() && report.result.status.as_str() == "ok"
}

/// The result of a views call: one line naming them, then the pictures.
fn views_outcome(
    current: Option<u32>,
    rendered: &[crate::modeling::RenderedView],
    section: Option<Section>,
) -> ToolOutcome {
    let names: Vec<&str> = rendered.iter().map(|v| v.name.as_str()).collect();
    let mut content = vec![ContentItem::Text {
        text: format!(
            "views of version {}: {}{}",
            current.unwrap_or(0),
            names.join(", "),
            section
                .map(|s| format!(" (section {:?} at {} mm)", s.plane, s.offset))
                .unwrap_or_default()
        ),
    }];
    content.extend(rendered.iter().map(|view| ContentItem::Image {
        path: format!("views/{}.png", view.name),
        media_type: "image/png".to_owned(),
        data_b64: BASE64.encode(&view.png),
    }));
    ToolOutcome {
        ok: true,
        content,
        error: None,
    }
}

struct Tool {
    spec: ToolSpec,
    validator: jsonschema::Validator,
}

/// The tool gateway. Share it behind an `Arc`.
pub struct Gateway {
    modeler: Arc<Modeler>,
    tools: Vec<Tool>,
    policy: GatewayPolicy,
    slicing: Arc<Slicing>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl Gateway {
    /// Builds the gateway and compiles every tool schema.
    pub fn new(modeler: Arc<Modeler>, policy: GatewayPolicy) -> Result<Self, String> {
        Self::with_slicing(Arc::new(Slicing::new(modeler)), policy)
    }

    pub(crate) fn with_slicing(
        slicing: Arc<Slicing>,
        policy: GatewayPolicy,
    ) -> Result<Self, String> {
        let tools = tools::tool_specs()
            .into_iter()
            .chain([tools::research_tool_spec()])
            .chain(tools::web_tool_specs())
            .map(|spec| match jsonschema::validator_for(&spec.input_schema) {
                Ok(validator) => Ok(Tool { spec, validator }),
                Err(e) => Err(format!("the schema of tool {} is invalid: {e}", spec.name)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            modeler: Arc::clone(slicing.modeler()),
            tools,
            policy,
            slicing,
        })
    }

    /// The registry: the tools of every run.
    pub fn tool_specs(&self) -> Vec<&ToolSpec> {
        self.tool_specs_for(false)
    }

    /// The `tools` list of `agent.run`: the registry, and `record_source` for a run with
    /// web research.
    pub fn tool_specs_for(&self, research: bool) -> Vec<&ToolSpec> {
        self.offered(research, false, false)
    }

    /// The `tools` list of `agent.run` for a session: the registry, `record_source` for a
    /// run with web research, and `web_search` / `web_fetch` for one whose research goes
    /// through a search service.
    pub fn tool_specs_for_session(&self, session: &RunSession) -> Vec<&ToolSpec> {
        let web = session.web.as_ref();
        let mut offered = self.offered(
            session.research,
            web.is_some(),
            web.is_some_and(|web| web.offers_fetch()),
        );
        if session.fix {
            offered.retain(|spec| tools::FIX_TOOLS.contains(&spec.name));
        }
        offered
    }

    fn offered(&self, research: bool, search: bool, fetch: bool) -> Vec<&ToolSpec> {
        self.tools
            .iter()
            .filter(|tool| match tool.spec.name {
                RECORD_SOURCE => research,
                WEB_SEARCH => search,
                WEB_FETCH => fetch,
                _ => true,
            })
            .map(|tool| &tool.spec)
            .collect()
    }

    /// The limits this gateway applies.
    pub fn policy(&self) -> &GatewayPolicy {
        &self.policy
    }

    /// Counts a refusal that happened outside the gateway (a model request the egress
    /// turned away) against the run's refusal limit.
    pub fn note_refusal(&self, session: &RunSession, code: &str) {
        session.note_refusal(code, self.policy.max_refusals_per_run);
    }

    /// Writes the summary entry for the refusals of a session that were not audited one by
    /// one. Call it once, when the run is over.
    pub fn close_session(&self, session: &RunSession) {
        let unrecorded = std::mem::take(&mut session.counts().unrecorded);
        if unrecorded.is_empty() {
            return;
        }
        let count: u32 = unrecorded.values().sum();
        let _ = self.modeler.store().audit(NewAudit {
            project_id: Some(session.project_id.clone()),
            run_id: Some(session.run_id.clone()),
            kind: "tool",
            name: "(refused calls)".to_owned(),
            args_sha256: None,
            outcome: "refused".to_owned(),
            detail: json!({"count": count, "by_code": unrecorded,
                "note": "refusals past the run's limit, counted instead of listed"}),
        });
    }

    /// The look review's views: Hotend's standard views ([`LOOK_VIEWS`], [`LOOK_VIEW_PX`])
    /// of the current version, once after each build whose status is `ok`. Asked for by the
    /// agent process, not the model, so it counts against no cap and is never a refusal;
    /// any other time it answers `not_offered`. Audited as `render_views` with `auto: true`.
    pub async fn look_views(&self, session: &RunSession) -> ToolOutcome {
        let started = std::time::Instant::now();
        let mut audit = PendingAudit::new(
            self.modeler.store(),
            NewAudit {
                project_id: Some(session.project_id.clone()),
                run_id: Some(session.run_id.clone()),
                kind: "tool",
                name: "render_views".to_owned(),
                args_sha256: None,
                outcome: String::new(),
                detail: json!({"auto": true}),
            },
        );
        let pending = std::mem::take(&mut session.counts().look_pending);
        let outcome = if !pending {
            ToolOutcome::failure(
                "not_offered",
                "Hotend's own views come only once after a build whose status is ok",
            )
        } else {
            match self.look_views_now(session).await {
                Ok(outcome) => outcome,
                Err(error) => error.into(),
            }
        };
        audit.finish(outcome.error.as_ref().map_or("ok", |e| e.code.as_str()));
        self.modeler.store().timeline_record(
            Step::new(
                &session.project_id,
                StepKind::Tool,
                "render_views",
                started.elapsed(),
            )
            .run(Some(&session.run_id))
            .auto(true)
            .ok(outcome.error.is_none()),
        );
        outcome
    }

    /// The name a tool call is recorded under in the timeline: the registry's own name of
    /// the tool, or [`OTHER`] for a name that is not in it. Never the string the agent sent.
    pub fn registered_name(&self, name: &str) -> &'static str {
        self.tools
            .iter()
            .find(|tool| tool.spec.name == name)
            .map_or(OTHER, |tool| tool.spec.name)
    }

    async fn look_views_now(&self, session: &RunSession) -> Result<ToolOutcome, ModelingError> {
        let project_id = session.project_id.as_str();
        let current = self
            .modeler
            .store()
            .chat(project_id, &session.chat_id)?
            .current_version;
        let number = current.ok_or(ModelingError::NoCurrentVersion)?;
        let views = LOOK_VIEWS.iter().map(|v| (*v).to_owned()).collect();
        let rendered = self
            .modeler
            .render_version_views(
                &session.scope(),
                project_id,
                number,
                views,
                None,
                [LOOK_VIEW_PX, LOOK_VIEW_PX],
            )
            .await?;
        Ok(views_outcome(current, &rendered, None))
    }

    /// Handles one tool call of a run. Never panics and never returns an error: every
    /// refusal is a [`ToolOutcome`] with `ok: false` and is audited like a success. If the
    /// returned future is dropped before it finishes, the entry says `abandoned`.
    pub async fn call(&self, session: &RunSession, name: &str, args: Value) -> ToolOutcome {
        let started = std::time::Instant::now();
        let canonical = canonical_json(&args);
        let args_hash = sha256_hex(canonical.as_bytes());
        let mut audit = PendingAudit::new(
            self.modeler.store(),
            NewAudit {
                project_id: Some(session.project_id.clone()),
                run_id: Some(session.run_id.clone()),
                kind: "tool",
                name: truncate(name, 64),
                args_sha256: Some(args_hash),
                outcome: String::new(),
                detail: json!({"args_bytes": canonical.len()}),
            },
        );
        let outcome = self
            .checked_call(session, name, args, canonical.len(), audit.detail())
            .await;
        let code = outcome.error.as_ref().map(|e| e.code.as_str());
        audit.finish(code.unwrap_or("ok"));
        if let Some(code) = code.filter(|code| REFUSAL_CODES.contains(code))
            && !session.note_refusal(code, self.policy.max_refusals_per_run)
        {
            // Counted in the session's summary entry instead.
            audit.suppress();
        }
        self.modeler.store().timeline_record(
            Step::new(
                &session.project_id,
                StepKind::Tool,
                self.registered_name(name),
                started.elapsed(),
            )
            .run(Some(&session.run_id))
            .ok(code.is_none()),
        );
        outcome
    }

    async fn checked_call(
        &self,
        session: &RunSession,
        name: &str,
        args: Value,
        args_bytes: usize,
        detail: &mut Value,
    ) -> ToolOutcome {
        let rate_limited = |tool_cap: Option<u32>| {
            // A web tool's calls of one run: a cap of the message, and nothing raises it.
            if let Some(cap) = tool_cap
                && matches!(name, tools::WEB_SEARCH | tools::WEB_FETCH)
            {
                return ToolOutcome::failure(
                    "rate_limited",
                    format!(
                        "this message has used all {cap} of its {name} calls, refused ones \
                         included. Do not call {name} again in this message; go on with what \
                         you found. Label missing dimensions as estimates and continue"
                    ),
                );
            }
            ToolOutcome::failure(
                "rate_limited",
                format!(
                    "this run has used up its calls{} ({} calls in total, refused ones \
                     included); finish with what you have and report to the user",
                    tool_cap
                        .map(|cap| format!(" of `{}` ({cap} of this tool)", truncate(name, 64)))
                        .unwrap_or_default(),
                    self.policy.max_calls_per_run
                ),
            )
        };
        {
            // Every call counts, before anything else is looked at.
            let mut counts = session.counts();
            counts.total = counts.total.saturating_add(1);
            if counts.total > self.policy.max_calls_per_run {
                return rate_limited(None);
            }
        }
        let offered = self.tool_specs_for_session(session);
        let tool = self
            .tools
            .iter()
            .find(|tool| tool.spec.name == name && offered.iter().any(|spec| spec.name == name));
        let Some(tool) = tool else {
            let known: Vec<&str> = offered.iter().map(|spec| spec.name).collect();
            return ToolOutcome::failure(
                "unknown_tool",
                format!(
                    "there is no tool `{}`; the tools are: {}",
                    truncate(name, 64),
                    known.join(", ")
                ),
            );
        };
        if args_bytes > self.policy.max_args_bytes {
            return ToolOutcome::failure(
                "arguments_too_large",
                format!(
                    "the arguments are {args_bytes} bytes; the limit is {}",
                    self.policy.max_args_bytes
                ),
            );
        }
        let problems: Vec<String> = tool
            .validator
            .iter_errors(&args)
            .take(3)
            .map(|error| {
                let path = error.instance_path().to_string();
                let place = if path.is_empty() {
                    "arguments".to_owned()
                } else {
                    path
                };
                format!("{place}: {}", truncate(&error.to_string(), 200))
            })
            .collect();
        if !problems.is_empty() {
            return ToolOutcome::failure("invalid_arguments", problems.join("; "));
        }
        let any_of = tool.spec.requires_any_of;
        if !any_of.is_empty() && !any_of.iter().any(|key| args.get(*key).is_some()) {
            return ToolOutcome::failure(
                "invalid_arguments",
                format!("arguments: give at least one of {}", any_of.join(", ")),
            );
        }
        {
            let mut counts = session.counts();
            let used = counts.per_tool.entry(tool.spec.name).or_insert(0);
            if *used >= tool.spec.max_calls_per_run {
                return rate_limited(Some(tool.spec.max_calls_per_run));
            }
            *used += 1;
        }
        // The run's own chat, never the active one: another chat may be shown meanwhile.
        let chat = match self
            .modeler
            .store()
            .chat(&session.project_id, &session.chat_id)
        {
            Ok(chat) => chat,
            Err(error) => return ModelingError::from(error).into(),
        };
        if tool.spec.needs_current_version && chat.current_version.is_none() {
            return ModelingError::NoCurrentVersion.into();
        }
        match self
            .execute(session, tool.spec.name, args, chat.current_version, detail)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => error.into(),
        }
    }

    async fn execute(
        &self,
        session: &RunSession,
        name: &str,
        args: Value,
        current: Option<u32>,
        detail: &mut Value,
    ) -> Result<ToolOutcome, ModelingError> {
        let scope = session.scope();
        let project_id = session.project_id.as_str();
        let chat_id = session.chat_id.as_str();
        let version_number = || current.ok_or(ModelingError::NoCurrentVersion);
        // Reviewer corrections already have a stricter whole-cycle rollback policy.
        let turn = (!session.fix).then_some(session.design.as_ref());
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        match name {
            tools::PLAN_DESIGN => Box::pin(self.plan_design(session, &args, detail)).await,
            tools::COMPARE_DESIGNS => Box::pin(self.compare_designs(session, &args, detail)).await,
            "list_features" => {
                let (version, index) = self
                    .modeler
                    .feature_index(&scope, project_id, chat_id)
                    .await?;
                detail["version"] = json!(version.number);
                detail["items"] = json!(index.items.len());
                let mut summary = format!(
                    "Version {}. Editable features (direct dependencies only). Values: {}\n",
                    version.number,
                    json!(version.params)
                );
                for item in index.items {
                    let label = if item.kind == "function" {
                        &item.signature
                    } else {
                        &item.name
                    };
                    summary.push_str(&format!("{} {}", item.kind, label));
                    if !item.dependencies.is_empty() {
                        summary.push_str(&format!(" uses {}", item.dependencies.join(", ")));
                    }
                    summary.push('\n');
                }
                if detail["items"] == 0 {
                    summary
                        .push_str("No editable features. Use write_model_code for a new design.");
                }
                Ok(ToolOutcome::text(crate::util::truncate(&summary, 16_000)))
            }
            "write_model_code" | "edit_features" => {
                // The version that is replaced: what its parameters were says which numbers
                // are new.
                let before =
                    current.and_then(|number| self.modeler.version_detail(project_id, number).ok());
                let mut report = if name == "edit_features" {
                    let edit = serde_json::from_value(args.clone())
                        .map_err(|_| ModelingError::Invalid("Invalid feature edit.".into()))?;
                    Box::pin(self.modeler.edit_features(
                        &scope,
                        project_id,
                        chat_id,
                        edit,
                        &session.design,
                    ))
                    .await?
                } else {
                    self.modeler
                        .write_in_turn(
                            &scope,
                            project_id,
                            chat_id,
                            &text("code"),
                            &text("note"),
                            turn,
                        )
                        .await?
                };
                detail["status"] = json!(report.result.status.as_str());
                detail["version"] = json!(report.version.as_ref().map(|v| v.number));
                session.counts().look_pending = looks_for(&report);
                let proven = self.proven_questions(
                    project_id,
                    report.version.as_ref().map(|v| v.number),
                    &report.result,
                );
                let dropped = self.use_sources(project_id, &mut report);
                let mut text = render::build_report_with(&report, current, &proven, &dropped);
                if report.version.is_some() {
                    // A store error here must not fail the build that succeeded.
                    let _ = crate::research::after_build(
                        self.modeler.store(),
                        project_id,
                        &session.run_id,
                        before.as_ref().map(|detail| &detail.result),
                        &report.result,
                    );
                    text.push_str(&self.web_lines(session, &report));
                }
                Ok(ToolOutcome::text(text))
            }
            "set_parameter" => {
                let value = args
                    .get("value")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::NAN);
                let mut report = self
                    .modeler
                    .set_parameter_in_turn(&scope, project_id, chat_id, &text("name"), value, turn)
                    .await?;
                detail["status"] = json!(report.result.status.as_str());
                detail["version"] = json!(report.version.as_ref().map(|v| v.number));
                session.counts().look_pending = looks_for(&report);
                // Trying a parameter changes nothing about where a number is from: the web
                // numbers are not repeated here.
                let proven = self.proven_questions(
                    project_id,
                    report.version.as_ref().map(|v| v.number),
                    &report.result,
                );
                let dropped = self.use_sources(project_id, &mut report);
                Ok(ToolOutcome::text(render::build_report_with(
                    &report, current, &proven, &dropped,
                )))
            }
            "run_checks" => {
                let only = args.get("checks").and_then(Value::as_array).map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
                let result = self
                    .modeler
                    .check_version(
                        &scope,
                        self.modeler
                            .store()
                            .version(project_id, version_number()?)?,
                        only,
                        false,
                    )
                    .await?;
                detail["status"] = json!(result.status.as_str());
                let proven = self.proven_questions(project_id, current, &result);
                Ok(ToolOutcome::text(render::checks_report_with(
                    &result,
                    current.unwrap_or(0),
                    &proven,
                )))
            }
            "render_views" => {
                let views: Vec<String> = args
                    .get("views")
                    .and_then(Value::as_array)
                    .map(|v| {
                        v.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let section: Option<Section> = match args.get("section") {
                    Some(value) => Some(
                        serde_json::from_value(value.clone())
                            .map_err(|e| ModelingError::Invalid(format!("section: {e}")))?,
                    ),
                    None => None,
                };
                let rendered = self
                    .modeler
                    .render_version_views(
                        &scope,
                        project_id,
                        version_number()?,
                        views,
                        section,
                        [VIEW_PX, VIEW_PX],
                    )
                    .await?;
                Ok(views_outcome(current, &rendered, section))
            }
            "measure" => {
                let queries = args
                    .get("queries")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let results = self
                    .modeler
                    .measure_version(&scope, project_id, version_number()?, queries)
                    .await?;
                Ok(ToolOutcome::text(render::measure_report(&results)))
            }
            "read_docs" => {
                // The schema allows a topic and a query that together are longer than
                // the engine's limit for one search text; the search needs no more.
                let query = [text("topic"), text("query")].join(" ");
                let query = truncate_chars(query.trim(), MAX_DOCS_QUERY_CHARS);
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(5) as u32;
                let (versions, docs) = self.modeler.docs(&scope, query.trim(), limit).await?;
                Ok(ToolOutcome::text(render::docs_report(&versions, &docs)))
            }
            "list_cards" => {
                // The cards are whatever the installed hotend_fit package defines, read
                // through the engine's docs index so the list always matches the runtime.
                let (versions, docs) = self.modeler.docs(&scope, render::CARDS_QUERY, 20).await?;
                if versions.get("hotend_fit").is_none_or(Option::is_none) {
                    return Ok(ToolOutcome::failure(
                        "not_installed",
                        "the feature-card library (hotend_fit) is not installed in this engine \
                         runtime, so no cards are available; model the fit features directly",
                    ));
                }
                let cards = render::card_listing(docs);
                Ok(ToolOutcome::text(render::docs_report(&versions, &cards)))
            }
            tools::LIST_COMPONENTS => {
                // The catalogue is the docstrings the installed hotend_fit writes from its
                // own component data (an introduction, then one entry per component), read
                // through the engine's docs index like the cards.
                let (versions, docs, devices) = self
                    .modeler
                    .docs_with_devices(&scope, render::COMPONENTS_QUERY, 20)
                    .await?;
                if versions.get("hotend_fit").is_none_or(Option::is_none) {
                    return Ok(ToolOutcome::failure(
                        "not_installed",
                        "the feature-card library (hotend_fit) is not installed in this engine \
                         runtime, so no components are available",
                    ));
                }
                Ok(ToolOutcome::text(render::components_report(
                    &docs, &devices,
                )))
            }
            tools::LIST_KINDS => {
                // The cards are the kind entries the installed hotend_fit writes from its own
                // card files, read through the engine's docs index like the components.
                let (versions, docs) = self.modeler.docs(&scope, render::KINDS_QUERY, 20).await?;
                if versions.get("hotend_fit").is_none_or(Option::is_none) {
                    return Ok(ToolOutcome::failure(
                        "not_installed",
                        "the feature-card library (hotend_fit) is not installed in this engine \
                         runtime, so no kind cards are available",
                    ));
                }
                Ok(ToolOutcome::text(render::kinds_report(&docs)))
            }
            "slice" => {
                let plate = args.get("plate").and_then(Value::as_u64).map(|p| p as u32);
                let number = current.ok_or(ModelingError::NoCurrentVersion)?;
                match self
                    .slicing
                    .slice_current(&scope, project_id, number, &text("profile"), plate, None)
                    .await
                {
                    Ok(outcome) => {
                        let summary = self
                            .slicing
                            .print_summary(project_id, outcome.record.version);
                        Ok(ToolOutcome::text(render::slice_report(
                            &outcome,
                            summary.block.as_deref(),
                        )))
                    }
                    Err(error) => Ok(error.into()),
                }
            }
            "propose_print" => match self.slicing.propose_print(
                project_id,
                current.ok_or(ModelingError::NoCurrentVersion)?,
                &text("note"),
                None,
            ) {
                Ok(job) => {
                    detail["pending_print_job"] = json!(job.id);
                    Ok(ToolOutcome::text(render::proposal_report(&job)))
                }
                Err(error) => Ok(error.into()),
            },
            tools::SWEEP_PARAMETERS => {
                let number = version_number()?;
                let version = self.modeler.version_detail(project_id, number)?;
                let settings = match sweep_settings(
                    &args,
                    &version.result.param_specs,
                    &version.result.params,
                ) {
                    Ok(settings) => settings,
                    Err(message) => return Ok(ToolOutcome::failure("invalid_sweep", message)),
                };
                detail["settings"] = json!(settings.len());
                let result = self
                    .modeler
                    .sweep_version(&scope, version.version, settings.clone())
                    .await?;
                if let Some(report) = &result.sweep {
                    // Losing optional review evidence must not discard the sweep result.
                    let _ = crate::review::record_sweep(
                        self.modeler.store(),
                        project_id,
                        number,
                        &session.run_id,
                        &settings,
                        report,
                        &version.result,
                    );
                }
                detail["status"] = json!(result.status.as_str());
                Ok(ToolOutcome::text(render::sweep_report(
                    &result,
                    number,
                    &version.result.params,
                    &version.result.param_specs,
                )))
            }
            tools::LIST_PRINT_PROFILES => {
                let settings = self.modeler.settings().map_err(ModelingError::from)?;
                let catalogue = self
                    .slice_backend_handle()
                    .and_then(|backend| backend.catalogue(&settings.printer_id));
                Ok(ToolOutcome::text(render::catalogue_report(
                    &settings,
                    catalogue.as_ref(),
                )))
            }
            tools::PRINT_PLAN => {
                let plate = args.get("plate").and_then(Value::as_u64).map(|p| p as u32);
                let explain = args.get("explain").and_then(Value::as_bool) == Some(true);
                // Read-only: computed from the stored layout, never stored and never laid
                // out again, so a pending print job's plan cannot change under it.
                let Some(stands) = self.modeler.plan_as_it_stands(project_id, chat_id, plate)?
                else {
                    return Ok(ToolOutcome::failure(
                        "not_prepared",
                        "the current version is not laid out on plates for the printer and \
                         material in the settings, and print_plan changes nothing; `slice` lays \
                         it out, then print_plan shows the plan",
                    ));
                };
                let reason = self.modeler.history_reason();
                let view = stands
                    .plate_plan
                    .view(&stands.preparation, reason.as_deref());
                let mut report = render::plan_report(&view, explain);
                if stands.lays_out_again {
                    report.push_str(
                        "\nNote: this plan's brim needs more room between the pieces than the \
                         layout keeps, so the next `slice` lays the version out again and the \
                         plan may change.",
                    );
                }
                Ok(ToolOutcome::text(report))
            }
            tools::SNAPSHOT_MODEL => {
                // Writes the name and nothing else: no version, no export. Like the person's
                // `snapshot_create`, it keeps the exact file of the version's print (if it
                // was printed) with the snapshot, where nothing else writes.
                let number = current.unwrap_or(0);
                let store = self.modeler.store();
                let name = text("name");
                if let Ok(taken) = store.snapshot(project_id, &name) {
                    return Ok(ToolOutcome::failure(
                        "name_taken",
                        format!(
                            "this project already has a snapshot named \"{}\" (version {}); \
                             choose another name, or ask the maker",
                            taken.name, taken.version
                        ),
                    ));
                }
                match store.create_snapshot(project_id, &name, number, &text("note")) {
                    Ok(snapshot) => {
                        detail["version"] = json!(number);
                        let kept = {
                            let (data, store, kept) = (
                                self.modeler.data().clone(),
                                Arc::clone(store),
                                snapshot.clone(),
                            );
                            tokio::task::spawn_blocking(move || {
                                crate::snapshot::keep_printed(&data, &store, &kept)
                            })
                            .await
                            .unwrap_or_else(|_| json!("not found"))
                        };
                        store.audit_snapshot(
                            &snapshot,
                            "create",
                            Some(&session.run_id),
                            "ok",
                            json!({"by": "agent", "printed_file": kept}),
                        );
                        Ok(ToolOutcome::text(render::snapshot_report(&snapshot)))
                    }
                    Err(crate::store::StoreError::Invalid(message)) => {
                        Ok(ToolOutcome::failure("invalid_name", message))
                    }
                    Err(error) => Err(error.into()),
                }
            }
            WEB_SEARCH | WEB_FETCH => {
                let Some(web) = session.web.as_ref() else {
                    return Ok(ToolOutcome::failure(
                        "unknown_tool",
                        "this run has no web research through a search service",
                    ));
                };
                let outcome = if name == WEB_SEARCH {
                    web.search(&text("query")).await
                } else {
                    web.fetch(&text("url")).await
                };
                detail["service"] = json!(web.service_name());
                Ok(match outcome {
                    // Text from the web: data for the model, framed as such by the grant.
                    Ok(text) => ToolOutcome::text(text),
                    Err(failure) => ToolOutcome::failure(failure.code, failure.message),
                })
            }
            RECORD_SOURCE => {
                Ok(
                    match crate::research::record(self.modeler.store(), project_id, &args) {
                        Ok(text) => ToolOutcome::text(text),
                        // The number was not stored; the message says what to do instead.
                        Err(error) => ToolOutcome::failure(error.code, error.message),
                    },
                )
            }
            _ => Ok(ToolOutcome::failure(
                "unknown_tool",
                "this tool has no executor",
            )),
        }
    }

    /// What the project's web numbers mean for the version that was just built, for the
    /// model: a few short lines, and only when they differ from what this run was given
    /// last. They are made here from the stored notes; the process that ran the model's
    /// script has no say in them.
    fn web_lines(&self, session: &RunSession, report: &BuildReport) -> String {
        let Ok(notes) = self.modeler.store().research_notes(&session.project_id) else {
            return String::new();
        };
        let (numbers, problems) = crate::research::web_numbers(&notes, &report.result);
        let lines = render::web_numbers(&numbers, &problems);
        let mut given = session.web_given.lock().unwrap_or_else(|p| p.into_inner());
        if *given == lines {
            return String::new();
        }
        given.clone_from(&lines);
        lines
    }

    /// Keeps of the sources of a build's brief only the research notes of the project
    /// ([`crate::purpose::resolve_from_store`]) and returns the ids it dropped, for the
    /// report; none when the notes cannot be read.
    fn use_sources(&self, project_id: &str, report: &mut BuildReport) -> Vec<String> {
        crate::purpose::resolve_from_store(&mut report.result, self.modeler.store(), project_id)
    }

    /// The questions of `result` (of version `number` of a project) that a person's own report
    /// of a print answers in full ([`crate::outcomes::proven_questions`]); none without a
    /// version.
    fn proven_questions(
        &self,
        project_id: &str,
        number: Option<u32>,
        result: &crate::engine::EngineResult,
    ) -> std::collections::BTreeSet<String> {
        let Some(number) = number else {
            return std::collections::BTreeSet::new();
        };
        let (_, proven) = self.modeler.guesses_of(project_id, number, result);
        crate::outcomes::proven_questions(result, &proven)
    }
}

/// The settings of a `sweep_parameters` call, checked against the current version's
/// parameters: every name declared, every value finite, inside the declared range and whole
/// for a count. One parameter at a time (the others as the version has them), or every
/// combination with `combine`; settings that repeat are tried once. Err is the sentence for
/// the model.
pub(crate) fn sweep_settings(
    args: &Value,
    specs: &BTreeMap<String, crate::engine::ParamSpec>,
    base: &BTreeMap<String, f64>,
) -> Result<Vec<BTreeMap<String, f64>>, String> {
    let max = crate::engine::MAX_SWEEP_SETTINGS;
    let items = args
        .get("params")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut swept: Vec<(String, Vec<f64>)> = Vec::new();
    let combine = args.get("combine").and_then(Value::as_bool) == Some(true);
    let mut baseline_added = false;
    for item in &items {
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(spec) = specs.get(name) else {
            return Err(format!(
                "the current version has no parameter `{}`; its parameters are: {}",
                truncate(name, 40),
                specs.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
        };
        if swept.iter().any(|(seen, _)| seen == name) {
            return Err(format!("`{name}` is named twice; name each parameter once"));
        }
        let number = |key: &str| item.get(key).and_then(Value::as_f64);
        let values: Vec<f64> = match (item.get("values"), number("from"), number("to")) {
            (Some(values), None, None) if item.get("steps").is_none() => values
                .as_array()
                .map(|values| values.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default(),
            // A name alone asks for an endpoint audit. Build the current setting once,
            // even when several sliders are named. Combined audits test the corners.
            (None, None, None) if item.get("steps").is_none() => {
                let (Some(low), Some(high)) = (spec.min, spec.max) else {
                    return Err(format!(
                        "`{name}` needs both a min and a max for an endpoint sweep"
                    ));
                };
                let current = base.get(name).copied().unwrap_or(spec.default);
                let mut samples = Vec::new();
                if !combine && !baseline_added {
                    samples.push(current);
                    baseline_added = true;
                }
                for endpoint in [low, high] {
                    if (combine || endpoint != current) && !samples.contains(&endpoint) {
                        samples.push(endpoint);
                    }
                }
                samples
            }
            (None, Some(from), Some(to)) => {
                let steps = item
                    .get("steps")
                    .and_then(Value::as_u64)
                    .unwrap_or(5)
                    .max(2);
                (0..steps)
                    .map(|i| from + (to - from) * i as f64 / (steps - 1) as f64)
                    .map(|value| (value * 1e6).round() / 1e6)
                    .collect()
            }
            _ => {
                return Err(format!(
                    "give `{name}` either `values` or `from` and `to` (with `steps`, 2 to 9), \
                     not both"
                ));
            }
        };
        let (low, high) = (spec.min, spec.max);
        if low.is_none() && high.is_none() {
            return Err(format!(
                "`{name}` declares no range, so it cannot be varied; give it a min and a max \
                 in PARAMS first"
            ));
        }
        for value in &values {
            let outside = !value.is_finite()
                || low.is_some_and(|low| *value < low - 1e-9)
                || high.is_some_and(|high| *value > high + 1e-9);
            if outside {
                return Err(format!(
                    "{name} = {value} is outside its declared range [{}, {}]; widen the range in \
                     PARAMS (write_model_code) to try it",
                    low.map_or("-inf".to_owned(), |v| v.to_string()),
                    high.map_or("inf".to_owned(), |v| v.to_string())
                ));
            }
            if spec.unit == "count" && value.fract() != 0.0 {
                return Err(format!("{name} is a count: {value} is not a whole number"));
            }
        }
        swept.push((name.to_owned(), values));
    }
    let mut settings: Vec<BTreeMap<String, f64>> = Vec::new();
    let mut push = |setting: BTreeMap<String, f64>| {
        if !settings.contains(&setting) {
            settings.push(setting);
        }
    };
    if combine {
        let total: usize = swept.iter().map(|(_, values)| values.len()).product();
        if total > max {
            return Err(format!(
                "every combination is {total} settings; at most {max} are built in one call"
            ));
        }
        let mut combos = vec![BTreeMap::new()];
        for (name, values) in &swept {
            combos = combos
                .into_iter()
                .flat_map(|combo: BTreeMap<String, f64>| {
                    values.iter().map(move |value| {
                        let mut next = combo.clone();
                        next.insert(name.clone(), *value);
                        next
                    })
                })
                .collect();
        }
        combos.into_iter().for_each(&mut push);
    } else {
        let total: usize = swept.iter().map(|(_, values)| values.len()).sum();
        if total > max {
            return Err(format!(
                "that is {total} settings; at most {max} are built in one call"
            ));
        }
        for (name, values) in &swept {
            for value in values {
                push(BTreeMap::from([(name.clone(), *value)]));
            }
        }
    }
    if settings.is_empty() {
        return Err("name at least one value to try".to_owned());
    }
    Ok(settings)
}

impl From<SliceFailure> for ToolOutcome {
    fn from(error: SliceFailure) -> Self {
        Self::failure(&truncate(error.code(), 64), error.to_string())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::engine::ParamSpec;

    /// The build report's sources: a source the project has no note of is named as such, but
    /// when the notes cannot be read none is, and the sources stay as declared.
    #[test]
    fn a_build_report_drops_no_source_when_the_notes_cannot_be_read() {
        let result = crate::modeling::use_source_tests::result();
        let (_tmp, modeler, project) = crate::testutil::offline_version(&result);
        let gateway = Gateway::new(Arc::clone(&modeler), GatewayPolicy::default()).unwrap();
        let report = || BuildReport {
            version: None,
            result: serde_json::from_value(result.clone()).unwrap(),
            printability: None,
            verdict_rows: Vec::new(),
            print_rows: None,
        };
        let mut read = report();
        assert_eq!(gateway.use_sources(&project, &mut read), ["r1", "r9"]);
        modeler.store().break_research_notes();
        let mut unread = report();
        assert!(gateway.use_sources(&project, &mut unread).is_empty());
        let brief = unread.result.use_brief.as_deref().unwrap();
        assert_eq!(brief.sources, ["r1", "r9"]);
        assert!(brief.hosts.is_empty());
        let text =
            render::build_report_with(&unread, None, &std::collections::BTreeSet::new(), &[]);
        assert!(!text.contains("not a research note"), "{text}");
    }

    fn specs() -> BTreeMap<String, ParamSpec> {
        let spec = |min: Option<f64>, max: Option<f64>, unit: &str| ParamSpec {
            default: 2.0,
            min,
            max,
            unit: unit.to_owned(),
            label: "x".to_owned(),
            provenance: "style".to_owned(),
            source: None,
        };
        BTreeMap::from([
            ("wall".to_owned(), spec(Some(0.8), Some(3.0), "mm")),
            ("depth".to_owned(), spec(Some(30.0), Some(80.0), "mm")),
            ("holes".to_owned(), spec(Some(1.0), Some(6.0), "count")),
            ("cable".to_owned(), spec(None, None, "mm")),
        ])
    }

    fn one(name: &str, value: f64) -> BTreeMap<String, f64> {
        BTreeMap::from([(name.to_owned(), value)])
    }

    #[test]
    fn a_name_only_audit_covers_the_current_setting_once_and_each_endpoint() {
        let base = BTreeMap::from([("wall".into(), 2.4), ("depth".into(), 80.0)]);
        let mut request = json!({"params":[{"name":"wall"},{"name":"depth"},{"name":"holes"}]});
        assert_eq!(
            sweep_settings(&request, &specs(), &base).unwrap(),
            [
                one("wall", 2.4),
                one("wall", 0.8),
                one("wall", 3.0),
                one("depth", 30.0),
                one("holes", 1.0),
                one("holes", 6.0)
            ]
        );
        request["combine"] = json!(true);
        let corners = sweep_settings(&request, &specs(), &base).unwrap();
        assert_eq!(corners.len(), 8);
        assert!(corners.iter().all(|s| s.len() == 3 && s["wall"] != 2.4));
        let fixed = json!({"params":[{"name":"cable"}]});
        assert!(
            sweep_settings(&fixed, &specs(), &base)
                .unwrap_err()
                .contains("min and a max")
        );
        let six: BTreeMap<_, _> = (0..6)
            .map(|i| (format!("p{i}"), specs()["wall"].clone()))
            .collect();
        let mut all = json!({"params":six.keys().map(|k| json!({"name":k})).collect::<Vec<_>>()});
        assert_eq!(sweep_settings(&all, &six, &base).unwrap().len(), 13);
        all["combine"] = json!(true);
        assert!(
            sweep_settings(&all, &six, &base)
                .unwrap_err()
                .contains("64 settings")
        );
    }

    #[test]
    fn a_sweep_tries_one_parameter_at_a_time_or_every_combination() {
        let settings = sweep_settings(
            &json!({"params": [{"name": "wall", "from": 1.0, "to": 3.0, "steps": 3},
                               {"name": "depth", "values": [30, 60, 60]}]}),
            &specs(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            settings,
            [
                one("wall", 1.0),
                one("wall", 2.0),
                one("wall", 3.0),
                one("depth", 30.0),
                one("depth", 60.0)
            ]
        );
        let combined = sweep_settings(
            &json!({"combine": true, "params": [{"name": "wall", "values": [1, 2]},
                                                {"name": "holes", "values": [1, 2, 3]}]}),
            &specs(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(combined.len(), 6);
        assert!(combined.iter().all(|setting| setting.len() == 2));
    }

    #[test]
    fn a_sweep_outside_the_declared_ranges_or_too_large_is_refused_with_the_reason() {
        let refused = |args: Value| sweep_settings(&args, &specs(), &BTreeMap::new()).unwrap_err();
        assert!(
            refused(json!({"params": [{"name": "colour", "values": [1]}]}))
                .contains("no parameter `colour`")
        );
        assert!(
            refused(json!({"params": [{"name": "wall", "values": [0.5]}]}))
                .contains("outside its declared range [0.8, 3]")
        );
        assert!(
            refused(json!({"params": [{"name": "holes", "values": [2.5]}]}))
                .contains("not a whole number")
        );
        assert!(
            refused(json!({"params": [{"name": "cable", "values": [10]}]}))
                .contains("declares no range")
        );
        assert!(
            refused(json!({"params": [{"name": "wall", "values": [1], "from": 1}]}))
                .contains("either `values` or `from` and `to`")
        );
        assert!(
            refused(json!({"params": [{"name": "wall", "values": [1]},
                                          {"name": "wall", "values": [2]}]}))
            .contains("named twice")
        );
        let many = json!({"combine": true, "params": [
            {"name": "wall", "from": 1, "to": 3, "steps": 5},
            {"name": "depth", "from": 30, "to": 80, "steps": 5}]});
        assert!(refused(many).contains("25 settings; at most 16"));
        let sum = json!({"params": [
            {"name": "wall", "from": 1, "to": 3, "steps": 9},
            {"name": "depth", "from": 30, "to": 80, "steps": 9}]});
        assert!(refused(sum).contains("18 settings; at most 16"));
    }
}
