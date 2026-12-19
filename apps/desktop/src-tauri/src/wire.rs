//! The shapes that cross to the window, as types the TypeScript binding is generated from.
//!
//! `hotend-core`'s facade types are plain serde data but carry no `specta::Type`, so each
//! has a mirror here with the same serde attributes. A mirror is never built at run time:
//! [`Wire<T, W>`] sends (or reads) the core's own value `T` and only *describes* itself to
//! the binding generator as the mirror `W`. What the window receives is therefore always
//! exactly what the core serialises; a mirror that has drifted makes the generated types
//! wrong, not the data, and `tests/wire.rs` fails when a mirror cannot reproduce the JSON
//! the core sends for a command's answer or an event.
//!
//! Integers wider than 32 bits (timestamps in milliseconds, byte counts, row ids) are
//! exported as TypeScript `number`: none of them comes near 2^53.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use specta::Type;

/// A core value `T` that the binding generator sees as its mirror `W`.
pub struct Wire<T, W>(pub T, PhantomData<fn() -> W>);

impl<T, W> Wire<T, W> {
    pub fn new(value: T) -> Self {
        Self(value, PhantomData)
    }
}

impl<T, W> From<T> for Wire<T, W> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: Clone, W> Clone for Wire<T, W> {
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl<T: std::fmt::Debug, W> std::fmt::Debug for Wire<T, W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: Serialize, W> Serialize for Wire<T, W> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>, W> Deserialize<'de> for Wire<T, W> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::new)
    }
}

impl<T, W: Type> Type for Wire<T, W> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        W::definition(types)
    }
}

/// Turns a command argument into the value the shell works with: a [`Wire`] gives its core
/// value, plain data is itself.
pub trait IntoPlain {
    type Plain;
    fn into_plain(self) -> Self::Plain;
}

impl<T, W> IntoPlain for Wire<T, W> {
    type Plain = T;
    fn into_plain(self) -> T {
        self.0
    }
}

macro_rules! plain {
    ($($ty:ty),* $(,)?) => {
        $(impl IntoPlain for $ty {
            type Plain = $ty;
            fn into_plain(self) -> $ty {
                self
            }
        })*
    };
}

plain!(
    String,
    bool,
    u32,
    [u32; 2],
    Option<String>,
    Option<u32>,
    Option<i64>,
    Vec<String>,
    Option<Vec<String>>,
    Vec<Value>,
    LinkId,
);

/// A number as the window sees it: TypeScript `number`.
///
/// specta exports `f64` as `number | null`, because JSON has no NaN or infinity and
/// serde_json writes those as `null`. Every number the core sends was read from JSON (the
/// engine's and the slicer's results) or computed from such numbers, so the mirrors promise
/// a finite number instead of making every reader handle a `null` that never comes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Num(pub f64);

impl Type for Num {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta_typescript::define("number").into()
    }
}

// ---- projects and versions -------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub current_version: Option<u32>,
    /// The chat a command without a chat acts on: the CLI's and the agent's default. The
    /// window names the chat it shows in every call instead.
    pub active_chat: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VersionStatus {
    Ok,
    CheckError,
}

/// One immutable build of the model.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Version {
    pub project_id: String,
    pub number: u32,
    pub created_at_ms: i64,
    pub parent: Option<u32>,
    /// Includes `import_step` for STEP, `print_variant` for a split copy and `set_parameter` for one changed size.
    pub origin: String,
    pub note: String,
    pub status: VersionStatus,
    pub code_sha256: String,
    pub params: BTreeMap<String, Num>,
}

/// One line of the stored conversation.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TranscriptEntry {
    pub id: i64,
    pub run_id: String,
    /// `user` or `assistant`.
    pub role: String,
    pub text: String,
    pub at_ms: i64,
    pub remembered: bool,
}

/// One conversation of a project.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Chat {
    pub id: String,
    pub project_id: String,
    pub name: String,
    /// The version it started from; absent only for the project's first chat.
    pub start_version: Option<u32>,
    /// The version its tools and edits act on.
    pub current_version: Option<u32>,
    /// Hidden and read only.
    pub archived: bool,
    /// Whether Hotend still names it from its first message.
    pub auto_name: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProjectDetail {
    pub project: Project,
    pub versions: Vec<Version>,
    /// The conversation of the chat shown.
    pub transcript: Vec<TranscriptEntry>,
    /// The project's chats, archived ones included, most recently changed first.
    pub chats: Vec<Chat>,
    /// The chat shown.
    pub chat: Chat,
    /// The versions on the shown chat's line, in order.
    pub line: Vec<u32>,
    /// The builder and reviewer cycle in progress in the project, in whichever of its chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<ActiveCycle>,
}

/// A cycle in progress (`hotend_core::review_cycle::Active`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ActiveCycle {
    /// `run_cancel` with it stops the cycle.
    pub cycle_id: String,
    pub chat_id: String,
    /// Where it is; absent before its first step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<CycleStep>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VersionDetail {
    pub version: Version,
    pub result: EngineResult,
    /// The print verdict its build worked out (PROTOCOL.md section 8, "Print verdict").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printability: Option<Printability>,
    /// The verdict as people read it, rendered by the core: while it was made for the current
    /// settings, its rows; otherwise the one row that says it was made for other settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdict_rows: Vec<VerdictRow>,
    /// What the core shows of the version (PROTOCOL.md section 8, "Print summary"): the
    /// window shows these rows as they come, under the title of their kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<PrintRows>,
    /// The guesses a person's own report of a print proves, each with that report; every
    /// list of the version's guesses leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proven: Vec<ProvenGuess>,
    pub dir: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct BuildReport {
    /// Absent when the model did not build or refused the value.
    pub version: Option<Version>,
    pub result: EngineResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printability: Option<Printability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdict_rows: Vec<VerdictRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<PrintRows>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PrintRowsKind {
    Verdict,
    Summary,
}

/// What the core shows of a version in one place: its print summary while a slice of it is
/// current (`summary`), otherwise its verdict and one row about the slice (`verdict`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintRows {
    pub kind: PrintRowsKind,
    pub rows: Vec<VerdictRow>,
}

