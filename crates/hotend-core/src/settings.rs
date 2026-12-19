//! User settings kept in the store. Nothing secret lives here: provider keys are in the
//! secret store and are never part of a settings value.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::egress::{Effort, ProviderKind, research};
use crate::engine::MaterialContext;
use crate::profiles::DEFAULT_PRINTER_ID;
use crate::search::SearchSource;

/// Settings key under which the whole document is stored.
pub(crate) const SETTINGS_KEY: &str = "app";

/// Which model the agent talks to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSettings {
    pub kind: ProviderKind,
    /// The provider's model name, as the user typed or picked it.
    pub model: String,
}

impl ProviderSettings {
    /// Checks the model's name; `what` names the setting in the refusal.
    fn validate(&self, what: &str) -> Result<(), String> {
        let ok = !self.model.is_empty()
            && self.model.len() <= 200
            && self.model.chars().all(|c| c.is_ascii_graphic());
        if ok {
            Ok(())
        } else {
            Err(format!(
                "{what}.model must be 1 to 200 printable characters"
            ))
        }
    }
}

/// The design reviewer ([`crate::review`]): who reviews, whether reviews are on, and how many
/// rounds of review and correction one message may take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReviewSettings {
    /// The reviewer's own provider and model; `None` for the same model as the designer's
    /// ([`Settings::provider`]), in a conversation of its own.
    pub provider: Option<ProviderSettings>,
    /// Automatic reviews require an explicit opt-in. Missing and legacy unset choices are off.
    pub automatic: Option<bool>,
    /// Limit automatic reviews to designs with a specific reason for an independent check.
    /// Inactive unless automatic review is explicitly enabled. Older opt-ins keep full review.
    pub selective: bool,
    /// The most rounds in which the designer answers the reviewer's doubts, 0 to
    /// [`MAX_FIX_ROUNDS`]; 0 reviews and reports only.
    pub fix_rounds: u32,
    /// Whether the person's last answer about design reviews, kept in the audit, was to turn
    /// them off. Filled in by the core when it reads the settings; never stored, and whatever
    /// is sent here is dropped.
    pub withdrawn: bool,
    /// What a person should know of the reviewer as it is set up now, one sentence each: what
    /// a review costs and the daily limits. Like [`ReviewSettings::withdrawn`] filled in by
    /// the core when it reads the settings, never stored and dropped when sent.
    pub about: Vec<String>,
    /// Kept by builds that asked for an agreement before the first review. Read so that
    /// their settings load; nothing is decided by them.
    pub acknowledged_at_ms: Option<i64>,
    pub acknowledged_provider: Option<ProviderKind>,
    pub acknowledged_model: Option<String>,
}

/// The most rounds of [`ReviewSettings::fix_rounds`].
pub const MAX_FIX_ROUNDS: u32 = 5;

impl Default for ReviewSettings {
    fn default() -> Self {
        Self {
            provider: None,
            automatic: None,
            selective: false,
            fix_rounds: 3,
            withdrawn: false,
            about: Vec::new(),
            acknowledged_at_ms: None,
            acknowledged_provider: None,
            acknowledged_model: None,
        }
    }
}

impl ReviewSettings {
    /// Whether reviews are on.
    pub fn on(&self) -> bool {
        self.automatic == Some(true)
    }

    fn validate(&self) -> Result<(), String> {
        if self.fix_rounds > MAX_FIX_ROUNDS {
            return Err(format!(
                "review.fix_rounds must be between 0 and {MAX_FIX_ROUNDS}"
            ));
        }
        let Some(provider) = &self.provider else {
            return Ok(());
        };
        // Choosing a separate reviewer explicitly allows a vision-capable
        // local model. A local designer alone never opts in to picture input.
        provider.validate("review.provider")
    }
}

/// The person's agreement that pictures they attach to a message go to an AI provider, given
/// in Hotend's dialog that names the provider: one per provider. Set by `attachment_consent`
/// only; no setting sends pictures by itself, each goes on the person's own Send.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PictureSettings {
    pub consents: Vec<PictureConsent>,
}

/// One agreement of [`PictureSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PictureConsent {
    pub provider: ProviderKind,
    pub at_ms: i64,
    /// Older dialogs named chat messages only. Those agreements stay valid
    /// for chat but never extend to a separate review request.
    #[serde(default)]
    pub review_references: bool,
}

impl PictureSettings {
    /// A fresh, provider-specific agreement covering design reviews.
    pub(crate) fn review_since(&self, provider: ProviderKind) -> Option<i64> {
        self.consents
            .iter()
            .find(|c| c.provider == provider && c.review_references)
            .map(|c| c.at_ms)
    }

    /// Whether the person agreed that pictures go to `provider`.
    pub fn consented(&self, provider: ProviderKind) -> bool {
        self.consents.iter().any(|c| c.provider == provider)
    }
}

/// The choices of AI checks per print ([`CameraSettings::ai_checks_per_print`]).
pub const AI_CHECKS_PER_PRINT: [u32; 3] = [3, 5, 10];

/// The printer's camera ([`crate::camera`]). Off until the person sets it up: the video
/// decoder is fetched on their own press, and live view is switched on at the printer.
/// `ai_check` is the one standing agreement that stills taken during a print the person
/// started go to their own model for a look, at most `ai_checks_per_print` times a print.
/// The local camera and the agreement to share stills are separate opt-ins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CameraSettings {
    /// Whether Hotend uses the camera at all.
    pub enabled: bool,
    /// Whether stills taken during a print go to the person's model for a look.
    pub ai_check: bool,
    /// How many looks a print gets at most: one of [`AI_CHECKS_PER_PRINT`].
    pub ai_checks_per_print: u32,
    /// Whether the person dismissed the offer to set the camera up.
    pub offer_dismissed: bool,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            ai_check: false,
            ai_checks_per_print: 5,
            offer_dismissed: false,
        }
    }
}

/// How the assistant may use the provider's web search and web fetch. These are the limits
/// for every project; a project can switch research off or narrow it (see
/// [`crate::research::ProjectResearch`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ResearchSettings {
    /// Whether a project that says nothing has research on.
    pub default_on: bool,
    /// When the person agreed that search queries and page addresses leave this computer
    /// for the provider. `None` until they do: no run gets research before that.
    pub acknowledged_at_ms: Option<i64>,
    /// Where research comes from: the provider's own search (`built_in`, the default),
    /// `keenable`, `tavily` or `off`. Changed with `Core::research_source_set`.
    pub source: SearchSource,
    /// The source the agreement of `acknowledged_at_ms` was given for. An agreement covers
    /// that source only; `None` (an agreement from before sources existed) means `built_in`.
    /// Set by `research_consent` only.
    pub acknowledged_source: Option<SearchSource>,
    /// Searches the assistant may run while answering one message.
    pub searches_per_turn: u32,
    /// Pages it may read while answering one message; 0 for search only.
    pub fetches_per_turn: u32,
    /// Searches per project, over all messages.
    pub searches_per_project: u32,
    /// Pages read per project, over all messages.
    pub fetches_per_project: u32,
    /// Most tokens of one fetched page that reach the model.
    pub max_content_tokens: u32,
    /// Largest single web result kept in the conversation, in bytes.
    pub max_result_bytes: usize,
    /// Most web result bytes a project's conversation may collect.
    pub max_project_result_bytes: u64,
    /// How long the provider keeps the prompt cache of a research conversation: `5m` or `1h`.
    pub cache_ttl: String,
}

impl Default for ResearchSettings {
    fn default() -> Self {
        Self {
            default_on: true,
            acknowledged_at_ms: None,
            source: SearchSource::BuiltIn,
            acknowledged_source: None,
            searches_per_turn: 15,
            fetches_per_turn: 10,
            searches_per_project: 40,
            fetches_per_project: 30,
            max_content_tokens: 6000,
            max_result_bytes: research::DEFAULT_RESULT_BYTES,
            max_project_result_bytes: 768 * 1024,
            cache_ttl: "1h".to_owned(),
        }
    }
}

impl ResearchSettings {
    fn validate(&self) -> Result<(), String> {
        let per_turn = 1..=research::MAX_USES_PER_TURN;
        if !per_turn.contains(&self.searches_per_turn)
            || self.fetches_per_turn > research::MAX_USES_PER_TURN
        {
            return Err(format!(
                "research.searches_per_turn must be between 1 and {max} and \
                 research.fetches_per_turn between 0 and {max}",
                max = research::MAX_USES_PER_TURN
            ));
        }
        if !(1..=MAX_RESEARCH_PER_PROJECT).contains(&self.searches_per_project)
            || self.fetches_per_project > MAX_RESEARCH_PER_PROJECT
        {
            return Err(format!(
                "research.searches_per_project must be between 1 and \
                 {MAX_RESEARCH_PER_PROJECT} and research.fetches_per_project between 0 and \
                 {MAX_RESEARCH_PER_PROJECT}"
            ));
        }
        if !research::CONTENT_TOKENS.contains(&self.max_content_tokens) {
            return Err(format!(
                "research.max_content_tokens must be between {} and {}",
                research::CONTENT_TOKENS.start(),
                research::CONTENT_TOKENS.end()
            ));
        }
        if !research::RESULT_BYTES.contains(&self.max_result_bytes)
            || !(self.max_result_bytes as u64..=64 * 1024 * 1024)
                .contains(&self.max_project_result_bytes)
        {
            return Err(format!(
                "research.max_result_bytes must be between {} and {}, and \
                 research.max_project_result_bytes between that and 64 MB",
                research::RESULT_BYTES.start(),
                research::RESULT_BYTES.end()
            ));
        }
        if !["5m", "1h"].contains(&self.cache_ttl.as_str()) {
            return Err("research.cache_ttl must be `5m` or `1h`".into());
        }
        if self.acknowledged_source == Some(SearchSource::Off) {
            return Err("research.acknowledged_source cannot be `off`".into());
        }
        Ok(())
    }
}

/// Most searches or fetches a project may be allowed.
pub const MAX_RESEARCH_PER_PROJECT: u32 = 200;

/// The setting that says which defaults of the research caps the stored settings follow.
pub(crate) const RESEARCH_DEFAULTS_KEY: &str = "research_defaults";

/// The defaults of the research caps now: 2 since the caps went from 3 searches and 2 page
/// reads per message, 8 and 6 per project and 1.5 MiB of stored results to the defaults of
/// [`ResearchSettings::default`] (15 and 10 per message, 40 and 30 per project, 768 kB). The
/// values between (10, 6, 20, 12) were never released, so no stored settings hold them.
pub(crate) const RESEARCH_DEFAULTS: u64 = 2;

/// The research caps whose default changed with [`RESEARCH_DEFAULTS`] 2: the field and its
/// earlier default.
const EARLIER_RESEARCH_DEFAULTS: [(&str, u64); 5] = [
    ("searches_per_turn", 3),
    ("fetches_per_turn", 2),
    ("searches_per_project", 8),
    ("fetches_per_project", 6),
    ("max_project_result_bytes", 1536 * 1024),
];

/// Moves the research caps of a stored settings document that still hold their earlier
/// default to today's default; a cap with any other value is the person's own and stays.
/// The whole document is stored whenever any setting is saved, so an untouched default is
/// stored as a number too: a cap that holds exactly the earlier default is taken for one.
/// A cap that is missing already reads as today's default. Returns the caps it moved.
pub(crate) fn move_research_defaults(stored: &mut serde_json::Value) -> Vec<&'static str> {
    let now = serde_json::to_value(ResearchSettings::default()).unwrap_or_default();
    let Some(research) = stored
        .get_mut("research")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Vec::new();
    };
    let mut moved = Vec::new();
    for (field, earlier) in EARLIER_RESEARCH_DEFAULTS {
        if research.get(field).and_then(serde_json::Value::as_u64) == Some(earlier)
            && let Some(default) = now.get(field)
        {
            research.insert(field.to_owned(), default.clone());
            moved.push(field);
        }
    }
    moved
}

/// What the setting [`RESEARCH_DEFAULTS_KEY`] holds: the defaults the stored settings
/// follow, the caps the move to them changed, and whether the person was told. It is a row
/// of its own beside the settings document, which an older build reads unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ResearchDefaultsMark {
    pub defaults: u64,
    /// The caps that moved, by field name.
    pub moved: Vec<String>,
    /// Whether the one line about the move was shown, in the window or at a terminal.
    pub notice_shown: bool,
}

impl ResearchDefaultsMark {
    /// The stored value; a bare number is the defaults alone.
    pub(crate) fn from_value(value: &serde_json::Value) -> Self {
        match value.as_u64() {
            Some(defaults) => Self {
                defaults,
                notice_shown: true,
                ..Self::default()
            },
            None => serde_json::from_value(value.clone()).unwrap_or_default(),
        }
    }
}

/// The one line that tells the person which research caps moved to today's defaults, with
/// the earlier and the new numbers, and where they are changed. `None` when none moved.
pub(crate) fn research_defaults_notice(moved: &[String]) -> Option<String> {
    let now = ResearchSettings::default();
    let parts: Vec<String> = EARLIER_RESEARCH_DEFAULTS
        .iter()
        .filter(|(field, _)| moved.iter().any(|name| name == field))
        .map(|&(field, earlier)| match field {
            "searches_per_turn" => {
                format!(
                    "searches per message from {earlier} to {}",
                    now.searches_per_turn
                )
            }
            "fetches_per_turn" => {
                format!(
                    "page reads per message from {earlier} to {}",
                    now.fetches_per_turn
                )
            }
            "searches_per_project" => format!(
                "searches per project from {earlier} to {}",
                now.searches_per_project
            ),
            "fetches_per_project" => format!(
                "page reads per project from {earlier} to {}",
                now.fetches_per_project
            ),
            _ => format!(
                "stored web results per project from {} kB to {} kB",
                earlier / 1024,
                now.max_project_result_bytes / 1024
            ),
        })
        .collect();
    let (last, rest) = parts.split_last()?;
    let list = if rest.is_empty() {
        last.clone()
    } else {
        format!("{}, and {last}", rest.join(", "))
    };
    Some(format!(
        "Web research limits changed to the new defaults: {list}. You can change them in \
         Settings, AI model, Web research. The room for kept web results ({} kB) can end \
         research in a project before these counts do.",
        now.max_project_result_bytes / 1024
    ))
}

/// The nozzle sizes a person may say are fitted, in mm.
pub const NOZZLE_DIAMETERS_MM: [f64; 4] = [0.2, 0.4, 0.6, 0.8];

/// The colour a spool is assumed to have until the person says (a neutral grey).
pub const ASSUMED_SPOOL_COLOUR: &str = "#898989";

/// The colour the plate thumbnails are drawn in until the person says what the spool's is:
/// a lighter neutral grey than [`ASSUMED_SPOOL_COLOUR`], so that the shading of the faces
/// reads.
pub const THUMBNAIL_NEUTRAL_COLOUR: &str = "#a6a6a6";