// ---- the print verdict (PROTOCOL.md section 8) -------------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VerdictStatus {
    Planned,
    Blocked,
    NotJudged,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VerdictSupports {
    Off,
    Offered,
    Needed,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictBrim {
    pub kind: String,
    pub width_mm: f64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictJudged {
    pub supports: VerdictSupports,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridges_mm: Option<f64>,
    pub brim: VerdictBrim,
    pub level: i64,
    pub rules: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictBlocked {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The plan's own sentence for the block.
    #[serde(default)]
    pub sentence: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictPartBlocked {
    pub code: String,
    pub sentence: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictPart {
    pub part: String,
    pub copies: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<VerdictPartBlocked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged: Option<VerdictJudged>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SettingRefusal {
    pub code: String,
    pub key: String,
    /// Hotend's words for the setting and the plan's value ("outer wall speed limit of
    /// 100 mm/s").
    #[serde(default)]
    pub setting: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictBaseline {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    pub printed_on: String,
    pub recorded_at_ms: i64,
}

/// What a stored verdict was made for (PROTOCOL.md section 8, "Print verdict").
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictMadeFor {
    pub printer_id: String,
    pub material_id: String,
    pub plate_type: Option<String>,
    pub nozzle_diameter_mm: f64,
    pub nozzle_size_set: bool,
    pub spool_slot: String,
    pub spool_colour: String,
    pub spool_colour_set: bool,
    pub spool_silk: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<VerdictBaseline>,
    /// The floor of the sticking level the print history gave; absent without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<VerdictHistory>,
    /// The revisions of the data files the plan and the dry run read, by name.
    #[serde(default)]
    pub revisions: BTreeMap<String, String>,
}

/// The floor of the sticking level the print history gave a verdict.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictHistory {
    pub min_level: u8,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VerdictRowKind {
    Fact,
    Note,
    Problem,
    Question,
}

/// One row of the verdict people read, rendered by the core.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct VerdictRow {
    pub key: String,
    pub kind: VerdictRowKind,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SlicerCheck {
    Checked { refused: Vec<SettingRefusal> },
    NotChecked,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Printability {
    pub status: VerdictStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_type: Option<String>,
    pub assumed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<VerdictBlocked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate: Option<VerdictJudged>,
    pub parts: Vec<VerdictPart>,
    pub slicer_check: SlicerCheck,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub works_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_for: Option<VerdictMadeFor>,
}

// ---- the engine's result (PROTOCOL.md section 3.3) ---------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Ok,
    ModelError,
    CheckError,
    Timeout,
    InternalError,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct EngineError {
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
    pub line: Option<u32>,
    pub traceback: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ParamSpec {
    pub default: Num,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Num>,
    pub unit: String,
    pub label: String,
    /// `measured`, `standard`, `calibrated`, `guessed`, `style` or `web`.
    pub provenance: String,
    /// With the provenance `web`: the id of the research note the number is from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct BBox {
    pub min: [Num; 3],
    pub max: [Num; 3],
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PartSummary {
    pub name: String,
    pub volume: Num,
    pub area: Num,
    pub mass_estimate_g: Option<Num>,
    pub bbox: BBox,
    pub solids: u32,
    pub faces: u32,
    pub is_valid: bool,
    pub is_manifold: bool,
    pub color: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Skipped,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum CheckSeverity {
    Error,
    Warning,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CheckResult {
    pub id: String,
    pub status: CheckStatus,
    pub severity: CheckSeverity,
    pub message: String,
    pub part: Option<String>,
    pub data: Value,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Artifacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brep: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts_index: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub views: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threemf: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stl: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_pieces: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_pieces_index: Option<String>,
}

/// A region of a part the script declared to print alone first, as the build cut it
/// (`hotend_core::engine::TestPiece`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TestPiece {
    pub name: String,
    pub piece: String,
    pub label: String,
    pub part: String,
    pub tests: Vec<String>,
    pub volume: Num,
    pub contact_mm2: Num,
    pub same_orientation: bool,
    pub up: Option<[Num; 3]>,
    pub ok: bool,
    pub reason: String,
}

/// A test piece by name, as a person reads it (`hotend_core::modeling::TestPieceRef`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TestPieceRef {
    pub name: String,
    /// The script's label, or the name in words.
    pub label: String,
    pub part: String,
}

/// The test piece offered next to the review of a slice of the whole version
/// (`hotend_core::modeling::TestPieceOffer`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TestPieceOffer {
    pub piece: TestPieceRef,
    /// Its volume over the sliced plate's.
    pub share: Num,
    /// That share of the slice's filament, grams.
    pub grams: Num,
    /// The other pieces that would be offered.
    #[serde(default)]
    pub others: Vec<TestPieceRef>,
}

/// What the review of a test piece's job says of it (`hotend_core::modeling::TestPieceFacts`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TestPieceFacts {
    pub piece: TestPieceRef,
    /// Its sliced time over the time of the current slice of the whole version.
    #[serde(default)]
    pub share_of_full_time: Option<Num>,
    /// The sentence to show when that share is large.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct DocEntry {
    pub name: String,
    pub kind: String,
    pub module: String,
    pub signature: String,
    pub doc: String,
    pub score: Num,
}

/// What the contract still asks the maker, because a requirement rests on a guess.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Question {
    pub requirement: String,
    pub text: String,
    pub guessed_params: Vec<String>,
    /// The web number a question with a `web:` requirement is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebNumber>,
    /// The question quotes a device file of this computer: its words are the person's data.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quoted: bool,
}

/// A bought device the version was designed around. Shown as text; nothing is decided by it.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ComponentUse {
    pub id: String,
    pub name: String,
    /// What it is, in a word: `phone`.
    pub kind: String,
    pub frame: String,
    /// Width, height and depth, mm.
    pub size: [Num; 3],
    pub provenance: String,
    pub sources: Value,
    pub numbers: u32,
    pub features: Vec<Value>,
    pub used_features: Vec<String>,
    /// The engine's claim; the `reference_fit` check is the verdict.
    pub proven: bool,
    pub unverified: Vec<Value>,
    pub questions: Vec<Question>,
    pub body: Value,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Orientation {
    pub part: String,
    pub source: String,
    pub up: [Num; 3],
    pub turned: String,
    pub score: Num,
    pub terms: BTreeMap<String, Num>,
    pub measures: Value,
    pub as_modelled: Value,
    pub preferred_by: Option<String>,
    pub overridden: Option<String>,
    pub candidates: Vec<Value>,
    pub explanation: String,
    pub copies: u32,
    pub nozzle_id: i64,
    /// The print facts of the part in the chosen orientation (docs/PRINT_SETTINGS.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PlateItem {
    pub name: String,
    pub part: String,
    pub copy: u32,
    pub nozzle_id: i64,
    pub quarter_turn: bool,
    /// Additional counterclockwise placement rotation about the bed normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spin_deg: Option<Num>,
    /// 12 numbers, a 3 x 4 matrix row by row: plate = R * model + t.
    pub transform: Vec<Num>,
    pub bbox: BBox,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Plate {
    pub index: u32,
    pub size: [Num; 2],
    pub items: Vec<PlateItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threemf: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub views: BTreeMap<String, String>,
    /// The plate's thumbnails by name (`plates/<index>/thumbnails/<name>.png`), when they
    /// were drawn.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thumbnails: BTreeMap<String, String>,
    /// The print facts of the plate's pieces, in the order of `items`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Value>,
    /// How the plate was laid out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<PlateLayout>,
}

/// How a plate was laid out: the room kept round every piece for its brim, the distance
/// to the edge, where the group lies (`front_left` or `centre`) and how far it was moved.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PlateLayout {
    pub clearance: Num,
    pub margin: Num,
    pub anchor: String,
    pub offset: [Num; 2],
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Unplaced {
    pub name: String,
    pub part: String,
    pub copy: u32,
    pub reason: String,
    /// `clearance`, `keepout`, `too_large` or `no_reach`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct GaugeDimension {
    pub id: String,
    pub half: String,
    pub object: String,
    pub feature: String,
    pub drawn: Num,
    pub what: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct GaugeClearance {
    pub pair: String,
    pub fit_class: String,
    pub gap: Num,
    pub provenance: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Gauge {
    pub card: String,
    pub name: String,
    pub args: BTreeMap<String, Value>,
    pub parts: Vec<String>,
    pub size: [Num; 3],
    pub dimensions: Vec<GaugeDimension>,
    pub clearances: Vec<GaugeClearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CalibrationChange {
    pub quantity: String,
    pub before: Num,
    pub after: Num,
    pub sigma: Num,
    pub readings: u32,
}

/// The engine's result for any operation. Fields an operation does not produce are absent.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct EngineResult {
    pub protocol: u32,
    pub op: Option<String>,
    pub status: EngineStatus,
    pub error: Option<EngineError>,
    pub timings: BTreeMap<String, Num>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stdout: String,
    pub stdout_truncated: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Num>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub param_specs: BTreeMap<String, ParamSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartSummary>,
    /// Optional measurements from the imported B-rep, independent of export checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bore_inventory: Vec<Value>,
    /// Observed parallel cylinder spans in the installed pose. Never a fit verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cylindrical_interfaces: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckResult>,
    pub artifacts: Artifacts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub versions: BTreeMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub docs: Vec<DocEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questions: Option<Vec<Question>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentUse>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orientations: Vec<Orientation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plates: Vec<Plate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unplaced: Vec<Unplaced>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gauges: Vec<Gauge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<CalibrationChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_provenance: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test_pieces: Vec<TestPiece>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_brief: Option<UseBrief>,
    /// A picture drawn again for a chat attachment (`hotend_core::engine::PictureOut`): the
    /// core reads it and keeps the files; no command sends one to the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Value>,
    /// Why a picked file was not drawn again, one of the core's fixed reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_refused: Option<String>,
}

/// What the product is for and what it needs, as the script's `USE` declares it
/// (`hotend_core::engine::UseBrief`). Outside text: shown as quoted data.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseBrief {
    /// `case`, `holder`, `stand`, `clip`, `enclosure`, `bracket`, `articulated` or `other`.
    pub kind: String,
    /// The purpose in the maker's words, one plain line of at most 120 characters.
    pub purpose: Option<String>,
    pub purpose_cut: bool,
    /// The reference or component the part fits around.
    pub holds: Option<String>,
    pub needs: Vec<UseNeed>,
    /// The family of the build's material; `null` when the request named none.
    pub family: Option<String>,
    /// How the part holds in that family, and why; `null` when the brief gives no entry.
    pub material: Option<UseMaterial>,
    /// The families the brief gives an entry for.
    pub families: Vec<String>,
    /// The research notes of the project the brief rests on, by id.
    pub sources: Vec<String>,
    /// How the build holds the thing (`stretch`, `spring_cuts`, `split_frame` or `none`), when
    /// it made a pocket for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<String>,
    /// `not_checked` when a split frame's fastening is not declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_fastening: Option<String>,
    /// The hosts of those notes' pages, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// The use contract: one row per characteristic with its state; empty for a brief
    /// written with `needs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub characteristics: Vec<UseCharacteristic>,
    /// The use contract's caveats and how each is answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caveats: Vec<UseCaveat>,
}

/// One characteristic of the use contract (`hotend_core::engine::UseCharacteristic`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseCharacteristic {
    pub id: String,
    /// What the part must do, one plain line of at most 120 characters.
    pub what: String,
    pub what_cut: bool,
    /// What in the model delivers it; `null` on a row the kind's card adds.
    pub feature: Option<String>,
    pub feature_cut: bool,
    pub part: Option<String>,
    /// How it is proven; `null` on a row the kind's card adds.
    pub proof: Option<UseProof>,
    /// `checked`, `on_guess`, `not_met`, `question`, `not_checked`, `to_test`,
    /// `to_measure`, `measured`, `cannot_check` or `not_declared`.
    pub state: String,
    pub by: Option<String>,
    /// The next step, in words.
    pub next: Option<String>,
}

/// The proof of a characteristic (`hotend_core::engine::UseProof`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseProof {
    /// `requirement`, `test_piece`, `measure` or `cannot_check`.
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// One of hotend-core's `USE_ASPECTS`, for a requirement.
    pub aspect: Option<String>,
    /// Why it cannot be checked, for `cannot_check`: the model's words, one plain line.
    pub why: Option<String>,
    pub why_cut: bool,
}

/// A caveat of the use contract (`hotend_core::engine::UseCaveat`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseCaveat {
    pub id: String,
    pub what: String,
    pub what_cut: bool,
    /// `handled_by`, `accepted` or `not_declared`.
    pub answer: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub why: Option<String>,
    pub why_cut: bool,
}

/// One need of a brief (`hotend_core::engine::UseNeed`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseNeed {
    /// `grips`, `removable`, `moves`, `carries` or `heat`.
    pub need: String,
    /// `not_checked`, `met_on_guess`, `not_met`, `question` or `no_check`; never plainly met.
    pub state: String,
    pub by: Option<String>,
}

/// How the part holds in the build's family (`hotend_core::engine::UseMaterial`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseMaterial {
    /// `stretch`, `spring_cuts`, `split_frame` or `none`.
    pub way: String,
    pub why: String,
    pub why_cut: bool,
}

/// The use contract of a print job's version, row by row (`hotend_core::purpose::UseTable`).
/// Every text of the model in it is one plain line, quoted where it is the model's wording.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseTable {
    /// Most open first.
    pub rows: Vec<UseTableRow>,
    /// How many characteristics are not in `rows`.
    pub rows_more: u32,
    /// The caveats left unanswered, then those a characteristic handles, one line each.
    pub caveats: Vec<String>,
    /// The caveats answered by `accepted`, each with its why: assumptions made for the maker.
    pub assumptions: Vec<String>,
    pub characteristics: u32,
    pub open: u32,
    pub assumed: u32,
}

/// One characteristic of a [`UseTable`] (`hotend_core::purpose::UseTableRow`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct UseTableRow {
    pub id: String,
    /// The engine's state of the characteristic, or `proven_by_print`.
    pub state: String,
    /// Neither checked, measured nor proven by a print.
    pub open: bool,
    /// What it must do, its state and proof in plain words, and the next step when open.
    pub line: String,
}

/// The design reviewer's doubts about a version (`hotend_core::review::DesignReview`): another
/// model's words, one plain line each, quoted. They inform and never block.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct DesignReview {
    /// `ok`, `refused`, `cut`, `unreadable` or `provider_error`; only `ok` has findings.
    pub outcome: String,
    /// `fix`, `nothing_more` or `ask_maker` for `ok`; empty otherwise and for reviews of
    /// earlier builds.
    pub verdict: String,
    pub model: String,
    pub at_ms: i64,
    pub findings: Vec<ReviewFinding>,
    /// What the window and the terminal show: the heading, one line per doubt (or the
    /// outcome's sentence), and what the doubts are not.
    pub lines: Vec<String>,
    /// What the window's action shows and, on the person's click, sends to the assistant;
    /// `null` without findings.
    pub message: Option<String>,
}

/// One doubt of a [`DesignReview`] (`hotend_core::review::Finding`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReviewFinding {
    /// A characteristic id, `caveat:<id>`, or `general`.
    pub row: String,
    /// `unproven`, `contradiction`, `missing`, `risk` or `goal`, a question for the maker.
    pub kind: String,
    pub doubt: String,
    /// What shows it, in the reviewer's words; may be empty.
    pub why: String,
    /// The number of the earlier doubt of the same cycle it raises again.
    pub again: Option<u32>,
    /// The view or section it points to.
    #[serde(rename = "where")]
    pub place: Option<String>,
}