/// The one spool the print settings plan with (`setup.spools`). Its
/// material is the material of the settings; version 1 has one spool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SpoolSettings {
    /// Where it sits: an AMS slot `1` to `16`, `external_main` or `external_auxiliary`.
    pub slot: String,
    /// Its colour as `#RRGGBB`; `None` until the person says, and then
    /// [`ASSUMED_SPOOL_COLOUR`] is used and shown as an assumption.
    pub colour: Option<String>,
    /// Whether it is a silk filament, which sticks less well.
    pub silk: bool,
    /// What the linked printer reported at `slot` when the person last chose it; `None`
    /// when no fresh report of the settings' printer was there. The core keeps it: a save
    /// that leaves the position as it is keeps the stored value, whatever is sent. While the
    /// printer still reports the same there, the person's choice wins over the report
    /// (FEED-2, docs/PRINT_SETTINGS.md).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_when_chosen: Option<SeenSpool>,
}

/// What a printer reported at one spool position: the material in its words (cleaned) and
/// the colour; both `None` for a position it reports empty or does not report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SeenSpool {
    pub material: Option<String>,
    pub colour: Option<String>,
}

impl Default for SpoolSettings {
    fn default() -> Self {
        Self {
            slot: "1".to_owned(),
            colour: None,
            silk: false,
            seen_when_chosen: None,
        }
    }
}

impl SpoolSettings {
    /// The colour planned with: the person's, or the assumed grey.
    pub fn colour_or_assumed(&self) -> &str {
        self.colour.as_deref().unwrap_or(ASSUMED_SPOOL_COLOUR)
    }

    /// The colour the plate thumbnails are drawn in: the person's, checked here as
    /// `#rrggbb` and written in lower case, or [`THUMBNAIL_NEUTRAL_COLOUR`] when they have
    /// not said or what is stored is not such a colour. Only this string reaches the engine.
    pub fn thumbnail_colour(&self) -> String {
        self.colour
            .as_deref()
            .and_then(hotend_settings::model::Colour::parse)
            .map_or_else(
                || THUMBNAIL_NEUTRAL_COLOUR.to_owned(),
                |colour| colour.to_string().to_ascii_lowercase(),
            )
    }

    fn validate(&self) -> Result<(), String> {
        if hotend_settings::model::SpoolSlot::parse(&self.slot).is_none() {
            return Err(
                "spool.slot must be an AMS slot 1 to 16, `external_main` or `external_auxiliary`"
                    .into(),
            );
        }
        if self
            .colour
            .as_deref()
            .is_some_and(|colour| hotend_settings::model::Colour::parse(colour).is_none())
        {
            return Err("spool.colour must be a colour written #rrggbb".into());
        }
        Ok(())
    }
}

/// Reads the stored settings row. Settings written by a newer build read without the fields
/// this build does not know (crate::stored); a save then writes the known fields only.
pub(crate) fn from_stored(mut value: serde_json::Value) -> Result<Settings, serde_json::Error> {
    // v0.1 saved ai_check=true even when the person had only enabled live view.
    // A legacy true cannot establish separate consent. Ask once again on upgrade.
    if let Some(camera) = value
        .get_mut("camera")
        .and_then(serde_json::Value::as_object_mut)
    {
        let opted_in = camera.remove("stills_opt_in") == Some(serde_json::Value::Bool(true));
        camera.insert("ai_check".into(), serde_json::Value::Bool(opted_in));
    }
    let mut settings: Settings = crate::stored::from_value("the settings", value)?;
    settings.max_turns = settings.max_turns.min(100);
    Ok(settings)
}

/// Keep the settings wire format stable. On downgrade older readers see sharing off.
pub(crate) fn for_storage(settings: &Settings) -> serde_json::Value {
    let mut value = serde_json::json!(settings);
    // Preserve compatibility with older readers while these controls are off.
    if let Some(map) = value.as_object_mut() {
        for key in ["max_message_requests", "max_message_cents"] {
            if map[key].is_null() {
                map.remove(key);
            }
        }
    }
    value["camera"]["stills_opt_in"] =
        serde_json::json!(settings.camera.enabled && settings.camera.ai_check);
    value["camera"]["ai_check"] = serde_json::Value::Bool(false);
    value
}

/// All user settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// The chosen provider and model; `None` until the user picks one.
    pub provider: Option<ProviderSettings>,
    /// Printer the models are checked against (an id from the printer profiles).
    pub printer_id: String,
    /// Material the models are checked against.
    pub material: MaterialContext,
    /// The build plate that is on the printer, as Hotend's id for it (`cool`,
    /// `textured-pei`, `high-temp`, `engineering`); `None` until the person says which.
    /// Only the person at the printer knows it, so there is no default: a slice is made for
    /// this plate, the slice is recorded with it, and a print job is checked against it.
    pub plate_type: Option<String>,
    /// How much the model may think and spend on one answer. Sent only to Anthropic models
    /// documented to accept it (see [`crate::egress::effort`]); other providers and unknown
    /// model names get no effort field. `high` when the saved settings name none.
    pub effort: Effort,
    /// Most model turns one message may use.
    pub max_turns: u32,
    /// Model HTTP requests shared by one message and all its automatic reviews and fixes.
    pub max_message_requests: Option<u32>,
    /// Estimated model token reservations, in US cents, for that same group of runs.
    pub max_message_cents: Option<u32>,
    /// Slicer programs the user chose, by slicer kind (`bambu-studio`, `prusa-slicer`). A
    /// kind without an entry is looked for in the usual places. Which slicer a slice uses
    /// follows from the printer: each printer profile names its slicer.
    pub slicer_executables: BTreeMap<String, PathBuf>,
    /// Web research through the provider.
    pub research: ResearchSettings,
    /// The design reviewer ([`crate::review`]).
    pub review: ReviewSettings,
    /// The agreements that attached pictures go to a provider ([`PictureSettings`]).
    pub pictures: PictureSettings,
    /// The printer's camera ([`CameraSettings`]).
    pub camera: CameraSettings,
    // ---- print settings: what the plan is computed from --------------------------------
    /// The diameter of the nozzle fitted to the printer, in mm: one of
    /// [`NOZZLE_DIAMETERS_MM`]. `None` until the person says; 0.4 mm is then assumed and
    /// shown as an assumption.
    pub nozzle_diameter_mm: Option<f64>,
    /// The spool the plates are printed from.
    pub spool: SpoolSettings,

    // ---- delivery: the Bambu Connect hand-off -------------------------------------------
    /// The folder the person chose for the Bambu Connect hand-off: the checked file is
    /// placed there and Bambu Connect's import link names it. Under WSL it is required for
    /// a hand-off and must be a folder on a Windows drive (`/mnt/<drive letter>/...`); on
    /// other systems `None` means `<data-root>/handoff`.
    pub handoff_folder: Option<PathBuf>,
    /// Where the plate previews of a sliced file come from ([`PreviewsMode`]), when the
    /// person chose ([`Self::previews_chosen`]). Read it through
    /// [`Self::previews_effective`].
    pub previews: PreviewsMode,
    /// Whether the person chose `previews` with the setting command. Until they do,
    /// Hotend-made previews are used whatever `previews` says: settings are stored whole,
    /// so a stored `slicer` alone cannot tell a choice from the old default.
    pub previews_chosen: bool,
}

/// Where the plate previews (`Metadata/plate_<n>.png` and its companions) of a sliced
/// Bambu Studio file come from. Bambu Connect does not import a file without them, and
/// the Linux Bambu Studio cannot draw them headless.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewsMode {
    /// Only what the slicer drew; nothing is added (the default).
    #[default]
    Slicer,
    /// When the slicer drew none, Hotend puts its own thumbnails of the plate into the
    /// sliced file before it is checked. The slice records it as the warning
    /// `hotend_made_previews`; the review and the confirmation state it as a fact line
    /// ("Plate previews: drawn by Hotend"), not a warning.
    HotendMade,
}

impl Settings {
    /// Where the plate previews come from now: the person's choice, or Hotend-made ones
    /// when they have not chosen.
    pub fn previews_effective(&self) -> PreviewsMode {
        if self.previews_chosen {
            self.previews
        } else {
            PreviewsMode::HotendMade
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: None,
            printer_id: DEFAULT_PRINTER_ID.to_owned(),
            // Generic PLA is the default: its stock presets suit PLA of any brand. Settings
            // saved with `pla-basic` keep it: nothing is migrated.
            material: MaterialContext {
                id: "pla-generic".to_owned(),
                family: "PLA".to_owned(),
                density_g_cm3: Some(1.24),
                max_overhang_deg: None,
            },
            plate_type: None,
            effort: Effort::default(),
            max_turns: 24,
            max_message_requests: None,
            max_message_cents: None,
            slicer_executables: BTreeMap::new(),
            research: ResearchSettings::default(),
            review: ReviewSettings::default(),
            pictures: PictureSettings::default(),
            camera: CameraSettings::default(),
            nozzle_diameter_mm: None,
            spool: SpoolSettings::default(),
            handoff_folder: None,
            previews: PreviewsMode::Slicer,
            previews_chosen: false,
        }
    }
}

/// Where the material family of a settings write comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FamilySource {
    /// Stated with the material (the window's menu, `--material` with `--family`): on a
    /// printer with a table of slicer profiles it must be the table's family for the
    /// material.
    Given,
    /// Stated without a material (`--family` alone): as `Given` on a printer with a table;
    /// refused on one without, where it would not match the stored material.
    GivenAlone,
    /// Not stated (a command that names only the material, the printer or the slicer): on a
    /// printer with a table it is taken from the table; without a table a new material needs
    /// one stated.
    Carried,
}

/// The longest material family name, in characters.
pub const MAX_FAMILY_CHARS: usize = 16;

/// A material family as a person types it for a printer without a table of slicer profiles:
/// trimmed, 1 to [`MAX_FAMILY_CHARS`] letters, digits, `+` or `-`, kept in upper case.
pub fn family_name(text: &str) -> Result<String, String> {
    let family = text.trim();
    if family.is_empty()
        || family.chars().count() > MAX_FAMILY_CHARS
        || !family
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-')
    {
        return Err(format!(
            "the family `{}` is not a family name: give 1 to {MAX_FAMILY_CHARS} letters, \
             digits, + or - (PLA, PETG, PA-CF)",
            crate::util::truncate(&family.escape_debug().to_string(), 40)
        ));
    }
    Ok(family.to_ascii_uppercase())
}

impl Settings {
    /// Settles the material's family for a write over the stored `current` settings, with
    /// the slicer's table for the printer (`catalogue`). On a printer with a table the family
    /// always comes from the table: a stated one that contradicts it is refused naming both,
    /// a carried one is replaced by it (the note says so), and a material the table does not
    /// list is refused with the ones it lists. Without a table a stated family must be a
    /// family name, a new material needs one stated, and a family alone is refused (it would
    /// not match the stored material). Nothing is settled when neither the material, the
    /// family nor the printer changes.
    pub fn settle_material(
        &mut self,
        current: &Settings,
        catalogue: Option<&crate::slicer::SlicerCatalogue>,
        source: FamilySource,
    ) -> Result<Option<String>, String> {
        let id_changed = self.material.id != current.material.id;
        let printer_changed = self.printer_id != current.printer_id;
        let family_changed = self.material.family != current.material.family;
        let unchanged = !(id_changed || printer_changed || family_changed);
        // Nothing of the material changes: without a table, or for a material the table does
        // not list, the stored pair stays as it is. With a table that lists it, the family is
        // settled on every save as if carried, so any save repairs a stored wrong family.
        if unchanged
            && !catalogue.is_some_and(|catalogue| catalogue.knows_material(&self.material.id))
        {
            return Ok(None);
        }
        let source = if unchanged {
            FamilySource::Carried
        } else {
            source
        };
        let id = crate::util::truncate(&self.material.id, 64);
        let printer = crate::util::truncate(&self.printer_id, 64);
        let Some(catalogue) = catalogue else {
            return match source {
                FamilySource::GivenAlone => Err(format!(
                    "a family alone would not match the material stored (`{id}`) on printer \
                         {printer}, which has no table of slicer profiles: give the material \
                         with it"
                )),
                FamilySource::Given => {
                    self.material.family = family_name(&self.material.family)?;
                    Ok(None)
                }
                FamilySource::Carried if id_changed => Err(format!(
                    "Hotend has no table of slicer profiles for printer {printer}, so the family \
                     of material `{id}` must be given with it"
                )),
                FamilySource::Carried => Ok(None),
            };
        };
        self.validate_material(Some(catalogue))?;
        let table = catalogue
            .material_family(&self.material.id)
            .ok_or_else(|| {
                format!(
                    "the slicer's table gives no family for material `{id}`; choose one of: {}",
                    catalogue.material_ids()
                )
            })?
            .to_owned();
        match source {
            FamilySource::Given | FamilySource::GivenAlone
                if !self.material.family.trim().eq_ignore_ascii_case(&table) =>
            {
                Err(format!(
                    "the family {} contradicts the slicer's table, which gives material `{id}` \
                     the family {table} on printer {printer}",
                    crate::util::truncate(&self.material.family.escape_debug().to_string(), 40)
                ))
            }
            FamilySource::Given | FamilySource::GivenAlone => {
                self.material.family = table;
                Ok(None)
            }
            // A new material brings its own family: nothing to say. A family that changes
            // while the material stays (a printer or slicer change) is said.
            FamilySource::Carried if self.material.family != table && id_changed => {
                self.material.family = table;
                Ok(None)
            }
            FamilySource::Carried if self.material.family != table => {
                let note = format!(
                    "the family of material `{id}` on printer {printer} is {table}, from the \
                     slicer's table (it was {})",
                    crate::util::truncate(&self.material.family.escape_debug().to_string(), 40)
                );
                self.material.family = table;
                Ok(Some(note))
            }
            FamilySource::Carried => Ok(None),
        }
    }

    /// Checks the material against what the slicer can slice with for the printer
    /// (`catalogue`, from the slicer backend's table): an id it does not list is refused,
    /// with the ids it does list. Without a catalogue (no slicer backend, or a printer the
    /// backend has no table for) there is nothing to check against and the id is accepted.
    pub fn validate_material(
        &self,
        catalogue: Option<&crate::slicer::SlicerCatalogue>,
    ) -> Result<(), String> {
        let Some(catalogue) = catalogue else {
            return Ok(());
        };
        if catalogue.knows_material(&self.material.id) {
            return Ok(());
        }
        Err(format!(
            "material `{}` is not a material Hotend has a slicer profile for on {}; the \
             known materials are: {}",
            crate::util::truncate(&self.material.id, 64),
            self.printer_id,
            catalogue.material_ids()
        ))
    }