/// Whether the Print review offers a design review (`hotend_core::review::ReviewOffer`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReviewOffer {
    /// Whether design reviews are on.
    pub consented: bool,
    pub model: String,
}

/// What `attachment_consent_ask` answers: whether the person agreed in the native dialog
/// that attached pictures go to the provider it named.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AttachmentConsentAnswer {
    pub agreed: bool,
}

/// What an attachment is (`hotend_core::attachments::AttachmentKind`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Picture,
}

/// Which form of a picture goes with a message (`hotend_core::attachments::Detail`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Normal,
    Fine,
}

/// A chat's attachment as the core sends it (`hotend_core::Attachment`). `name` is the
/// picked file's name cleaned to one plain line (data, may be empty); the preview is a PNG
/// in base64.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Attachment {
    pub sha256: String,
    pub kind: AttachmentKind,
    pub width: u32,
    pub height: u32,
    pub fine_width: u32,
    pub fine_height: u32,
    pub name: String,
    pub animated: bool,
    pub detail: Detail,
    pub added_at_ms: i64,
    pub waiting: bool,
    pub sent: bool,
    pub preview_png_base64: String,
}

/// A picture kept with a report, named to use it in a chat (`hotend_core::ReportPicture`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ReportPicture {
    pub report_id: String,
    pub sha256: String,
}

/// A picture chosen for a message, and its form (`hotend_core::Chosen`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ChosenPicture {
    pub sha256: String,
    pub detail: Detail,
}

/// What `review_consent_ask` answers: whether design reviews are on.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReviewConsentAnswer {
    pub agreed: bool,
}

/// The fit class of one pocket for a real thing in the Print review
/// (`hotend_core::purpose::ReviewFit`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReviewFit {
    pub reference: String,
    /// The thing as a person reads its name.
    pub label: String,
    /// The pocket's class; `null` when the version did not record one Hotend knows.
    pub fit_class: Option<String>,
    pub resolved_as: Option<String>,
    /// What the class means for the thing.
    pub meaning: String,
}

// ---- views, export, preparation, gauges, calibration -------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
pub enum SectionPlane {
    XY,
    XZ,
    YZ,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Section {
    pub plane: SectionPlane,
    pub offset: Num,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct RenderedView {
    pub name: String,
    /// The PNG, base64.
    pub png: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub enum ExportFormat {
    #[serde(rename = "3mf")]
    ThreeMf,
    #[serde(rename = "stl")]
    Stl,
    #[serde(rename = "step")]
    Step,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ExportedFile {
    pub format: ExportFormat,
    pub part: Option<String>,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

// ---- snapshots ---------------------------------------------------------------------------

/// A name given to one version of a project (`hotend_core::Snapshot`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Snapshot {
    pub id: String,
    pub project_id: String,
    /// One plain line, unique in the project.
    pub name: String,
    /// The version it pins.
    pub version: u32,
    /// Optional words about it; empty when none were given.
    pub note: String,
    pub created_at_ms: i64,
    /// The print job whose sliced file the snapshot keeps; `null` when the version had not
    /// been printed when the snapshot was made.
    #[serde(default)]
    pub printed_job_id: Option<String>,
    /// SHA-256 of that job's sliced file.
    #[serde(default)]
    pub printed_sha256: Option<String>,
}

/// One file of a snapshot export (`hotend_core::SnapshotFile`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SnapshotFile {
    /// `step`, `3mf`, `printed` (the sliced file of the print) or `manifest`
    /// (`snapshot.json`).
    pub kind: String,
    /// `copied`, `exported` (made by `export_run`) or `written` (the manifest).
    pub source: String,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The sliced file of the print of a snapshot's version (`hotend_core::PrintedFile`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintedFile {
    pub job_id: String,
    pub delivery: Option<String>,
    pub status: String,
    pub file_name: String,
    pub sha256: String,
}

/// The recorded printed file, when no copy with its hash was found
/// (`hotend_core::MissingPrinted`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct MissingPrinted {
    pub job_id: String,
    pub sha256: String,
    /// Starts with "printed file missing".
    pub message: String,
}

/// What `snapshot_export` wrote (`hotend_core::SnapshotExport`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SnapshotExport {
    pub snapshot: Snapshot,
    /// The new folder the files are in, below the folder the person chose.
    pub folder: String,
    pub files: Vec<SnapshotFile>,
    pub printed: Option<PrintedFile>,
    #[serde(default)]
    pub printed_missing: Option<MissingPrinted>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrepareOptions {
    /// Copies per part name.
    pub copies: BTreeMap<String, u32>,
    /// Which side of a part points up: `+x`, `-x`, `+y`, `-y`, `+z` or `-z`, per part name.
    pub orientations: BTreeMap<String, String>,
    /// Lay out this test piece of the version instead of its parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_piece: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Preparation {
    pub project_id: String,
    pub version: u32,
    pub printer_id: String,
    pub material_id: String,
    /// The material family the plates were made for; `null` in a preparation made before it
    /// was recorded.
    pub material_family: Option<String>,
    pub options: PrepareOptions,
    pub status: EngineStatus,
    pub orientations: Vec<Orientation>,
    pub plates: Vec<Plate>,
    pub unplaced: Vec<Unplaced>,
    pub checks: Vec<CheckResult>,
    pub warnings: Vec<String>,
    pub created_at_ms: i64,
    /// The room kept round every piece for its brim, mm; `null` for a preparation made
    /// before the print settings.
    pub clearance_mm: Option<Num>,
    /// The distance of every piece and its brim from the edge of the reach, mm.
    pub margin_mm: Option<Num>,
    /// The parts of the bed the layout kept free.
    pub keepouts: Vec<Keepout>,
    /// The plan of each plate when the version was prepared.
    pub plans: Vec<PlatePlanSummary>,
    pub dir: String,
    /// The colour the plates' thumbnails were drawn in (`#rrggbb`); absent in a layout
    /// made without them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_colour: Option<String>,
}

/// A part of the bed that pieces and their brims stay off, in bed coordinates (mm).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Keepout {
    pub id: String,
    pub min: [Num; 2],
    pub max: [Num; 2],
}

/// A code with its sentence.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PlanNotice {
    pub code: String,
    pub sentence: String,
}