    /// Checks the values a user or a UI can get wrong.
    pub fn validate(&self) -> Result<(), String> {
        let slug = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        };
        if !slug(&self.printer_id) {
            return Err("printer_id must be 1 to 64 lower-case letters, digits or dashes".into());
        }
        if self.slicer_executables.len() > 8
            || self
                .slicer_executables
                .iter()
                .any(|(kind, path)| !slug(kind) || !path.is_absolute())
        {
            return Err("a slicer executable needs the slicer's kind and an absolute path".into());
        }
        if self.plate_type.as_deref().is_some_and(|plate| !slug(plate)) {
            return Err(
                "plate_type must be a plate id such as `cool` or `textured-pei` (lower-case \
                 letters, digits or dashes)"
                    .into(),
            );
        }
        if crate::profiles::printer_profile(&self.printer_id).is_none() {
            return Err(format!(
                "this build has no profile for printer `{}`",
                self.printer_id
            ));
        }
        if !AI_CHECKS_PER_PRINT.contains(&self.camera.ai_checks_per_print) {
            return Err("camera.ai_checks_per_print must be 3, 5 or 10".into());
        }
        if !slug(&self.material.id) || self.material.family.len() > 32 {
            return Err("material.id must be a short lower-case id".into());
        }
        let positive = |v: Option<f64>| v.is_none_or(|v| v.is_finite() && v > 0.0);
        if !positive(self.material.density_g_cm3)
            || !positive(self.material.max_overhang_deg)
            || self.material.max_overhang_deg.is_some_and(|v| v >= 90.0)
        {
            return Err("material density and overhang limit must be positive numbers".into());
        }
        if let Some(provider) = &self.provider {
            provider.validate("provider")?;
        }
        if self
            .max_message_requests
            .is_some_and(|n| !(1..=1000).contains(&n))
        {
            return Err("max_message_requests must be between 1 and 1000".into());
        }
        if self
            .max_message_cents
            .is_some_and(|n| !(1..=1_000_000).contains(&n))
        {
            return Err("max_message_cents must be between 1 and 1000000".into());
        }
        if !(1..=100).contains(&self.max_turns) {
            return Err("max_turns must be between 1 and 100".into());
        }
        if self.nozzle_diameter_mm.is_some_and(|size| {
            !NOZZLE_DIAMETERS_MM
                .iter()
                .any(|allowed| (allowed - size).abs() < 1e-9)
        }) {
            return Err("nozzle_diameter_mm must be 0.2, 0.4, 0.6 or 0.8".into());
        }
        self.spool.validate()?;
        if self
            .handoff_folder
            .as_ref()
            .is_some_and(|folder| !folder.is_absolute() || folder.as_os_str().len() > 1024)
        {
            return Err("handoff_folder must be an absolute path to a folder".into());
        }
        self.review.validate()?;
        self.research.validate()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn selective_review_is_opt_in_and_independent_of_the_saved_round_limit() {
        let parse =
            |value: serde_json::Value| serde_json::from_value::<ReviewSettings>(value).unwrap();
        let old = parse(serde_json::json!({"automatic":true}));
        assert!(old.on() && !old.selective);
        for value in [
            serde_json::Value::Null,
            serde_json::json!(false),
            serde_json::json!(true),
        ] {
            let review =
                parse(serde_json::json!({"automatic":value,"selective":true,"fix_rounds":0}));
            assert_eq!(review.on(), value == true);
            assert!(review.selective);
            assert_eq!(review.fix_rounds, 0);
            assert_eq!(review, parse(serde_json::to_value(&review).unwrap()));
        }
    }

    /// Picture agreements written by a later build, with keys this build does not know in
    /// `pictures` and in one agreement, are read with those keys left out.
    #[test]
    fn picture_agreements_written_by_a_later_build_are_read() {
        let mut stored = serde_json::to_value(Settings::default()).unwrap();
        stored["pictures"] = serde_json::json!({
            "consents": [
                {"provider": "anthropic", "at_ms": 5, "scope": "later"},
                {"provider": "google", "at_ms": 6}
            ],
            "asked_at_ms": 4
        });
        assert!(serde_json::from_value::<Settings>(stored.clone()).is_err());
        let read = from_stored(stored).unwrap();
        assert_eq!(
            read.pictures.consents,
            vec![
                PictureConsent {
                    provider: ProviderKind::Anthropic,
                    at_ms: 5,
                    review_references: false,
                },
                PictureConsent {
                    provider: ProviderKind::Google,
                    at_ms: 6,
                    review_references: false,
                }
            ]
        );
        assert!(read.pictures.consented(ProviderKind::Anthropic));
        assert_eq!(read.pictures.review_since(ProviderKind::Anthropic), None);
        assert!(!read.pictures.consented(ProviderKind::Openai));
    }

    /// Settings stored before the camera existed read with the camera and AI checks
    /// off; camera settings written by a later build are read with its keys left out.
    #[test]
    fn camera_settings_are_off_by_default_and_read_from_older_and_later_builds() {
        let mut stored = serde_json::to_value(Settings::default()).unwrap();
        stored.as_object_mut().unwrap().remove("camera");
        let read = from_stored(stored.clone()).unwrap();
        assert_eq!(
            read.camera,
            CameraSettings {
                enabled: false,
                ai_check: false,
                ai_checks_per_print: 5,
                offer_dismissed: false
            }
        );
        stored["camera"] = serde_json::json!({"enabled": true, "ai_checks_per_print": 10,
            "later": 1});
        let read = from_stored(stored).unwrap();
        assert!(read.camera.enabled && !read.camera.ai_check);
        let mut legacy = from_stored(serde_json::json!({"max_turns": 200,
            "camera": {"enabled":true, "ai_check":true}}))
        .unwrap();
        assert_eq!(legacy.max_turns, 100);
        assert!(legacy.camera.enabled && !legacy.camera.ai_check);
        legacy.camera.ai_check = true;
        assert!(from_stored(for_storage(&legacy)).unwrap().camera.ai_check);
        legacy.camera.enabled = false;
        assert!(!from_stored(for_storage(&legacy)).unwrap().camera.ai_check);
        legacy.max_turns = 101;
        assert!(legacy.validate().unwrap_err().contains("max_turns"));
        assert_eq!(read.camera.ai_checks_per_print, 10);
        let mut bad = Settings::default();
        bad.camera.ai_checks_per_print = 4;
        assert!(bad.validate().unwrap_err().contains("3, 5 or 10"));
    }

    #[test]
    fn defaults_are_valid_and_bad_values_are_named() {
        let settings = Settings::default();
        settings.validate().unwrap();
        let mut bad = settings.clone();
        bad.printer_id = "../x".into();
        assert!(bad.validate().unwrap_err().contains("printer_id"));
        let mut bad = settings.clone();
        bad.printer_id = "prusa-unknown".into();
        assert!(bad.validate().unwrap_err().contains("no profile"));
        let mut bad = settings.clone();
        bad.material.density_g_cm3 = Some(-1.0);
        assert!(bad.validate().is_err());
        // No plate is chosen until the person says which one is on the printer.
        assert_eq!(settings.plate_type, None);
        let mut chosen = settings.clone();
        chosen.plate_type = Some("textured-pei".into());
        chosen.validate().unwrap();
        chosen.plate_type = Some("Textured PEI Plate".into());
        assert!(chosen.validate().unwrap_err().contains("plate_type"));
        let mut bad = settings;
        bad.provider = Some(ProviderSettings {
            kind: ProviderKind::Anthropic,
            model: "has space".into(),
        });
        assert!(bad.validate().is_err());
    }