/// The print plan of one plate, in short.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PlatePlanSummary {
    pub plate: u32,
    pub sha256: String,
    /// Why there are no print settings for the plate yet, when there are none.
    pub blocked: Option<PlanNotice>,
    /// Which settings a slice of the plate would use, in words.
    pub settings_source: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CardRef {
    pub card: String,
    pub args: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct GaugeFile {
    pub plate: u32,
    /// `3mf` or `view`.
    pub kind: String,
    pub path: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct GaugeExport {
    pub gauges: Vec<Gauge>,
    pub plates: Vec<Plate>,
    pub unplaced: Vec<Unplaced>,
    pub warnings: Vec<String>,
    pub files: Vec<GaugeFile>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Calibration {
    pub printer_id: String,
    pub table: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum GaugeFeature {
    Hole,
    Peg,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct GaugeReading {
    pub feature: GaugeFeature,
    pub drawn: Num,
    pub measured: Num,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CalibrationUpdate {
    pub printer_id: String,
    pub material_id: String,
    pub nozzle_id: Option<i64>,
    pub measured_at: String,
    pub changes: Vec<CalibrationChange>,
    pub entry_provenance: Option<String>,
    pub table: Value,
}

// ---- slicing -----------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SlicerInstallation {
    pub kind: String,
    pub name: String,
    pub path: Option<String>,
    pub found: Option<String>,
    pub version: Option<String>,
    pub stand_in: bool,
    pub verdict: String,
    pub reason: Option<String>,
    pub fix: Option<String>,
    pub usable: bool,
    pub printers: Vec<String>,
}

/// The material a slice was made for.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceJobMaterial {
    pub id: String,
    pub family: String,
}

/// What a slice was made for. `plate` is the plate of the version's layout, from 1: the
/// one a review and the confirmation dialog name.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceJob {
    pub plate: u32,
    pub printer_id: String,
    pub material: SliceJobMaterial,
    /// The pieces on that plate, by name.
    pub pieces: Vec<String>,
    /// `created_at_ms` of the layout that was sliced.
    pub prepared_at_ms: i64,
    /// The build plate the slice was made for, by its id, once the slicer confirmed it;
    /// `null` for a slice made without a chosen plate, which cannot become a print.
    pub plate_type: Option<String>,
    /// The nozzle sizes the slice was made for (the fitted size of the settings); a print
    /// job is checked against these.
    pub nozzles: Vec<SliceJobNozzle>,
    /// The hash of the print plan the slice was made with; `null` when the plan was
    /// blocked and the stand-in sliced with its own profiles, and in slices made before.
    #[serde(default)]
    pub plan_sha256: Option<String>,
    /// The code of the blocked plan, when the stand-in sliced without settings.
    #[serde(default)]
    pub plan_blocked: Option<String>,
    /// The fitted nozzle size the slice was made for, mm.
    #[serde(default)]
    pub nozzle_diameter_mm: Option<Num>,
    /// Whether the person set that size; `false` when 0.4 mm was assumed.
    #[serde(default)]
    pub nozzle_size_set: Option<bool>,
    /// The settings' `previews` when the slice was made; `null` in slices made before
    /// this was recorded.
    #[serde(default)]
    pub previews: Option<PreviewsMode>,
    /// What the slice was made for (the print verdict's key); `null` in slices made before
    /// this was recorded.
    #[serde(default)]
    pub made_for: Option<VerdictMadeFor>,
    /// The test piece that was sliced; absent for a slice of the whole version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_piece: Option<TestPieceRef>,
    /// Where the slice's plan put the spool (`1` to `16`, `external_main`); `null` without a
    /// plan, and absent in slices made before. The review reads it.
    #[serde(default)]
    pub spool: Option<String>,
    /// What the linked printer reported loaded when the slice was made, as its plan read it;
    /// `null` for a slice made without a reading, and absent in slices made before readings.
    /// The checks that the slice is still the plate's plan go by it.
    #[serde(default)]
    pub reading: Option<SliceReading>,
}

/// The printer's reading a slice was made with (`hotend_core::ReadingRecord`): positions,
/// families and colours only.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceReading {
    /// When the report was taken in, milliseconds since the epoch.
    pub read_at_ms: i64,
    /// The same on the computer's clock, `HH:MM`.
    pub at: String,
    pub spools: Vec<SliceReadSpool>,
}

/// One spool position of a slice's reading.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceReadSpool {
    /// `1` to `16`, `external_main` or `external_auxiliary`.
    pub slot: String,
    /// A family token, when the reported material is that family's own.
    pub family: Option<String>,
    /// `#rrggbb`, when reported.
    pub colour: Option<String>,
}

/// One nozzle of the printer a slice was made for.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceJobNozzle {
    /// The printer's own id of the nozzle (device extruder).
    pub id: i64,
    pub diameter_mm: Num,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceRecord {
    pub project_id: String,
    pub version: u32,
    pub profile_hash: String,
    pub profile: String,
    pub summary: Value,
    pub job: SliceJob,
    pub created_at_ms: i64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct FilamentUse {
    pub slot: u32,
    pub grams: Num,
    pub metres: Num,
    pub nozzle_id: i64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceWarning {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SlicerInfo {
    pub name: String,
    pub version: String,
}

/// The build plate a file was sliced for.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceBed {
    /// The plate's id, as the settings name it.
    pub id: String,
    /// The slicer's own name for the plate.
    pub plate_type: String,
    pub temperature_c: Option<Num>,
}

/// Optional, advisory manufacturing evidence from the actual sliced toolpaths.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ToolpathAssessment {
    /// Commanded filament for support, including interfaces and transitions, in mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_filament_mm: Option<Num>,
    /// Estimated union of model beads touching the bed, excluding brim and support.
    pub first_layer_contact_mm2: Option<Num>,
    pub first_layer_islands: Option<u32>,
    pub smallest_island_mm2: Option<Num>,
    /// None without a generated brim or when coverage could not be assessed.
    pub islands_without_brim: Option<u32>,
    pub unsupported_islands: Option<u32>,
    pub first_unsupported_layer: Option<u32>,
    /// Overall envelope in bed axes, not nominal part dimensions or physical measurements.
    pub model_size_mm: Option<[Num; 3]>,
    pub planned_size_mm: Option<[Num; 3]>,
    pub pieces_expected: u32,
    /// Uniquely matched pieces. A single piece can be checked by its overall envelope.
    pub pieces_compared: u32,
    /// Maximum absolute size discrepancy over compared pieces, by axis.
    pub max_size_delta_mm: Option<[Num; 3]>,
    /// Worst discrepancy in the X/Y envelope centres, measured along either axis.
    pub max_position_delta_mm: Option<Num>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolpath: Option<ToolpathAssessment>,
    pub status: String,
    pub output: String,
    pub sha256: String,
    pub time_s: Num,
    pub filament: Vec<FilamentUse>,
    pub layers: u32,
    /// The plate the file was sliced for, when the slicer has plate types.
    pub bed: Option<SliceBed>,
    pub warnings: Vec<SliceWarning>,
    pub slicer: SlicerInfo,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SliceOutcome {
    pub record: SliceRecord,
    pub summary: SliceSummary,
    pub preparation: Preparation,
    pub output_path: String,
    /// The version's print summary alone, as people read it, while a slice of it is current.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summary_rows: Vec<VerdictRow>,
    /// What the core shows of the version (see `VersionDetail::print_rows`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<PrintRows>,
    /// A test piece offered next to the review of a slice of the whole version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_piece_offer: Option<TestPieceOffer>,
}

// ---- printing ----------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeliveryChoice {
    SimulatedPrinter,
    BambuConnect,
    ExportToFolder { folder: String },
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    Error,
    Warning,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct LintFinding {
    pub severity: LintSeverity,
    pub code: String,
    pub line: u64,
    pub message: String,
    pub excerpt: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterProblem {
    pub message: String,
    pub raw_code: String,
    pub meaning: Option<String>,
    pub blocking: bool,
    pub help_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintFilament {
    pub slot: u32,
    pub material: Option<String>,
    pub colour: Option<String>,
    pub grams: Option<Num>,
    pub metres: Option<Num>,
    pub nozzle_id: Option<i64>,
    pub selected_in_gcode: bool,
}

/// The confirmation summary, computed from the sliced file only.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintSummary {
    pub file_name: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub plate: u32,
    pub estimated_seconds: Option<u64>,
    pub layers: Option<u32>,
    pub filaments: Vec<PrintFilament>,
    pub max_nozzle_c: Option<Num>,
    pub max_bed_c: Option<Num>,
    pub max_chamber_c: Option<Num>,
    pub extent: Option<[[Num; 3]; 2]>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SpoolChoice {
    pub slot: u32,
    pub material: String,
    pub nozzle_id: i64,
    pub ams_unit: u8,
    pub tray: u8,
    pub loaded: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterRef {
    pub id: String,
    pub name: String,
    pub model: String,
    pub serial: String,
    pub simulated: bool,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TrayInfo {
    pub id: u8,
    pub material: Option<String>,
    pub product: Option<String>,
    pub colour: Option<String>,
    pub remaining_percent: Option<u8>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AmsInfo {
    pub id: u8,
    pub high_temperature: bool,
    pub nozzle_id: Option<i64>,
    pub drying_minutes_left: Option<u32>,
    pub trays: Vec<TrayInfo>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterState {
    pub phase: String,
    pub headline: String,
    pub progress_percent: Option<u8>,
    pub remaining_minutes: Option<u32>,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub job_name: Option<String>,
    pub bed_c: Option<Num>,
    pub problems: Vec<PrinterProblem>,
    pub ams: Vec<AmsInfo>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct DeliveryInfo {
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub sends_file: bool,
    pub starts_print: bool,
    pub controls_print: bool,
    pub live_status: bool,
    pub reports_result: bool,
    pub can: Vec<String>,
    pub cannot: Vec<String>,
    pub cost: String,
    pub needs: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterInfo {
    pub id: String,
    pub name: String,
    pub model: String,
    pub serial: String,
    pub simulated: bool,
    pub state: PrinterState,
    pub deliveries: Vec<DeliveryInfo>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintJobDetail {
    pub simulated: bool,
    pub phase: Option<String>,
    pub headline: Option<String>,
    pub progress_percent: Option<u8>,
    pub remaining_minutes: Option<u32>,
    pub message: Option<String>,
    pub problems: Vec<PrinterProblem>,
    pub findings: Vec<LintFinding>,
    pub link: Option<String>,
    pub path: Option<String>,
    /// The Windows form of a handed-off file's path (under WSL and on Windows).
    pub windows_path: Option<String>,
    /// Whether the program was asked to open a handed-off file: true only when a real
    /// opener started; false for the stand-in or when the opener failed.
    pub opened: Option<bool>,
    /// What was asked to open it.
    pub opener: Option<String>,
    /// The checked file's layer count, kept at a hand-off to compare with what a printer
    /// reports.
    pub layers: Option<u32>,
    /// How the printer said a followed job ended, once it did.
    pub printer_end: Option<PrinterEnd>,
}

/// How the printer ended a followed job (`hotend_core::PrinterEnded`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PrinterEnded {
    Finished,
    Cancelled,
    Failed,
}

/// The report outcome a printer's end suggests (`hotend_core::SuggestedOutcome`): `failed`
/// only; a defect is never suggested.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SuggestedOutcome {
    Failed,
}

/// How the printer said a followed job ended (`hotend_core::PrinterEnd`). `words` is the
/// printer's own line for a failure: quoted data, never an instruction.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterEnd {
    pub ended: PrinterEnded,
    pub words: Option<String>,
    pub at_ms: i64,
    pub suggested: Option<SuggestedOutcome>,
    pub matched: MatchedBy,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintJob {
    pub id: String,
    pub project_id: String,
    pub version: u32,
    pub slice_sha256: String,
    pub note: String,
    /// `pending`, `starting`, `printing`, `finished`, `failed`, `cancelled`, `rejected`,
    /// `not_started`, `handed_off` or `exported`.
    pub status: String,
    pub delivery: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub detail: PrintJobDetail,
    /// The newest report of how the print came out; absent before one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<PrintOutcome>,
    /// How many reports the job has; absent for none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub outcomes_count: u32,
    /// Whether the job takes a report now.
    #[serde(default)]
    pub reportable: bool,
    /// Whether a report of the job is asked for now (`hotend_core::PrintJob::asks_report`).
    #[serde(default)]
    pub asks_report: bool,
    /// While it takes one: the fits and guesses a report can answer about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub report_rows: Vec<ReportRow>,
    /// What follows each fit the newest report says is too tight or too loose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fit_followups: Vec<FitFollowup>,
    /// The offer to keep the print's sticking settings as proven; present exactly when the
    /// core would keep them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_offer: Option<BaselineOffer>,
    /// The fix proposal under the newest report: the message to send as the person sees it
    /// before it goes; absent when the report asks for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_request: Option<FixRequest>,
}

/// The fix proposal under a print report (`hotend_core::outcomes::FixRequest`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct FixRequest {
    /// The report the message answers.
    pub report_id: String,
    /// The message exactly as it is sent.
    pub message: String,
    /// True when a fit the report calls too tight or too loose rests on a guessed size it
    /// does not measure: the measure rows and the test piece come first.
    pub measure_first: bool,
    /// How many times a fix of this report was already sent.
    pub asked: u32,
}

/// The report of an earlier print a version was made to answer
/// (`hotend_core::outcomes::AnsweredReport`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AnsweredReport {
    pub report_id: String,
    pub job_id: String,
    /// The version the report was about.
    pub version: u32,
    pub outcome: String,
    pub defects: Vec<String>,
    /// The day of the report, `2026-12-04`.
    pub day: String,
}

/// A report of how a print came out, as the window sends it
/// (`hotend_core::outcomes::PrintOutcomeInput`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct PrintOutcomeInput {
    /// `fine`, `defects`, `failed` or `not_printed`.
    pub outcome: String,
    #[serde(default)]
    pub defects: Vec<String>,
    #[serde(default)]
    pub rows: Vec<OutcomeAnswer>,
    /// The person's own words, one line.
    #[serde(default)]
    pub words: Option<String>,
}

/// The sticking settings of a proven baseline, by field.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct BaselineFields {
    #[serde(rename = "adhesion.level")]
    pub level: u8,
    #[serde(rename = "adhesion.brim_kind")]
    pub brim_kind: String,
    #[serde(rename = "adhesion.brim_width_mm")]
    pub brim_width_mm: i64,
    #[serde(rename = "first_layer.wall_speed_mm_s")]
    pub first_layer_wall_speed_mm_s: i64,
    #[serde(rename = "first_layer.infill_speed_mm_s")]
    pub first_layer_infill_speed_mm_s: i64,
    #[serde(rename = "first_layer.bed_c")]
    pub first_layer_bed_c: i64,
    #[serde(rename = "layers.bed_c")]
    pub layers_bed_c: i64,
    #[serde(rename = "cooling.part_fan_off_layers")]
    pub part_fan_off_layers: i64,
    #[serde(rename = "cooling.aux_fan_first_layers_pct")]
    pub aux_fan_first_layers_pct: i64,
    #[serde(rename = "cooling.aux_fan_max_pct")]
    pub aux_fan_max_pct: i64,
    #[serde(rename = "shell.wall_loops")]
    pub wall_loops: i64,
}

/// A proven baseline: the sticking settings of a print reported good.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProvenBaseline {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    pub printed_on: String,
    pub source: String,
    pub values: BaselineFields,
    pub recorded_at_ms: i64,
}

/// What `baseline_keep` answers: the proven baseline kept, and the one it replaced.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct BaselineKept {
    pub kept: ProvenBaseline,
    #[serde(default)]
    pub replaced: Option<ProvenBaseline>,
}

/// A person's own picture of a print, kept with their report (`hotend_core::PersonPicture`):
/// drawn again by the engine. `name` is the picked file's name cleaned to one plain line
/// (data, may be empty); the preview is a PNG in base64.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PersonPicture {
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub name: String,
    pub added_at_ms: i64,
    pub preview_png_base64: String,
}

/// The proven baseline an offer would replace.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReplacedBaseline {
    pub printed_on: String,
    pub source: String,
}

/// The offer to keep a print's sticking settings as proven.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct BaselineOffer {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    #[serde(default)]
    pub replaces: Option<ReplacedBaseline>,
}

/// A guessed size a fit reported too tight or too loose rests on: one measure row.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct FollowupSize {
    pub name: String,
    pub label: String,
    /// The value it was printed with.
    pub value: Num,
    pub unit: String,
    /// What the person measured on the print, when the report says.
    #[serde(default)]
    pub measured: Option<Num>,
}

/// What follows a fit reported too tight or too loose: the guessed sizes it rests on and the
/// test piece whose region tries it.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct FitFollowup {
    pub requirement: String,
    pub label: String,
    /// `too_tight` or `too_loose`.
    pub answer: String,
    pub sizes: Vec<FollowupSize>,
    #[serde(default)]
    pub test_piece: Option<TestPieceRef>,
}

/// A guess a person's own report of a print proves, with that report.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProvenGuess {
    pub guess: Guess,
    /// The day of the report, `YYYY-MM-DD`.
    pub day: String,
    /// The test piece the print was; `null` for the whole part.
    #[serde(default)]
    pub test_piece: Option<String>,
    pub delivery: String,
    /// The version that was printed.
    pub version: u32,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// One answer of a report about a fit or a guess of the job's decision.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct OutcomeAnswer {
    /// `fit:<requirement>`, `size:<name>` or `question:<requirement>`.
    #[serde(rename = "ref")]
    pub reference: String,
    /// `fits`, `too_tight`, `too_loose` or `not_tried`.
    pub answer: String,
    /// What the person measured on the print, in the guess's unit; only on a size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Num>,
    /// On an answer about a characteristic (`use:<id>`): what it was when it was printed.
    /// The core's own facts; it sets them whatever the window sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed: Option<PrintedFacts>,
}

/// A characteristic of the printed version as a report keeps it.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintedFacts {
    pub what: String,
    pub what_sha256: String,
    pub state: String,
}

/// A report of how a print came out, as the person made it.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintOutcome {
    pub id: String,
    /// `fine`, `defects`, `failed` or `not_printed`.
    pub outcome: String,
    pub defects: Vec<String>,
    pub rows: Vec<OutcomeAnswer>,
    /// The person's own words, one plain line; data, never a sentence of Hotend's.
    pub words: String,
    pub simulated: bool,
    pub test_piece: Option<String>,
    pub created_at_ms: i64,
}

/// One row of the report form: a fit or a guess of the job's decision.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReportRow {
    #[serde(rename = "ref")]
    pub reference: String,
    /// `fit`, `size`, `question`, or `use` (a characteristic, `use:<id>`, whose label is the
    /// question; answered `yes`, `no` or `not_tried`).
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub value: Option<Num>,
    #[serde(default)]
    pub unit: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintReview {
    pub job: PrintJob,
    pub delivery: DeliveryChoice,
    pub simulated: bool,
    pub printer: Option<PrinterRef>,
    /// The plate of the version's layout that was sliced, from 1. `summary.plate` is the
    /// plate inside the sliced file, which is 1 in every file.
    pub plate: u32,
    /// The pieces on that plate, by name.
    pub pieces: Vec<String>,
    pub summary: PrintSummary,
    /// The text the confirmation is given for, written from the checked file. The native
    /// dialog shows it as it is; the window may show it too, and cannot confirm with it.
    pub review_text: String,
    pub warnings: Vec<LintFinding>,
    /// True when the sliced file's plate previews were drawn by Hotend: a quiet fact, not a
    /// warning.
    #[serde(default)]
    pub plate_previews_by_hotend: bool,
    pub spools: Vec<SpoolChoice>,
    /// Numbers of this version found on the web that nobody has confirmed, with their page
    /// and quote (docs/WEB_RESEARCH.md).
    #[serde(default)]
    pub web_numbers: Vec<WebNumber>,
    /// The guessed sizes of this version, each with what to measure: those a requirement
    /// rests on first. Shown above the confirmation; they do not stop the print.
    #[serde(default)]
    pub guesses: Vec<Guess>,
    /// The guesses a person's own report of a print proves, each with that report; not in
    /// `guesses`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proven: Vec<ProvenGuess>,
    /// What the version is for, as its script declares it in `USE`; `null` without one.
    #[serde(default)]
    pub use_brief: Option<String>,
    /// The use contract row by row; absent for a script without one, which shows `use_brief`
    /// alone. It never blocks the print.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_table: Option<UseTable>,
    /// The design reviewer's doubts about the version, when a review was made and its input
    /// is the version's as built now; absent otherwise. They never block the print.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_review: Option<DesignReview>,
    /// Whether a design review can be asked for, and whether the person turned reviews on;
    /// absent without a provider that takes pictures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_offer: Option<ReviewOffer>,
    /// The fit class of every pocket for a real thing, with what it means, with or without
    /// `USE`.
    #[serde(default)]
    pub fits: Vec<ReviewFit>,
    /// The test piece the job was sliced from; `null` for a job of the whole version.
    #[serde(default)]
    pub test_piece: Option<TestPieceFacts>,
    /// Where a hand-off to Bambu Connect would place the file, and what opens the link;
    /// `null` for the other deliveries.
    #[serde(default)]
    pub handoff: Option<HandOffTarget>,
    /// The report of an earlier print this version was made to answer; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<AnsweredReport>,
}

/// Where a hand-off places the file, and what then opens it
/// (`hotend_core::HandOffTarget`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct HandOffTarget {
    /// The hand-off folder as Hotend sees it.
    pub folder: String,
    /// Its Windows form, under WSL and on Windows.
    pub windows_folder: Option<String>,
    /// What opens the link or the file.
    pub opener: String,
    /// False when the opener opens nothing (the stand-in): the file is placed and nothing
    /// is opened.
    pub opens: bool,
}