    #[test]
    fn the_print_settings_have_assumed_defaults_and_checked_values() {
        let settings = Settings::default();
        assert_eq!(settings.material.id, "pla-generic");
        assert_eq!(settings.material.family, "PLA");
        assert_eq!(settings.material.density_g_cm3, Some(1.24));
        assert_eq!(settings.nozzle_diameter_mm, None);
        assert_eq!(settings.spool.slot, "1");
        assert_eq!(settings.spool.colour, None);
        assert_eq!(settings.spool.colour_or_assumed(), "#898989");
        assert!(!settings.spool.silk);
        for size in NOZZLE_DIAMETERS_MM {
            let mut set = settings.clone();
            set.nozzle_diameter_mm = Some(size);
            set.validate().unwrap();
        }
        let bad = |change: &dyn Fn(&mut Settings)| {
            let mut settings = Settings::default();
            change(&mut settings);
            settings.validate().unwrap_err()
        };
        assert!(bad(&|s| s.nozzle_diameter_mm = Some(0.5)).contains("nozzle_diameter_mm"));
        assert!(bad(&|s| s.nozzle_diameter_mm = Some(f64::NAN)).contains("nozzle_diameter_mm"));
        assert!(bad(&|s| s.spool.slot = "17".into()).contains("spool.slot"));
        assert!(bad(&|s| s.spool.slot = "external-main".into()).contains("spool.slot"));
        assert!(bad(&|s| s.spool.colour = Some("grey".into())).contains("spool.colour"));
        let mut outside = settings.clone();
        outside.spool.slot = "external_main".into();
        outside.spool.colour = Some("#ff8800".into());
        outside.validate().unwrap();
        // Settings saved before this block, and with the earlier default material, load.
        let old: Settings = serde_json::from_str(
            r#"{"material": {"id": "pla-basic", "family": "PLA", "density_g_cm3": 1.24}}"#,
        )
        .unwrap();
        assert_eq!(old.material.id, "pla-basic");
        assert_eq!(old.spool, SpoolSettings::default());
        old.validate().unwrap();
        assert!(serde_json::from_str::<Settings>(r#"{"spool": {"brand": "x"}}"#).is_err());
    }

    #[test]
    fn hotends_plate_previews_are_used_until_the_person_chooses() {
        // Nothing chosen: whatever `previews` says, Hotend-made ones are used.
        let settings = Settings::default();
        assert!(!settings.previews_chosen);
        assert_eq!(settings.previews_effective(), PreviewsMode::HotendMade);
        // A settings file from before the choice existed stores `slicer` and no choice.
        let old: Settings = serde_json::from_str(r#"{"previews": "slicer"}"#).unwrap();
        assert_eq!(
            (old.previews, old.previews_chosen),
            (PreviewsMode::Slicer, false)
        );
        assert_eq!(old.previews_effective(), PreviewsMode::HotendMade);
        // An explicit choice either way is kept, through a save and a load too.
        for chosen in [PreviewsMode::Slicer, PreviewsMode::HotendMade] {
            let settings = Settings {
                previews: chosen,
                previews_chosen: true,
                ..Settings::default()
            };
            let loaded: Settings =
                serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
            assert_eq!(loaded.previews_effective(), chosen);
        }
    }

    #[test]
    fn the_thumbnail_colour_is_a_checked_rrggbb_or_a_neutral_grey() {
        let mut spool = SpoolSettings::default();
        assert_eq!(spool.thumbnail_colour(), THUMBNAIL_NEUTRAL_COLOUR);
        spool.colour = Some("#D03A2F".into());
        assert_eq!(spool.thumbnail_colour(), "#d03a2f");
        // Settings refuse such a colour on save; one stored all the same never reaches
        // the engine.
        for stored in ["grey", "#d03a2", "#d03a2f; x", "url(#a)", ""] {
            spool.colour = Some(stored.into());
            assert_eq!(
                spool.thumbnail_colour(),
                THUMBNAIL_NEUTRAL_COLOUR,
                "{stored}"
            );
        }
    }

    #[test]
    fn research_limits_have_their_defaults_and_fixed_ranges() {
        let research = ResearchSettings::default();
        assert!(research.default_on && research.acknowledged_at_ms.is_none());
        assert_eq!(
            (research.searches_per_turn, research.fetches_per_turn),
            (15, 10)
        );
        assert_eq!(
            (research.searches_per_project, research.fetches_per_project),
            (40, 30)
        );
        assert_eq!(research.max_project_result_bytes, 768 * 1024);
        // Every default leaves room under its hard ceiling.
        assert_eq!(research::MAX_USES_PER_TURN, 20);
        assert!(research.searches_per_turn < research::MAX_USES_PER_TURN);
        assert!(research.fetches_per_turn < research::MAX_USES_PER_TURN);
        assert!(research.searches_per_project < MAX_RESEARCH_PER_PROJECT);
        let bad = |change: &dyn Fn(&mut ResearchSettings)| {
            let mut settings = Settings::default();
            change(&mut settings.research);
            settings.validate().unwrap_err()
        };
        assert!(bad(&|r| r.searches_per_turn = 0).contains("searches_per_turn"));
        assert!(bad(&|r| r.fetches_per_turn = 21).contains("fetches_per_turn"));
        assert!(bad(&|r| r.searches_per_turn = 21).contains("searches_per_turn"));
        assert!(bad(&|r| r.searches_per_project = 201).contains("searches_per_project"));
        assert!(bad(&|r| r.max_content_tokens = 500_000).contains("max_content_tokens"));
        assert!(bad(&|r| r.max_result_bytes = 1).contains("max_result_bytes"));
        assert!(bad(&|r| r.max_project_result_bytes = 10).contains("max_project_result_bytes"));
        assert!(bad(&|r| r.cache_ttl = "1d".into()).contains("cache_ttl"));
        // Settings written before research existed still load.
        let old: Settings = serde_json::from_str(r#"{"max_turns": 5}"#).unwrap();
        assert_eq!(old.research, ResearchSettings::default());
    }

    #[test]
    fn earlier_research_defaults_move_and_the_persons_own_caps_stay() {
        // A document stored with every earlier default: all five caps move.
        let mut stored = serde_json::json!({"max_turns": 5, "research": {
            "searches_per_turn": 3, "fetches_per_turn": 2, "searches_per_project": 8,
            "fetches_per_project": 6, "max_project_result_bytes": 1_572_864,
            "cache_ttl": "5m"}});
        assert_eq!(
            move_research_defaults(&mut stored),
            [
                "searches_per_turn",
                "fetches_per_turn",
                "searches_per_project",
                "fetches_per_project",
                "max_project_result_bytes"
            ]
        );
        let moved: Settings = serde_json::from_value(stored.clone()).unwrap();
        let defaults = ResearchSettings::default();
        assert_eq!(
            moved.research,
            ResearchSettings {
                cache_ttl: "5m".to_owned(),
                ..defaults.clone()
            }
        );
        assert_eq!(moved.max_turns, 5);
        // A second pass finds nothing to move.
        assert!(move_research_defaults(&mut stored).is_empty());

        // Values the person chose stay, beside an earlier default that moves.
        let mut own = serde_json::json!({"research": {
            "searches_per_turn": 2, "fetches_per_turn": 0, "searches_per_project": 8,
            "fetches_per_project": 40, "max_project_result_bytes": 4_194_304}});
        assert_eq!(move_research_defaults(&mut own), ["searches_per_project"]);
        let own: Settings = serde_json::from_value(own).unwrap();
        assert_eq!(
            (
                own.research.searches_per_turn,
                own.research.fetches_per_turn,
                own.research.searches_per_project,
                own.research.fetches_per_project,
                own.research.max_project_result_bytes
            ),
            (2, 0, 40, 40, 4_194_304)
        );

        // Nothing stored for research, or no settings shape at all: nothing to move.
        for mut other in [
            serde_json::json!({"max_turns": 5}),
            serde_json::json!({"research": {}}),
            serde_json::json!(null),
        ] {
            assert!(move_research_defaults(&mut other).is_empty());
        }
    }

    /// What the reader of the settings document at 87ff17e (the build before today's
    /// research defaults) requires of it, written out as it was there: the document is read
    /// from its own row (`app`) into `Settings`, whose structs refuse unknown fields (that
    /// read must succeed), and then its own check of these ranges, which answers here. Nothing
    /// of that reader changed since; the ranges are kept here as numbers so that a later
    /// change to the reader does not move them.
    fn older_reader_check(document: &serde_json::Value) -> bool {
        let settings: Settings = serde_json::from_value(document.clone()).unwrap();
        let research = &settings.research;
        (1..=10).contains(&research.searches_per_turn)
            && research.fetches_per_turn <= 10
            && (1..=200).contains(&research.searches_per_project)
            && research.fetches_per_project <= 200
            && (research.max_result_bytes as u64..=64 * 1024 * 1024)
                .contains(&research.max_project_result_bytes)
            && (16 * 1024..=2 * 1024 * 1024).contains(&research.max_result_bytes)
    }

    /// Going back: the build before reads the document a build with today's defaults stores,
    /// but its own check refuses more than 10 searches or page reads per message. With both
    /// lowered to 10, as docs/WEB_RESEARCH.md tells the person to do before going back
    /// without a backup, it accepts the document.
    #[test]
    fn the_previous_build_reads_the_document_and_refuses_per_message_caps_above_ten() {
        // A fixture of the document as today's build stores it, the moved caps included.
        let stored = serde_json::json!({"max_turns": 7, "research": {
            "default_on": true, "acknowledged_at_ms": null, "source": "built_in",
            "acknowledged_source": null, "searches_per_turn": 15, "fetches_per_turn": 10,
            "searches_per_project": 40, "fetches_per_project": 30,
            "max_content_tokens": 6000, "max_result_bytes": 262_144,
            "max_project_result_bytes": 786_432, "cache_ttl": "1h"}});
        assert!(!older_reader_check(&stored));
        assert!(!older_reader_check(
            &serde_json::to_value(Settings::default()).unwrap()
        ));
        let mut lowered = stored.clone();
        lowered["research"]["searches_per_turn"] = serde_json::json!(10);
        lowered["research"]["fetches_per_turn"] = serde_json::json!(10);
        assert!(older_reader_check(&lowered));
        // The mark would be refused inside the document: it is never put there.
        let mut with_mark = stored;
        with_mark["research_defaults"] = serde_json::json!(2);
        assert!(serde_json::from_value::<Settings>(with_mark).is_err());
    }

    #[test]
    fn the_notice_names_only_what_moved() {
        assert_eq!(research_defaults_notice(&[]), None);
        assert_eq!(
            research_defaults_notice(&["fetches_per_turn".to_owned()]).as_deref(),
            Some(
                "Web research limits changed to the new defaults: page reads per message \
                 from 2 to 10. You can change them in Settings, AI model, Web research. The \
                 room for kept web results (768 kB) can end research in a project before these \
                 counts do."
            )
        );
        let mark = ResearchDefaultsMark::from_value(&serde_json::json!(2));
        assert_eq!((mark.defaults, mark.notice_shown), (2, true));
    }

    /// A core on `dir` that starts no Python.
    async fn core_on(dir: &std::path::Path) -> crate::core::Core {
        crate::core::Core::open(crate::core::CoreConfig {
            data_dir: Some(dir.join("data")),
            secrets: crate::SecretBackend::Custom(std::sync::Arc::new(
                crate::secrets::MemorySecretStore::default(),
            )),
            runtime: Some(crate::runtime::PythonRuntime {
                python: dir.join("no-python"),
                read_only: Vec::new(),
            }),
            config_dir: Some(dir.join("config")),
            ..crate::core::CoreConfig::default()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_core_moves_stored_earlier_defaults_once_and_never_a_later_choice() {
        let dir = tempfile::tempdir().unwrap();
        // Settings stored by an earlier build: every research cap at its earlier default,
        // except the per-message page reads the person had set to 4.
        {
            let data = crate::paths::DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
            let store = crate::store::Store::open(&data.db_path()).unwrap();
            store
                .set_setting(
                    SETTINGS_KEY,
                    &serde_json::json!({"max_turns": 7, "research": {
                        "searches_per_turn": 3, "fetches_per_turn": 4,
                        "searches_per_project": 8, "fetches_per_project": 6,
                        "max_project_result_bytes": 1_572_864}}),
                )
                .unwrap();
        }
        let core = core_on(dir.path()).await;
        let research = core.settings_get().await.unwrap().research;
        assert_eq!(
            (
                research.searches_per_turn,
                research.fetches_per_turn,
                research.searches_per_project,
                research.fetches_per_project,
                research.max_project_result_bytes
            ),
            (15, 4, 40, 30, 768 * 1024)
        );
        assert_eq!(core.settings_get().await.unwrap().max_turns, 7);
        let audit = core.audit_log(None, 10).await.unwrap();
        let line = audit
            .iter()
            .find(|entry| entry.name == "research_defaults")
            .unwrap();
        assert_eq!(line.outcome, "moved");
        assert_eq!(line.detail["moved"].as_array().unwrap().len(), 4);

        // The person is told once, with the earlier and the new numbers of what moved.
        assert_eq!(
            core.research_limits_notice().await.unwrap().as_deref(),
            Some(
                "Web research limits changed to the new defaults: searches per message \
                 from 3 to 15, searches per project from 8 to 40, page reads per project from \
                 6 to 30, and stored web results per project from 1536 kB to 768 kB. You can \
                 change them in Settings, AI model, Web research. The room for kept web \
                 results (768 kB) can end research in a project before these counts do."
            )
        );
        assert_eq!(core.research_limits_notice().await.unwrap(), None);

        // The settings document itself carries no new key: the mark is a row of its own.
        {
            let data = crate::paths::DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
            let store = crate::store::Store::open(&data.db_path()).unwrap();
            let document = store.setting(SETTINGS_KEY).unwrap().unwrap();
            assert!(document.get("research_defaults").is_none());
            // The older build reads it, and accepts it once per message is lowered to 10.
            assert!(!older_reader_check(&document));
            let mut lowered = document.clone();
            lowered["research"]["searches_per_turn"] = serde_json::json!(10);
            assert!(older_reader_check(&lowered));
            let mark = store.setting(RESEARCH_DEFAULTS_KEY).unwrap().unwrap();
            assert_eq!(mark["defaults"], 2);
            assert_eq!(mark["notice_shown"], true);
        }

        // The person now sets a cap to an earlier default: it is theirs and stays, through
        // the next start too.
        let mut settings = core.settings_get().await.unwrap();
        settings.research.searches_per_turn = 3;
        settings.research.searches_per_project = 8;
        core.settings_set(settings).await.unwrap();
        drop(core);
        let core = core_on(dir.path()).await;
        let research = core.settings_get().await.unwrap().research;
        assert_eq!(
            (research.searches_per_turn, research.searches_per_project),
            (3, 8)
        );
        assert_eq!(core.research_limits_notice().await.unwrap(), None);
        drop(core);

        // A new data folder has nothing to move and follows today's defaults from the start.
        let fresh = tempfile::tempdir().unwrap();
        let core = core_on(fresh.path()).await;
        assert_eq!(
            core.settings_get().await.unwrap().research,
            ResearchSettings::default()
        );
        assert_eq!(core.research_limits_notice().await.unwrap(), None);
        assert!(
            core.audit_log(None, 10)
                .await
                .unwrap()
                .iter()
                .all(|entry| entry.name != "research_defaults")
        );
    }

    #[test]
    fn the_research_source_defaults_to_built_in_and_round_trips() {
        let defaults = ResearchSettings::default();
        assert_eq!(defaults.source, SearchSource::BuiltIn);
        assert_eq!(defaults.acknowledged_source, None);
        // Settings saved before sources existed: an agreement without a source.
        let old: Settings =
            serde_json::from_str(r#"{"research": {"acknowledged_at_ms": 5}}"#).unwrap();
        assert_eq!(old.research.source, SearchSource::BuiltIn);
        assert_eq!(old.research.acknowledged_source, None);
        for source in SearchSource::ALL {
            let mut settings = Settings::default();
            settings.research.source = source;
            settings.research.acknowledged_at_ms = Some(7);
            settings.research.acknowledged_source = (source != SearchSource::Off).then_some(source);
            settings.validate().unwrap();
            let text = serde_json::to_string(&settings).unwrap();
            assert!(
                text.contains(&format!(r#""source":"{}""#, source.as_str())),
                "{text}"
            );
            let back: Settings = serde_json::from_str(&text).unwrap();
            assert_eq!(back, settings);
            // Nothing secret is part of a settings value.
            assert!(
                !text.contains("key\":") && !text.contains("api_key"),
                "{text}"
            );
        }
        assert!(serde_json::from_str::<Settings>(r#"{"research": {"source": "google"}}"#).is_err());
        assert!(
            serde_json::from_str::<Settings>(r#"{"research": {"source": "built-in"}}"#).is_err()
        );
        let mut bad = Settings::default();
        bad.research.acknowledged_source = Some(SearchSource::Off);
        assert!(bad.validate().unwrap_err().contains("acknowledged_source"));
    }

    #[test]
    fn unknown_settings_fields_are_rejected_and_missing_ones_default() {
        assert!(serde_json::from_str::<Settings>(r#"{"api_key": "x"}"#).is_err());
        let partial: Settings = serde_json::from_str(r#"{"max_turns": 5}"#).unwrap();
        assert_eq!(partial.max_turns, 5);
        assert_eq!(partial.printer_id, DEFAULT_PRINTER_ID);
        assert_eq!(partial.handoff_folder, None);
    }

    #[test]
    fn a_hand_off_folder_is_an_absolute_path() {
        let mut settings = Settings {
            handoff_folder: Some("/mnt/d/Models/Hotend".into()),
            ..Settings::default()
        };
        settings.validate().unwrap();
        settings.handoff_folder = Some("Prints".into());
        assert!(settings.validate().unwrap_err().contains("handoff_folder"));
    }

    #[test]
    fn the_family_is_settled_by_the_table_and_given_without_one() {
        use crate::slicer::{CatalogueEntry, SlicerCatalogue};
        let entry = |id: &str, family: &str| CatalogueEntry {
            id: id.to_owned(),
            aliases: Vec::new(),
            name: format!("{id} profile"),
            family: Some(family.to_owned()),
            verified: true,
        };
        let table = SlicerCatalogue {
            printer_id: DEFAULT_PRINTER_ID.to_owned(),
            processes: Vec::new(),
            materials: vec![entry("pla-generic", "PLA"), entry("petg-basic", "PETG")],
            plates: Vec::new(),
        };
        let current = Settings::default();
        let with = |id: &str, family: &str| {
            let mut next = current.clone();
            next.material.id = id.into();
            next.material.family = family.into();
            next
        };
        // With a table: carried takes the table's family; a new material says nothing, a
        // family that changes while the material stays is said. Given must agree.
        let mut next = with("petg-basic", "PLA");
        let note = next
            .settle_material(&current, Some(&table), FamilySource::Carried)
            .unwrap();
        assert_eq!(next.material.family, "PETG");
        assert_eq!(note, None);
        let stored = with("petg-basic", "PLA");
        let mut moved = stored.clone();
        moved.printer_id = "other-printer".into();
        let note = moved
            .settle_material(&stored, Some(&table), FamilySource::Carried)
            .unwrap();
        assert_eq!(moved.material.family, "PETG");
        assert!(
            note.unwrap()
                .contains("is PETG, from the slicer's table (it was PLA)")
        );
        let error = with("petg-basic", "PLA")
            .settle_material(&current, Some(&table), FamilySource::Given)
            .unwrap_err();
        assert!(error.contains("the family PLA contradicts"), "{error}");
        let mut next = with("petg-basic", "petg");
        next.settle_material(&current, Some(&table), FamilySource::Given)
            .unwrap();
        assert_eq!(next.material.family, "PETG");
        let error = with("pla-cf", "PLA")
            .settle_material(&current, Some(&table), FamilySource::Carried)
            .unwrap_err();
        assert!(
            error.contains("known materials are: pla-generic, petg-basic"),
            "{error}"
        );
        // Nothing that changes: a right pair stays; a stored wrong pair is settled on any
        // save, whatever source the caller states, and the note says so.
        let mut same = current.clone();
        assert_eq!(
            same.settle_material(&current, Some(&table), FamilySource::Given),
            Ok(None)
        );
        let stored = with("petg-basic", "PLA");
        let mut again = stored.clone();
        let note = again
            .settle_material(&stored, Some(&table), FamilySource::Given)
            .unwrap();
        assert_eq!(again.material.family, "PETG");
        assert!(note.unwrap().contains("(it was PLA)"));
        // A stored material the table does not list stays as it is on an unrelated save.
        let unknown = with("pla-cf", "PLA");
        let mut kept = unknown.clone();
        assert_eq!(
            kept.settle_material(&unknown, Some(&table), FamilySource::Given),
            Ok(None)
        );
        // Without a table: a family name is given with a new material, never alone.
        let mut next = with("petg-basic", " petg ");
        next.settle_material(&current, None, FamilySource::Given)
            .unwrap();
        assert_eq!(next.material.family, "PETG");
        for odd in [
            "",
            "  ",
            "PLA; M104",
            "PLA\nX",
            "A\u{1b}B",
            "ABCDEFGHIJKLMNOPQ",
        ] {
            let error = with("petg-basic", odd)
                .settle_material(&current, None, FamilySource::Given)
                .unwrap_err();
            assert!(error.contains("is not a family name"), "{odd:?}: {error}");
        }
        let error = with("petg-basic", "PLA")
            .settle_material(&current, None, FamilySource::Carried)
            .unwrap_err();
        assert!(error.contains("must be given with it"), "{error}");
        let error = with("pla-generic", "PETG")
            .settle_material(&current, None, FamilySource::GivenAlone)
            .unwrap_err();
        assert!(error.contains("a family alone would not match"), "{error}");
        assert_eq!(family_name(" pa-cf "), Ok("PA-CF".to_owned()));
    }

    #[test]
    fn a_material_the_slicer_has_no_profile_for_is_refused_with_the_known_ones() {
        use crate::slicer::{CatalogueEntry, SlicerCatalogue};
        let entry = |id: &str| CatalogueEntry {
            id: id.to_owned(),
            aliases: Vec::new(),
            name: format!("{id} profile"),
            family: None,
            verified: true,
        };
        let catalogue = SlicerCatalogue {
            printer_id: DEFAULT_PRINTER_ID.to_owned(),
            processes: vec![entry("standard-0.20mm")],
            materials: vec![
                entry("pla-generic"),
                entry("pla-basic"),
                entry("petg-basic"),
            ],
            plates: vec![entry("textured-pei")],
        };
        let mut settings = Settings::default();
        settings.validate_material(Some(&catalogue)).unwrap();
        settings.material.id = "pla-silk-unknown".into();
        let error = settings.validate_material(Some(&catalogue)).unwrap_err();
        assert!(error.contains("`pla-silk-unknown`"), "{error}");
        assert!(
            error.contains("known materials are: pla-generic, pla-basic, petg-basic"),
            "{error}"
        );
        // Nothing to check against: accepted (the id's form is checked by `validate`).
        settings.validate_material(None).unwrap();
        settings.validate().unwrap();
    }

    #[test]
    fn effort_defaults_to_high_and_round_trips() {
        assert_eq!(Settings::default().effort, Effort::High);
        // Settings saved before the field existed read as `high`.
        let old: Settings = serde_json::from_str(r#"{"max_turns": 5}"#).unwrap();
        assert_eq!(old.effort, Effort::High);
        let settings = Settings {
            effort: Effort::Xhigh,
            ..Settings::default()
        };
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains(r#""effort":"xhigh""#), "{text}");
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, settings);
        assert!(serde_json::from_str::<Settings>(r#"{"effort": "extreme"}"#).is_err());
    }
}