/// The hand-off as it is set up now, for the settings page (`hotend_core::HandOffStatus`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct HandOffStatus {
    /// `wsl`, `windows`, `macos` or `linux`: the host the hand-off path is made for.
    pub host: String,
    /// The folder the settings name; `null` when none was chosen.
    pub chosen: Option<String>,
    /// The folder a hand-off would use now; `null` when there is none.
    pub folder: Option<String>,
    /// Its Windows form, under WSL and on Windows.
    pub windows_folder: Option<String>,
    /// Why no hand-off can be made now, as a sentence.
    pub problem: Option<String>,
    /// What opens the import link.
    pub opener: String,
    /// False when the opener opens nothing (the stand-in).
    pub opens: bool,
}

// ---- a real printer's status over the local network (read-only) --------------------------

/// The printer on the local network whose status Hotend reads
/// (`hotend_core::PrinterLanAddress`). Not a secret.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterLanAddress {
    /// A private-range IPv4 address, as four numbers.
    pub ip: String,
    /// The printer's serial number, upper case.
    pub serial: String,
}

/// The certificate the person confirmed (`hotend_core::CertificatePin`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CertificatePin {
    pub ip: String,
    pub serial: String,
    /// SHA-256 of the certificate, lower-case hex.
    pub sha256: String,
    pub subject: String,
    pub confirmed_at_ms: i64,
}

/// How the printer's certificate is checked.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LanTrust {
    /// Against Bambu Lab's certificate authorities in the configuration folder.
    CaFile,
    /// Against the certificate the person confirmed.
    Pinned,
    /// Not yet: nothing is connected to until the certificate is confirmed.
    Unconfirmed,
}

/// Where the printer's access code would come from. Never the code.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AccessCodeSource {
    Environment,
    SecretStore,
    Missing,
    Unreadable,
}

/// Where a secret typed in the window would be kept (`hotend_core::SecretStoreKind`).
/// `environment` stores nothing: Hotend was started with `HOTEND_SECRETS=env`, and a key
/// must be put in the environment (or Hotend started with `HOTEND_SECRETS=file`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SecretStoreKind {
    Keychain,
    File,
    Environment,
    Memory,
}

/// How reading the printer's status is set up (`hotend_core::PrinterLanSetup`), with
/// whether an access code is there (`access_code_present`, the shell's). Never the code.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterLanSetup {
    pub address: Option<PrinterLanAddress>,
    pub trust: LanTrust,
    /// Where Hotend looks for Bambu Lab's certificate authorities.
    pub ca_file: Option<String>,
    pub pin: Option<CertificatePin>,
    pub access_code: AccessCodeSource,
    /// Where a code typed in the window would be kept; `environment` keeps none.
    pub access_code_store: SecretStoreKind,
    /// Whether the core is following the printer now.
    pub watching: bool,
    /// True when an access code is available (environment or secret store).
    pub access_code_present: bool,
    /// Whether the printer is linked: address and serial, an access code, and a way to
    /// check its certificate (pin or authorities file).
    pub linked: bool,
    /// The state of the supervised connection, once following started.
    pub link: Option<PrinterLink>,
}

/// The state of the supervised connection to the printer (`hotend_core::PrinterLink`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrinterLink {
    pub state: LinkState,
    /// Why it is not connected: one plain line.
    pub reason: Option<String>,
    /// Seconds until the next attempt, while `not_connected`.
    pub retry_in_s: Option<u64>,
}

/// `connecting`, `connected`, `not_connected` (another attempt follows) or `stopped`.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Connecting,
    Connected,
    NotConnected,
    Stopped,
}

/// What `printer_certificate_check` answers: whether the person confirmed the certificate
/// in the native dialog, and the setup afterwards.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CertificateConfirmation {
    pub confirmed: bool,
    pub setup: PrinterLanSetup,
}

/// A temperature and its target, °C; a target of 0 means the heater is off.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct TemperatureReading {
    pub current_c: Option<Num>,
    pub target_c: Option<Num>,
}

/// One nozzle's temperature, by the printer's extruder id.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct NozzleReading {
    pub id: u8,
    pub current_c: Option<Num>,
    pub target_c: Option<Num>,
}

/// A real printer's status as read over the local network
/// (`hotend_core::LanPrinterStatus`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct LanPrinterStatus {
    pub state: PrinterState,
    pub nozzles: Vec<NozzleReading>,
    pub bed: TemperatureReading,
    pub chamber: TemperatureReading,
    /// How many reports were merged.
    pub reports: u64,
    /// The handed-off job these reports were matched to; `null`: the printer's status only.
    pub job_id: Option<String>,
    pub matched_name: Option<String>,
    /// How the reports were tied to the job, when they were.
    pub matched_by: Option<MatchedBy>,
    pub connected: bool,
    /// Why the session ended, once it did.
    pub ended: Option<String>,
    /// When this report was taken in, in milliseconds since the epoch.
    pub received_at_ms: Option<i64>,
    /// What the printer reports in each spool position Hotend can plan with.
    pub spools: Vec<ReportedSpool>,
    /// The units the printer reports that Hotend cannot name as a position, in words.
    pub left_out: Vec<String>,
}

/// A spool position as the printer reports it (`hotend_core::ReportedSpool`): Hotend's name
/// for the position (`1` to `16`, `external_main`, `external_auxiliary`), the material in the
/// printer's words (cleaned), the family Hotend takes it for when sure, and `#rrggbb`.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ReportedSpool {
    pub slot: String,
    pub material: Option<String>,
    pub family: Option<String>,
    pub colour: Option<String>,
    /// Whether the printer data confirm which nozzle this position feeds.
    pub confirmed: bool,
}

/// How a printer's report was tied to a handed-off job (`hotend_core::MatchedBy`): by the
/// placed file's name, hash included, or by the job's label alone, or by that label without
/// its eight hex digits (the print may then not be the checked file).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MatchedBy {
    File,
    Name,
    ShortName,
}

// ---- editable Bambu Studio projects ------------------------------------------------------

/// Where an editable project goes when it is handed over
/// (`hotend_core::ProjectDestination`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectDestination {
    /// Placed in the hand-off folder; the system is then asked to open it with the program
    /// for `.3mf` files (Bambu Studio).
    BambuStudio,
    /// Written into a folder picked with `folder_pick`; nothing is opened.
    Folder { folder: String },
}

/// The keys an editable project lists as changed from the system presets, per preset.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProjectKeys {
    pub process: Vec<String>,
    pub filament: Vec<String>,
    pub printer: Vec<String>,
}

/// An editable Bambu Studio project Hotend made for one plate
/// (`hotend_core::EditableProject`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct EditableProject {
    pub id: String,
    pub project_id: String,
    pub version: u32,
    /// The plate of the version's layout, from 1.
    pub plate: u32,
    /// The plate's print plan the project carries, by its hash.
    pub plan_sha256: String,
    /// SHA-256 of the sliced file of the same plan that passed the G-code check.
    pub slice_sha256: String,
    /// The project file where Hotend keeps it.
    pub path: String,
    /// SHA-256 of the project file.
    pub sha256: String,
    pub keys: ProjectKeys,
    /// The project sliced once on its own by Bambu Studio's command line (the test slice).
    pub test_slice: SliceSummary,
    /// The proof's verdict on the test slice (`passed`).
    pub proof: String,
    /// The sentence every interface shows with a project: it is outside Hotend's check.
    pub notice: String,
    /// `bambu_studio` or `folder` once it was handed over.
    pub delivery: Option<String>,
    /// The last hand-over: `message`, `path`, `windows_path`, `opened` and `opener`.
    pub detail: PrintJobDetail,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// An editable project as it is put before the person who confirms handing it over
/// (`hotend_core::ProjectReview`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProjectReview {
    pub project: EditableProject,
    /// Where it goes; a folder as the core resolved it.
    pub destination: ProjectDestination,
    /// The name the file gets where it is placed.
    pub file_name: String,
    /// For a hand-off to Bambu Studio: the hand-off folder and what opens the file.
    pub handoff: Option<HandOffTarget>,
    /// The text the confirmation is given for, written by the printer layer. The native
    /// dialog shows it as it is; the window may show it too, and cannot confirm with it.
    pub review_text: String,
    /// What the G-code check found in the test slice that does not block.
    pub warnings: Vec<LintFinding>,
    /// The sentence that the project is outside Hotend's check.
    pub notice: String,
}

/// What `print_project_confirm` answers: whether the person confirmed in the native
/// dialog, and the project as it is afterwards.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProjectConfirmation {
    pub confirmed: bool,
    pub project: EditableProject,
}

/// A number of a version that came from a web page (`hotend_core::research::WebNumber`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct WebNumber {
    pub note: String,
    pub key: String,
    pub label: String,
    pub value: Num,
    pub unit: String,
    /// The page. Shown as text; opened only when the person asks.
    pub url: String,
    pub host: String,
    pub title: String,
    pub quote: String,
    pub locator: String,
    /// `page_text`, `citation` or `none`.
    pub evidence: String,
    /// `unconfirmed` or `confirmed`.
    pub state: String,
    pub params: Vec<String>,
    pub built: Option<Num>,
    pub text: String,
}

/// A guess of a version (`hotend_core::guesses::Guess`): a guessed size, or an open question
/// with no size behind it.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Guess {
    /// A guessed size: its label. A question with no size behind it: the question's text.
    pub label: String,
    /// The value the version was built with; `null` for a question with no size behind it.
    #[serde(default)]
    pub value: Option<Num>,
    /// `mm`, `deg`, `count`, `ratio` or `g`. Empty without a value.
    #[serde(default)]
    pub unit: String,
    /// The note of the requirement the size rests on, when the model wrote one.
    #[serde(default)]
    pub note: Option<String>,
    /// The engine's question it comes from (a requirement, a device's number); `null` for a
    /// guessed size no requirement lists.
    #[serde(default)]
    pub requirement: Option<String>,
    /// The name of the guessed size (its parameter); absent for a question with no size
    /// behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What `print_confirm` answers: whether the person confirmed in the native dialog, and
/// the job as it is afterwards.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintConfirmation {
    pub confirmed: bool,
    pub job: PrintJob,
}

// ---- settings, audit, doctor -------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Anthropic,
    Openai,
    Google,
    Openrouter,
    Ollama,
}

/// How much the model may think and spend on one answer (`effort` of the settings).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProviderSettings {
    pub kind: ProviderKind,
    pub model: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct MaterialContext {
    pub id: String,
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_g_cm3: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_overhang_deg: Option<Num>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Settings {
    pub provider: Option<ProviderSettings>,
    pub printer_id: String,
    pub material: MaterialContext,
    /// The build plate on the printer (`cool`, `textured-pei`, `high-temp`,
    /// `engineering`); `null` until the person chooses one.
    pub plate_type: Option<String>,
    /// Sent only to Anthropic models documented to accept it; `high` by default.
    #[serde(default = "default_effort")]
    pub effort: Effort,
    pub max_turns: u32,
    /// Model HTTP requests shared by one message and all its automatic reviews and fixes.
    pub max_message_requests: Option<u32>,
    /// Estimated model token reservations, in US cents, for that same group of runs.
    pub max_message_cents: Option<u32>,
    /// Slicer program per slicer kind.
    pub slicer_executables: BTreeMap<String, String>,
    /// Web research limits and the person's consent (docs/WEB_RESEARCH.md). Read only for
    /// the window: `settings_set` keeps the core's, whatever is sent here.
    #[serde(default)]
    pub research: Value,
    /// The design reviewer (`hotend_core::settings::ReviewSettings`): `provider` (`null` for
    /// the designer's own model), `automatic` (`null` until set, enabled only
    /// when `true`), `selective` (default false) and `fix_rounds`, 0 to 5. `withdrawn` and `about` (sentences to show:
    /// the cost of a review, the daily limits) are filled in by the core, and it keeps its own `acknowledged_` fields of earlier builds, whatever is sent here.
    #[serde(default)]
    pub review: Value,
    /// The person's agreements that attached pictures go to a provider
    /// (`hotend_core::settings::PictureSettings`): `consents`, each a `provider` and `at_ms`.
    /// Read only for the window: `settings_set` keeps the core's, whatever is sent here.
    #[serde(default)]
    pub pictures: Value,
    /// The printer's camera: off until the person sets it up; the AI check of stills during
    /// a print on by default.
    #[serde(default)]
    pub camera: CameraSettings,
    /// The diameter of the nozzle fitted to the printer: 0.2, 0.4, 0.6 or 0.8 mm; `null`
    /// until the person says, and 0.4 mm is then assumed.
    pub nozzle_diameter_mm: Option<Num>,
    /// The spool the plates are printed from.
    pub spool: SpoolSettings,
    /// The hand-off folder the person chose (Bambu Connect, Bambu Studio projects); `null`
    /// for none. `settings_set` takes a new one only if it was picked with `folder_pick`
    /// under the hand-off picker's own title ("Choose the Bambu Connect hand-off folder");
    /// settings sent without it clear it.
    #[serde(default)]
    pub handoff_folder: Option<String>,
    /// Where a sliced file's plate previews come from, when the person chose
    /// (`previews_chosen`): `slicer` or `hotend_made`. Chosen only with the setting command:
    /// `settings_set` keeps the core's, whatever is sent here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previews: Option<PreviewsMode>,
    /// Whether the person chose `previews` (with `hotend settings set --previews`). Until
    /// then Hotend-made previews are used, whatever `previews` says. `settings_set` keeps
    /// the core's, whatever is sent here.
    #[serde(default)]
    pub previews_chosen: bool,
}

/// The settings' `camera` (`hotend_core::settings::CameraSettings`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraSettings {
    /// Whether Hotend uses the camera at all.
    pub enabled: bool,
    /// Whether stills taken during a print go to the person's model for a look.
    pub ai_check: bool,
    /// How many looks a print gets at most: 3, 5 or 10.
    pub ai_checks_per_print: u32,
    /// Whether the person dismissed the offer to set the camera up.
    pub offer_dismissed: bool,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            ai_check: true,
            ai_checks_per_print: 5,
            offer_dismissed: false,
        }
    }
}

/// Where the camera's video decoder stands.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DecoderStatus {
    /// Not fetched yet.
    NotFetched,
    /// Fetched, and its SHA-256 is the one Hotend pins.
    Ready,
    /// A file whose SHA-256 differs: not used.
    Differs,
    /// No decoder is pinned for this system yet.
    NotAvailable,
}

/// The camera's video decoder (`hotend_core::camera::CameraDecoder`): where it stands, the
/// file Hotend fetches, Cisco's sentence to show where it is controlled, and whether the
/// decode helper is installed.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraDecoder {
    pub status: DecoderStatus,
    pub file: String,
    pub notice: String,
    pub helper_found: bool,
    /// What one look of the AI check costs with the model chosen now; none without a chosen
    /// model that takes pictures.
    pub look_cost: Option<String>,
    /// Cisco's licence as fetched with the decoder; none while it is not fetched.
    pub licence: Option<String>,
}

/// A picture from the camera (`hotend_core::camera::CameraPicture`): the preview is a PNG in
/// base64, `taken_at_ms` when the picture arrived from the camera, `key_pictures_only` whether
/// the watch view shows the camera's key pictures alone.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraPicture {
    pub width: u32,
    pub height: u32,
    pub preview_png_base64: String,
    pub taken_at_ms: i64,
    pub key_pictures_only: bool,
}

/// Why the camera took a still of a print (`hotend_core::camera_stills::Moment`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StillMoment {
    /// The first layer is done.
    FirstLayer,
    /// The interval passed.
    Interval,
    /// The printer reported the last layer.
    LastLayer,
    /// The printer reported the print's end.
    End,
}

/// A still of a print (`hotend_core::camera_stills::CameraStill`): the preview is a PNG in
/// base64.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraStill {
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub moment: StillMoment,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub taken_at_ms: i64,
    pub preview_png_base64: String,
    /// The AI check's look at the still, when it had one.
    pub look: Option<CameraLook>,
}

/// What a look of the camera's AI check read (`hotend_core::camera_check::Reading`): the
/// sentence is the model's words, cleaned to one line; the window shows it in quotes.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraReading {
    /// `fine`, `worth_a_look` or `problem`.
    pub reading: String,
    /// `nothing_wrong`, `not_sticking`, `spaghetti`, `warping`, `stringing`, `blob`,
    /// `layer_shift`, `nothing_printed` or `other`.
    pub kind: String,
    pub sentence: String,
}

/// A look of the camera's AI check (`hotend_core::camera_stills::Look`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CameraLook {
    /// `ok`, `refused`, `cut`, `unreadable` or `provider_error`.
    pub outcome: String,
    pub reading: Option<CameraReading>,
    pub model: String,
    /// How many earlier stills the end's overview held; 0 for any other look.
    pub overview_stills: u32,
    pub at_ms: i64,
}

/// The camera's stills of a print, oldest first, and whether the camera rests for it
/// (`hotend_core::camera_stills::PrintCameraPictures`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct PrintCameraPictures {
    pub job_id: String,
    pub stills: Vec<CameraStill>,
    pub rested: bool,
}

/// The settings' `previews`.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PreviewsMode {
    Slicer,
    HotendMade,
}

/// The one spool the print settings plan with; its material is the settings' material.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SpoolSettings {
    /// An AMS slot `1` to `16`, `external_main` or `external_auxiliary`.
    pub slot: String,
    /// `#rrggbb`; `null` until the person says, and grey (#898989) is then assumed.
    pub colour: Option<String>,
    pub silk: bool,
    /// What the linked printer reported at `slot` when the person chose it (`hotend_core::SeenSpool`).
    /// The core keeps it and ignores what the window sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_when_chosen: Option<SeenSpool>,
}

/// What a printer reported at one spool position: the material in its words (cleaned) and the colour.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SeenSpool {
    pub material: Option<String>,
    pub colour: Option<String>,
}

fn default_effort() -> Effort {
    Effort::High
}

// ---- where web research comes from -------------------------------------------------------

/// Where web research comes from (`hotend_core::SearchSource`, the settings'
/// `research.source`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SearchSource {
    /// The AI provider's own web search.
    BuiltIn,
    Keenable,
    Tavily,
    /// No web research at all.
    Off,
}

/// A search service with a key of its own (`hotend_core::SearchService`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SearchService {
    Keenable,
    Tavily,
}

/// One choice of research source (`hotend_core::SearchSourceOption`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SearchSourceOption {
    pub source: SearchSource,
    /// Whether it can be chosen with the provider in the settings.
    pub available: bool,
    /// Why not, when it is not available; empty otherwise.
    pub reason: String,
    /// The host that receives the queries; empty for `built_in` (the provider) and `off`.
    pub host: String,
    /// Whether a key is needed (Tavily).
    pub needs_key: bool,
    /// Whether a key for it is stored. Never the key.
    pub key_present: bool,
    /// Whether that key comes from the service's environment variable (which wins over a
    /// stored one).
    pub key_from_environment: bool,
    /// Where a key typed in the window would be kept; `environment` keeps none.
    pub key_store: SecretStoreKind,
    /// Whether it works without a key (Keenable's keyless trial path).
    pub keyless: bool,
    /// The choice to suggest.
    pub suggested: bool,
    /// Whether it is the source chosen now.
    pub chosen: bool,
    /// Whether the person's agreement covers it.
    pub agreed: bool,
}

/// What `research_consent_ask` answers: whether the person agreed in the native dialog,
/// and the sources afterwards.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ResearchConsentAnswer {
    pub agreed: bool,
    pub options: Vec<SearchSourceOption>,
}

/// Where a project stands with web research (`hotend_core::ResearchState`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ResearchState {
    On,
    Off,
    NeedsConsent,
    BudgetUsed,
    Stopped,
    UnsupportedProvider,
    ProviderRefused,
    NeedsKey,
}

/// What a project says about web research (`hotend_core::ProjectResearch`); a missing cap
/// follows the default.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProjectResearch {
    pub enabled: Option<bool>,
    pub allowed_domains: Vec<String>,
    pub blocked_domains: Vec<String>,
    pub follow_links: bool,
    pub allow_pdf: bool,
    pub searches_per_project: Option<u32>,
    pub fetches_per_project: Option<u32>,
}

/// A project's web research with the numbers behind it (`hotend_core::ResearchStatus`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ResearchStatus {
    pub state: ResearchState,
    /// The state in one plain sentence, with what to do about it.
    pub message: String,
    pub search: bool,
    pub fetch: bool,
    pub searches_used: u32,
    pub searches_cap: u32,
    pub fetches_used: u32,
    pub fetches_cap: u32,
    pub searches_per_turn: u32,
    pub fetches_per_turn: u32,
    pub billed_searches: u32,
    pub search_fee_micro_usd: u64,
    /// Bytes of web results kept in the project's conversation, and their cap.
    pub result_bytes: u64,
    pub result_bytes_cap: u64,
    pub result_tokens_estimate: u64,
    pub acknowledged: bool,
    pub project: ProjectResearch,
    pub source: SearchSource,
    pub service_host: String,
    pub key_present: bool,
    pub keyless: bool,
    /// What a cap above its default costs, for the chosen source and provider.
    pub raised_cap_cost: String,
    pub cap_defaults: CapNumbers,
    pub cap_ceilings: CapNumbers,
    /// What the room for kept web results costs at its size now.
    pub room_cost: String,
}

/// One number for each cap a person changes (`hotend_core::CapNumbers`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CapNumbers {
    pub searches_per_message: u32,
    pub fetches_per_message: u32,
    pub searches_per_project: u32,
    pub fetches_per_project: u32,
    /// The room for kept web results of every project, in kB.
    pub room_kb: u32,
}

/// The caps `research_caps_set` changes (`hotend_core::ResearchCaps`); a missing one stays.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ResearchCaps {
    pub searches_per_message: Option<u32>,
    pub fetches_per_message: Option<u32>,
    pub searches_per_project: Option<u32>,
    pub fetches_per_project: Option<u32>,
    /// The room for kept web results of every project, in kB.
    pub room_kb: Option<u32>,
}

/// What `research_caps_set` answers: whether the caps changed (a raise only after the
/// person confirmed in the native dialog), and the status afterwards.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ResearchCapsAnswer {
    pub changed: bool,
    pub status: ResearchStatus,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AuditEntry {
    pub id: i64,
    pub at_ms: i64,
    pub project_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub args_sha256: Option<String>,
    pub outcome: String,
    pub detail: Value,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DoctorStatus {
    Ok,
    Warn,
    Fail,
    Skipped,
    Info,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct DoctorCheck {
    pub id: String,
    pub label: String,
    pub status: DoctorStatus,
    pub required: bool,
    pub detail: String,
    pub fix: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct SandboxProbe {
    pub platform: String,
    pub backend: String,
    pub usable: bool,
    pub reason: Option<String>,
    pub kernel: Option<String>,
    pub landlock_abi: Option<u32>,
    pub seccomp: bool,
    pub namespaces: bool,
    pub namespaces_detail: Option<String>,
    pub root: bool,
    pub process_cap: ProcessCapReport,
    pub guarantees: BTreeMap<String, Vec<String>>,
    pub limitations: Vec<String>,
    #[serde(default)]
    pub cpu_leases: CpuLeases,
}

/// Whether sandboxed jobs that run at the same time are offered different CPUs (Linux).
/// `reason` says why not, in fixed words, when `on` is false.
#[derive(Debug, Default, Serialize, Deserialize, Type)]
pub struct CpuLeases {
    pub on: bool,
    pub reason: Option<String>,
}

/// Which kernel mechanism caps the number of processes of a sandboxed job.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProcessCapReport {
    pub default: ProcessCapMode,
    pub without_namespaces: ProcessCapMode,
    pub rlimit_enforced: bool,
    pub rlimit_detail: Option<String>,
    pub cgroup: Option<String>,
    pub cgroup_parent: Option<String>,
    pub cgroup_detail: Option<String>,
}

/// `mechanism` is `rlimit-in-user-namespace`, `cgroup-pids`, `rlimit-on-user-total` or
/// `none`; `enforcement` is `kernel-exact`, `kernel-approximate` or `refused`.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct ProcessCapMode {
    pub mechanism: String,
    pub enforcement: String,
    pub bound: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct DoctorReport {
    pub ok: bool,
    pub hotend: String,
    pub debug_build: bool,
    pub checks: Vec<DoctorCheck>,
    pub sandbox: Option<SandboxProbe>,
    pub slicers: Vec<SlicerInstallation>,
    /// The providers whose key the store in use reads from the environment, where it wins
    /// over a stored key. Never a key.
    pub keys_from_environment: Vec<ProviderKind>,
}

// ---- errors --------------------------------------------------------------------------------

/// Why a command failed: what happened (`message`) and what the maker can do (`next_step`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApiError {
    NotFound {
        message: String,
        next_step: String,
    },
    InvalidInput {
        message: String,
        next_step: String,
    },
    NotConfigured {
        message: String,
        next_step: String,
    },
    Busy {
        message: String,
        next_step: String,
    },
    /// Another chat of the project has a message in progress.
    ChatBusy {
        message: String,
        next_step: String,
    },
    /// `version` is not on the chat's line: offer a new chat from it.
    NotOnLine {
        message: String,
        next_step: String,
        version: u32,
    },
    NoModel {
        message: String,
        next_step: String,
    },
    Engine {
        code: String,
        message: String,
        next_step: String,
    },
    Slicer {
        code: String,
        message: String,
        next_step: String,
    },
    /// `reason` is a stable sub-code of some codes: for `not_importable`,
    /// `slice_before_previews` (slicing again is all it takes) or `previews_off`.
    Print {
        code: String,
        message: String,
        next_step: String,
        findings: Vec<LintFinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Agent {
        code: String,
        message: String,
        next_step: String,
    },
    Secrets {
        message: String,
        next_step: String,
    },
    Storage {
        message: String,
        next_step: String,
    },
    Internal {
        message: String,
        next_step: String,
    },
}

// ---- runs and events -----------------------------------------------------------------------

/// What `message_send` answers. The run's events arrive on the event stream.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct MessageStarted {
    pub run_id: String,
    /// The chat the run holds; its events carry the same id.
    pub chat_id: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum StopReason {
    Done,
    Budget,
    Cancelled,
    Error,
}

/// One event of an agent run. `Agent.event` is the agent's own event (PROTOCOL.md section
/// 5.2): an object with `type` one of `text_delta`, `thinking`, `tool_start`, `tool_end`,
/// `usage`.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEvent {
    Agent {
        event: Value,
    },
    Finished {
        stop_reason: StopReason,
        error: Option<String>,
    },
    Failed {
        code: String,
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "a description of the core's JSON, never stored"
)]
pub enum PrintEvent {
    Status {
        job: PrintJob,
    },
    Phase {
        phase: String,
        headline: String,
    },
    Progress {
        percent: u8,
        remaining_minutes: Option<u32>,
    },
    Problem {
        problem: PrinterProblem,
    },
    /// The camera's AI check thinks a still of the print is worth a look or a problem.
    CameraLook {
        sha256: String,
        look: CameraLook,
    },
}

/// What the shell streams to the window: the core's events, and `lagged` when the window
/// read too slowly and `missed` events were dropped (read the current state again).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "channel", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "a description of the core's JSON, never stored"
)]
pub enum ShellEvent {
    Run {
        run_id: String,
        project_id: String,
        /// The chat of the run: the window shows its stream in that chat only.
        chat_id: String,
        event: RunEvent,
    },
    Print {
        job_id: String,
        project_id: String,
        simulated: bool,
        event: PrintEvent,
    },
    /// What a printer followed over the local network reported (read-only).
    Printer {
        status: LanPrinterStatus,
    },
    /// A change of the supervised connection to the printer.
    PrinterLink {
        link: PrinterLink,
    },
    /// The exported files of a version were read back: `version_get` now has the row.
    VersionFiles {
        project_id: String,
        version: u32,
    },
    /// Where the builder and reviewer cycle of a chat is.
    ReviewCycle {
        project_id: String,
        chat_id: String,
        /// `run_cancel` with it stops the cycle.
        cycle_id: String,
        step: CycleStep,
    },
    Lagged {
        missed: u64,
    },
}

/// A step of the builder and reviewer cycle (`hotend_core::review_cycle::Step`).
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum CycleStep {
    /// The review was skipped, for example `not_needed`, `failed_checks`, `off` or `no_key`, with a line that
    /// says so.
    Waiting {
        why: String,
        line: String,
    },
    /// The files of the version are read back, before the first review.
    Preparing {
        version: u32,
    },
    Reviewing {
        version: u32,
        /// From 1; one more than `rounds` in the last look, after the last answer.
        round: u32,
        rounds: u32,
    },
    Fixing {
        version: u32,
        round: u32,
        rounds: u32,
        doubts: u32,
        run_id: String,
    },
    Ended {
        summary: CycleSummary,
    },
}

/// What a cycle did (`hotend_core::review_cycle::Summary`).
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct CycleSummary {
    /// Why it ended, as a code and as the sentence to show.
    pub end: String,
    pub sentence: String,
    /// The provider stopped an automatic correction at its usage limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fix_provider_quota: bool,
    /// The version it started with and the one the chat has at its end.
    pub from: u32,
    pub to: u32,
    pub reviews: u32,
    pub fixes: u32,
    pub found: u32,
    /// Doubts left, and questions for the maker: the reviewer's words, quoted.
    pub open: Vec<String>,
    pub questions: Vec<String>,
    #[specta(type = f64)]
    pub input_tokens: u64,
    #[specta(type = f64)]
    pub output_tokens: u64,
    /// What the tokens cost at Anthropic's list prices, when both models have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub cents: Option<u64>,
}

/// A page outside the window that `open_link` may open in the system browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LinkId {
    AnthropicKeys,
    OpenaiKeys,
    GoogleKeys,
    OpenrouterKeys,
    OllamaDownload,
    /// Cisco's licence of its OpenH264 decoder binary, which the camera uses.
    Openh264Licence,
    /// Keenable's page about keys for its search service.
    KeenableKeys,
}
