//! Model operations on a project: build a new version, change a parameter, re-run checks,
//! render, measure, search the docs and export.
//!
//! This is the one place that turns an engine job into project state, used by both the tool
//! gateway (for the agent) and the facade (for the UI and the CLI).
//!
//! Guarantees:
//! - A version is created only from a build whose worker exited normally with status `ok`
//!   or `check_error` and whose required artefacts all passed the hostile-input checks.
//!   Anything else leaves the project untouched.
//! - Artefacts are stored under names the core chooses; a result that reports any other
//!   path for them is refused.
//! - Builds of one project never overlap.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::{
    Artifacts, BuildOrient, BuildRequest, CheckOptions, DocEntry, DocsRequest, EngineContext,
    EngineLimits, EngineRequest, EngineResult, EngineStatus, ExportFormat, ExportRequest,
    MeasureRequest, Outputs, Section, VIEW_NAMES, ViewsRequest,
};
use crate::jobs::{FinishedJob, JobError, JobFile, JobRunner, JobScope};
use crate::paths::{DataDir, PathError};
use crate::settings::{SETTINGS_KEY, Settings};
use crate::store::{NewAudit, NewVersion, Store, StoreError, Version, VersionStatus};
use crate::util::{is_model_name, sha256_hex};

mod baseline;
mod export;
mod plan;
pub(crate) mod planner;
mod plates;
mod preview;
mod printability;
pub(crate) mod readback;
pub mod summary_text;
pub mod test_pieces;
mod turn;
pub mod verdict_text;

pub use baseline::{
    BASELINES_FILE, BaselineFields, BaselineRemoval, BaselineStore, InvalidBaseline, MAX_BASELINES,
    MAX_SOURCE_CHARS, ProvenBaseline,
};
pub(crate) use plan::seen_when_chosen;
pub use plan::{
    PRINT_MARGIN_MM, PlanAsItStands, PlanBaseline, PlanBasis, PlanChecklistItem, PlanDecision,
    PlanNotice, PlanRecord, PlatePlan, PrintPlanView, required_clearance, settings_source,
    verify_record,
};
pub use plan::{READING_MAX_AGE_MS, ReadSpoolRecord, ReadingRecord, slice_reading};
pub use plates::{
    Calibration, CalibrationUpdate, GaugeExport, GaugeFile, MAX_COPIES, PlatePlanSummary,
    PlateThumbnails, Preparation, PrepareOptions,
};
pub use printability::{
    BaselineId, Blocked, Brim, Judged, MadeFor, PartBlocked, PartLine, Printability, SlicerCheck,
    Supports, Verdict, VerdictStatus, judge,
};
pub use test_pieces::{
    OFFER_SHARE, REVIEW_SHARE, TEST_PIECES_BREP, TEST_PIECES_INDEX, TestPieceFacts, TestPieceOffer,
    TestPieceRef,
};
pub(crate) use turn::{DesignTurn, changed_reference, same_reference, target_summary};
pub use verdict_text::{RowKind, VerdictRow};

/// Largest model script (the engine's own limit).
pub const MAX_CODE_BYTES: usize = 512 * 1024;
const MAX_GEOMETRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 64 * 1024;
const MAX_PNG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CALIBRATION_BYTES: u64 = 1024 * 1024;
/// Wall-clock limit of a `sweep` job, and the time after which it starts no further setting
/// (those left are reported as not run).
pub(crate) const SWEEP_WALL_SECONDS: u64 = 240;
const SWEEP_BUDGET_SECONDS: f64 = 180.0;
/// How long a verdict's reading of the installed slicer profiles may take before it counts
/// as failed (the reader's own sandbox limit is shorter).
const SETTINGS_READ_SECONDS: u64 = 120;
/// How the print verdict of a build is worked out (`CoreConfig::verdict`). Not a person's
/// setting: the product sets it when it builds the core; tests set what they need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictOptions {
    /// How long a verdict waits for a reading of the installed slicer profiles it started
    /// before it says `not_checked` (the reading carries on for the next build). Default
    /// 300 ms; the reading of real profiles took 12 ms.
    pub settings_read_wait: std::time::Duration,
    /// The revisions of the data the dry run decides with (`keymap`), as the product's slicer
    /// integration gives them (`hotend_slicer::verdict_data_revisions`). They join what a
    /// verdict or a slice was made for; fixed when the core is built and never taken from the
    /// installed slice backend, so installing, replacing or removing one changes nothing.
    /// Default: none.
    pub data_revisions: BTreeMap<String, String>,
}

impl Default for VerdictOptions {
    fn default() -> Self {
        Self {
            settings_read_wait: std::time::Duration::from_millis(300),
            data_revisions: BTreeMap::new(),
        }
    }
}
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Why a model operation failed.
#[derive(Debug, thiserror::Error)]
pub enum ModelingError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Job(#[from] JobError),
    #[error(transparent)]
    Path(#[from] PathError),
    /// The project has no version yet; build one first.
    #[error("the project has no model yet; write model code first")]
    NoCurrentVersion,
    /// An argument is out of bounds.
    #[error("{0}")]
    Invalid(String),
    /// An assistant edit would lose a size or weaken the design contract.
    #[error("{0}")]
    DesignConflict(String),
    /// A file of the core's own could not be read or written.
    #[error("cannot access {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl ModelingError {
    /// A short stable code for audit entries and tool errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Store(StoreError::NotFound { .. }) => "not_found",
            Self::Store(_) | Self::Path(_) | Self::Io { .. } => "storage_error",
            Self::Job(error) => error.code(),
            Self::NoCurrentVersion => "no_current_version",
            Self::Invalid(_) => "invalid_arguments",
            Self::DesignConflict(_) => "design_conflict",
        }
    }
}

/// What a version was built for: the settings its fits were resolved from and its checks
/// ran against. Stored with the version as `built_for.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltFor {
    pub printer_id: String,
    pub material_id: String,
    /// The material's family at the build; `None` in a version built before it was
    /// recorded (then only the id is compared).
    #[serde(default)]
    pub material_family: Option<String>,
    /// SHA-256 of the printer's calibration table at the build; `None` when there was
    /// none (the engine's default fits).
    pub calibration_sha256: Option<String>,
    /// The fitted nozzle's diameter at the build, in mm
    /// ([`crate::profiles::fitted_nozzle_diameter`]); `None` in a version built before it
    /// was recorded. Every build before then told the engine 0.4 mm whatever the settings
    /// said, so such a record counts as built for 0.4 mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nozzle_mm: Option<f64>,
}

impl BuiltFor {
    const FILE: &'static str = "built_for.json";

    /// What a build would be for now.
    pub(crate) fn of(settings: &Settings, calibration: &Path) -> Self {
        let table = std::fs::symlink_metadata(calibration)
            .ok()
            .filter(|metadata| metadata.is_file() && metadata.len() <= MAX_CALIBRATION_BYTES)
            .and_then(|_| std::fs::read(calibration).ok());
        Self {
            printer_id: settings.printer_id.clone(),
            material_id: settings.material.id.clone(),
            material_family: Some(settings.material.family.clone()),
            calibration_sha256: table.map(|bytes| sha256_hex(&bytes)),
            nozzle_mm: Some(crate::profiles::fitted_nozzle_diameter(settings)),
        }
    }

    /// The warning of a print of the version in `dir` sliced for `printer_id` and
    /// `material_id` of `material_family` with a nozzle `nozzle_mm` wide, with the
    /// printer's calibration table at `calibration` as it is now, when the version was built
    /// for something else. `None` when they agree or the version does not say. The same
    /// sentence as the preparation's; a warning, never a block.
    pub(crate) fn print_warning(
        dir: &Path,
        number: u32,
        printer_id: &str,
        material_id: &str,
        material_family: Option<&str>,
        nozzle_mm: Option<f64>,
        calibration: &Path,
    ) -> Option<String> {
        let built = Self::read(dir)?;
        let table = std::fs::symlink_metadata(calibration)
            .ok()
            .filter(|metadata| metadata.is_file() && metadata.len() <= MAX_CALIBRATION_BYTES)
            .and_then(|_| std::fs::read(calibration).ok())
            .map(|bytes| sha256_hex(&bytes));
        let mut differs = Vec::new();
        if built.printer_id != printer_id {
            differs.push(format!(
                "the printer `{}` (now `{printer_id}`)",
                built.printer_id
            ));
        }
        if built.material_id != material_id {
            differs.push(format!(
                "the material `{}` (now `{material_id}`)",
                built.material_id
            ));
        } else if let (Some(family), Some(material_family)) = (
            built.material_family.as_deref(),
            material_family.filter(|family| !family.is_empty()),
        ) && family != material_family
        {
            differs.push(format!(
                "the material `{material_id}` as {family} (now {material_family})"
            ));
        }
        let built_mm = built
            .nozzle_mm
            .unwrap_or(crate::profiles::DEFAULT_NOZZLE_DIAMETER);
        if let Some(now_mm) = nozzle_mm
            && (built_mm - now_mm).abs() > 1e-6
        {
            differs.push(format!(
                "a {} mm nozzle (now {} mm)",
                crate::brief::num(built_mm),
                crate::brief::num(now_mm)
            ));
        }
        if differs.is_empty() && built.calibration_sha256 != table {
            differs.push("an earlier calibration of this printer".to_owned());
        }
        (!differs.is_empty()).then(|| {
            format!(
                "Version {number} was built and checked for {}. Its fits and checks do not \
                 hold for what the settings say now: build it again before you print it.",
                differs.join(" and ")
            )
        })
    }

    /// What the version in `dir` was built for, if it says.
    pub(crate) fn read(dir: &Path) -> Option<Self> {
        let path = dir.join(Self::FILE);
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > MAX_INDEX_BYTES {
            return None;
        }
        serde_json::from_slice(&std::fs::read(&path).ok()?).ok()
    }
}

/// The outcome of a build that was meant to become a version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildReport {
    /// The new version; `None` when the model script failed (`result.status` is
    /// `model_error` and `result.error` says why).
    pub version: Option<Version>,
    /// The engine's validated result.
    pub result: EngineResult,
    /// The print verdict of the build's parts; `None` when the model script
    /// failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printability: Option<Printability>,
    /// The verdict as people read it ([`verdict_text::rows`]); empty without a verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdict_rows: Vec<VerdictRow>,
    /// What the core shows of the new version ([`summary_text::PrintRows`]): the verdict's
    /// rows, then the row that says it is not sliced yet; absent without a verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<summary_text::PrintRows>,
}

/// A stored version with its engine result and folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionDetail {
    pub version: Version,
    /// The engine result stored with the version (`result.json`).
    pub result: EngineResult,
    /// The print verdict worked out when the version was built (`printability.json`), under
    /// the settings of that moment; absent for a version built before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printability: Option<Printability>,
    /// The verdict as people read it, while it was made for the current settings; otherwise
    /// one row that says it was made for other settings. Empty without a verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdict_rows: Vec<VerdictRow>,
    /// What the core shows of the version (`Core::version_get`,
    /// [`summary_text::PrintRows`]): its print summary while a slice of it is current,
    /// otherwise its verdict's rows and the one row about the slice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<summary_text::PrintRows>,
    /// The guesses of the version a person's own report of a print proves
    /// ([`crate::outcomes::guesses_with`]), each with that report; every list of the version's
    /// guesses leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proven: Vec<crate::outcomes::ProvenGuess>,
    /// What reading the version's STEP and 3MF files back found (`readback-v2.json`): one row of
    /// the check table, kept apart from the checks of the build. `None` until it was done.
    #[serde(skip)]
    pub files: Option<crate::engine::CheckResult>,
    /// The version folder; artefact paths in `result.artifacts` are relative to it.
    pub dir: PathBuf,
}

/// One rendered view. As JSON, `png` is the image in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedView {
    pub name: String,
    #[serde(with = "png_base64")]
    pub png: Vec<u8>,
}

/// Image bytes as a base64 string, the form an interface can put in a data URL.
mod png_base64 {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// One file written by an export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedFile {
    pub format: ExportFormat,
    /// The part, for per-part formats (STL).
    pub part: Option<String>,
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

/// Model operations. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct Modeler {
    data: DataDir,
    store: Arc<Store>,
    jobs: JobRunner,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The installed slicer, for the verdict's dry run of a plan's settings.
    slicer: SlicerHandle,
    verdict: VerdictOptions,
    /// Where the latest status of the linked printer is read, once the core installed it.
    printer: PrinterHandle,
}

/// The latest status of the linked printer, as a [`Modeler`] reads it.
type PrinterSource = Arc<dyn Fn() -> Option<crate::printing::LanPrinterStatus> + Send + Sync>;

/// The source of a [`Modeler`]'s printer status, if any.
#[derive(Default)]
struct PrinterHandle(std::sync::RwLock<Option<PrinterSource>>);

impl std::fmt::Debug for PrinterHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrinterHandle")
    }
}

/// The dry run's request for a plan's settings under the person's settings.
fn settings_check(
    settings: &Settings,
    print_settings: hotend_settings::PrintSettings,
) -> crate::gateway::SettingsCheck {
    crate::gateway::SettingsCheck {
        printer_id: settings.printer_id.clone(),
        slicer_executables: settings.slicer_executables.clone(),
        print_settings,
    }
}

/// The installed slicer of a [`Modeler`], if any.
#[derive(Default)]
struct SlicerHandle(std::sync::RwLock<Option<Arc<dyn crate::gateway::SliceBackend>>>);

impl std::fmt::Debug for SlicerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SlicerHandle")
    }
}

/// Files to place in a job folder: the name inside the folder and the content.
type JobFiles = Vec<(&'static str, JobFile)>;
/// What a docs job answers: the library versions, the entries found, and the ids of the
/// device files it was given.
pub type DocsAnswer = (BTreeMap<String, Option<String>>, Vec<DocEntry>, Vec<String>);

impl Modeler {
    pub fn new(data: DataDir, store: Arc<Store>, jobs: JobRunner) -> Self {
        Self {
            data,
            store,
            jobs,
            locks: Mutex::new(HashMap::new()),
            slicer: SlicerHandle::default(),
            verdict: VerdictOptions::default(),
            printer: PrinterHandle::default(),
        }
    }

    /// Installs where the latest status of the linked printer is read, for the plans.
    pub fn set_printer_status_source(&self, source: PrinterSource) {
        *self.printer.0.write().unwrap_or_else(|p| p.into_inner()) = Some(source);
    }

    /// The latest status of the linked printer, when a source is installed and has one.
    pub(crate) fn printer_status(&self) -> Option<crate::printing::LanPrinterStatus> {
        let source = self
            .printer
            .0
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        source()
    }

    /// The same, with `verdict` for working out the print verdict of a build.
    pub fn with_verdict_options(mut self, verdict: VerdictOptions) -> Self {
        self.verdict = verdict;
        self
    }

    /// Installs the slicer the build's verdict holds a plan's settings against.
    pub fn set_slice_backend(&self, backend: Arc<dyn crate::gateway::SliceBackend>) {
        *self.slicer.0.write().unwrap_or_else(|p| p.into_inner()) = Some(backend);
    }

    fn slice_backend(&self) -> Option<Arc<dyn crate::gateway::SliceBackend>> {
        self.slicer
            .0
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// The data directory layout.
    pub fn data(&self) -> &DataDir {
        &self.data
    }

    /// The store.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The job runner.
    pub fn jobs(&self) -> &JobRunner {
        &self.jobs
    }

    /// The user's settings, or the defaults when none were saved.
    pub fn settings(&self) -> Result<Settings, StoreError> {
        let mut settings = match self.store.setting(SETTINGS_KEY)? {
            // Lenient: stored by an earlier run, perhaps of a newer build (crate::stored).
            Some(value) => {
                crate::settings::from_stored(value).map_err(|source| StoreError::Corrupt {
                    what: "the settings",
                    source,
                })?
            }
            None => Settings::default(),
        };
        settings.review.withdrawn =
            settings.review.automatic.is_none() && crate::review::withdrawn(&self.store)?;
        settings.review.about = crate::review_cycle::about(&settings);
        Ok(settings)
    }

    fn project_lock(&self, project_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        locks.entry(project_id.to_owned()).or_default().clone()
    }

    /// Printer, material, calibration and the checked device files for a build, plus the
    /// files to place in the job.
    fn context(&self) -> Result<(EngineContext, JobFiles), ModelingError> {
        let settings = self.settings()?;
        // Only a validated printer id (a slug) is used to build a path.
        let valid = settings.validate().is_ok();
        let nozzle_mm = crate::profiles::fitted_nozzle_diameter(&settings);
        let mut context = EngineContext {
            printer: crate::profiles::printer_profile(&settings.printer_id)
                .map(|profile| profile.engine_context(nozzle_mm)),
            material: Some(settings.material),
            calibration_path: None,
            devices_path: None,
        };
        let mut files = Vec::new();
        let calibration = self
            .data
            .root()
            .join("calibration")
            .join(format!("{}.json", settings.printer_id));
        if let Ok(metadata) = std::fs::symlink_metadata(&calibration)
            && metadata.is_file()
            && metadata.len() <= MAX_CALIBRATION_BYTES
            && valid
        {
            context.calibration_path = Some("calibration.json".to_owned());
            files.push(("calibration.json", JobFile::Copy(calibration)));
        }
        if let Some(bytes) = self.devices().job_bytes() {
            context.devices_path = Some(crate::devices::JOB_FILE.to_owned());
            files.push((crate::devices::JOB_FILE, JobFile::Bytes(bytes)));
        }
        Ok((context, files))
    }

    /// The device folder of the data directory, read and checked now
    /// (`crate::devices`): what a job gets, and what the doctor report says of it.
    pub fn devices(&self) -> crate::devices::DeviceFolder {
        crate::devices::DeviceFolder::of_data_dir(self.data.root())
    }

    /// The current version of chat `chat_id` of a project.
    pub fn current_version(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Version, ModelingError> {
        let number = self
            .store
            .chat(project_id, chat_id)?
            .current_version
            .ok_or(ModelingError::NoCurrentVersion)?;
        Ok(self.store.version(project_id, number)?)
    }

    /// Version `version` of a project, checked to exist, or with `None` the current version
    /// of its active chat.
    pub fn version_or_active(
        &self,
        project_id: &str,
        version: Option<u32>,
    ) -> Result<u32, ModelingError> {
        match version {
            Some(number) => Ok(self.store.version(project_id, number)?.number),
            None => {
                let active = self.store.active_chat(project_id)?;
                Ok(self.current_version(project_id, &active.id)?.number)
            }
        }
    }

    /// A version with its stored engine result. The sources of its brief (`USE`) are only the
    /// research notes the project has now, with the hosts of their pages
    /// ([`crate::purpose::resolve_sources`]).
    pub fn version_detail(
        &self,
        project_id: &str,
        number: u32,
    ) -> Result<VersionDetail, ModelingError> {
        let version = self.store.version(project_id, number)?;
        let dir = self.data.version_dir(project_id, number)?;
        let path = dir.join("result.json");
        let io = |source| ModelingError::Io {
            path: path.clone(),
            source,
        };
        let bytes = std::fs::read(&path).map_err(io)?;
        // Lenient: the version's own stored copy, perhaps from a newer build
        // (crate::stored); the engine's result in a job is read strictly (crate::jobs).
        let mut result: EngineResult = crate::stored::from_slice("a version's result.json", &bytes)
            .map_err(|e| io(std::io::Error::other(e)))?;
        crate::purpose::resolve_from_store(&mut result, &self.store, project_id);
        let printability = read_verdict(&dir);
        let (open, proven) = self.guesses_of(project_id, number, &result);
        let verdict_rows = match &printability {
            None => Vec::new(),
            Some(verdict) => {
                let current = self
                    .settings()
                    .ok()
                    .and_then(|settings| self.made_for(&settings).ok());
                let rows = if verdict.made_for.is_some() && verdict.made_for == current {
                    verdict_text::rows(verdict).unwrap_or_default()
                } else {
                    verdict_text::other_settings_rows().unwrap_or_default()
                };
                // The guesses a requirement rests on hold whatever the settings.
                verdict_text::with_guesses(rows, &open)
            }
        };
        Ok(VersionDetail {
            version,
            result,
            printability,
            verdict_rows,
            print_rows: None,
            proven,
            files: readback::displayed(&dir),
            dir,
        })
    }

    /// The guesses of version `number` of a project whose result is `result`, without those a
    /// person's own report of a print proves, and those apart ([`crate::outcomes::guesses_with`]):
    /// for the printer and material the version was built for, while the settings name the same
    /// ones, its calibration table and the nozzle the settings name. A version that does not
    /// say what it was built for, or was built for another printer or material than the
    /// settings name, has no proven guess.
    pub fn guesses_of(
        &self,
        project_id: &str,
        number: u32,
        result: &EngineResult,
    ) -> (
        Vec<crate::guesses::Guess>,
        Vec<crate::outcomes::ProvenGuess>,
    ) {
        let context = self.proof_context(project_id, number);
        let proofs = crate::outcomes::Proofs::load(&self.store, &self.data, project_id);
        crate::outcomes::guesses_with(result, &proofs, context.as_ref())
    }

    /// What people's own reports of prints say about the characteristics of version `number`
    /// ([`crate::outcomes::printed_with`]): a print of a version of the same shape (the same
    /// code and parameters) counts.
    pub fn printed_of(
        &self,
        project_id: &str,
        number: u32,
        result: &EngineResult,
    ) -> Vec<crate::outcomes::PrintedRow> {
        let context = self.proof_context(project_id, number);
        if context.is_none() || result.use_brief.is_none() {
            return Vec::new();
        }
        let proofs = crate::outcomes::Proofs::load(&self.store, &self.data, project_id);
        let shown = self.store.version(project_id, number).ok();
        let same_shape = |other: u32| {
            other == number
                || match (&shown, self.store.version(project_id, other).ok()) {
                    (Some(shown), Some(other)) => {
                        shown.code_sha256 == other.code_sha256 && shown.params == other.params
                    }
                    _ => false,
                }
        };
        crate::outcomes::printed_with(result, &proofs, context.as_ref(), &same_shape)
    }

    fn proof_context(
        &self,
        project_id: &str,
        number: u32,
    ) -> Option<crate::outcomes::ProofContext> {
        let built = BuiltFor::read(&self.data.version_dir(project_id, number).ok()?)?;
        let settings = self.settings().ok()?;
        // Proven only for the printer and material the settings name now, and only when the
        // version was built for them.
        let basis = PlanBasis::new(&settings, Value::Null, 0);
        if basis.printer_id != built.printer_id || basis.material_id != built.material_id {
            return None;
        }
        Some(crate::outcomes::ProofContext {
            printer_id: built.printer_id,
            material_id: built.material_id,
            nozzle_mm: basis.nozzle_diameter_mm,
            calibration_sha256: built.calibration_sha256,
        })
    }

    /// What a verdict made now would be made for: the one key a stored verdict is held to
    /// when it is made and when it is shown (the plan basis of the settings with their proven
    /// baseline, and [`Self::data_revisions`]).
    pub fn made_for(&self, settings: &Settings) -> Result<MadeFor, ModelingError> {
        let proven = self.proven_for(settings)?;
        Ok(MadeFor::of(
            &PlanBasis::new(settings, Value::Null, 0).with_proven(proven),
            self.data_revisions()?,
        ))
    }

    /// The revisions of every data file the plan and the dry run read: the plan's four
    /// (`print_rules`, `print_cards`, `intents`, `sentences`), the printer data
    /// (`printer_data`), and the dry run's as configured (`keymap`,
    /// [`VerdictOptions::data_revisions`]).
    fn data_revisions(&self) -> Result<BTreeMap<String, String>, ModelingError> {
        let fault = |error: &dyn std::fmt::Display| {
            ModelingError::Invalid(format!(
                "Hotend's data files could not be read ({error}); this is a fault of Hotend, \
                 not of the model"
            ))
        };
        let plan = hotend_settings::RuleBook::builtin()
            .map_err(|e| fault(&e))?
            .revisions();
        // The built-in printer data never change while Hotend runs: read once.
        static PRINTER_DATA: std::sync::OnceLock<Result<String, String>> =
            std::sync::OnceLock::new();
        let printer_data = PRINTER_DATA
            .get_or_init(|| {
                hotend_printer::Profiles::builtin()
                    .map(|printers| printers.revision().to_owned())
                    .map_err(|e| e.to_string())
            })
            .clone()
            .map_err(|e| fault(&e))?;
        let mut revisions = BTreeMap::from([
            ("print_rules".to_owned(), plan.print_rules),
            ("print_cards".to_owned(), plan.print_cards),
            ("intents".to_owned(), plan.intents),
            ("sentences".to_owned(), plan.sentences),
            ("printer_data".to_owned(), printer_data),
        ]);
        // The dry run's data (the keymap), as configured when the core was built: never the
        // installed backend's, so that installing or replacing one changes nothing here.
        revisions.extend(self.verdict.data_revisions.clone());
        Ok(revisions)
    }

    fn read_code(&self, version: &Version) -> Result<String, ModelingError> {
        let path = self
            .data
            .version_dir(&version.project_id, version.number)?
            .join("model.py");
        std::fs::read_to_string(&path).map_err(|source| ModelingError::Io { path, source })
    }

    /// Builds `code` and, if it built, stores the result as the next version of chat
    /// `chat_id`, whose current version is its parent.
    #[allow(clippy::too_many_arguments)]
    pub async fn build_version(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        code: &str,
        params: BTreeMap<String, f64>,
        origin: &str,
        note: &str,
    ) -> Result<BuildReport, ModelingError> {
        self.build_version_as(
            scope, project_id, chat_id, code, params, origin, note, false, None,
        )
        .await
    }

    /// `build_version` for a script the assistant wrote (`write_model_code`): its
    /// `USE` must be the use contract, with at least one characteristic and everything its
    /// kind's card asks for (the engine's `require_use`); otherwise it is a model error that
    /// says what to declare. A person's own script, a parameter change, a rebuild and a sweep
    /// are not held to it: a stored version never breaks on a card that changed.
    pub async fn build_version_by_assistant(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        code: &str,
        note: &str,
    ) -> Result<BuildReport, ModelingError> {
        self.write_in_turn(scope, project_id, chat_id, code, note, None)
            .await
    }

    pub(crate) async fn write_in_turn(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        code: &str,
        note: &str,
        turn: Option<&DesignTurn>,
    ) -> Result<BuildReport, ModelingError> {
        self.build_version_as(
            scope,
            project_id,
            chat_id,
            code,
            BTreeMap::new(),
            "write_model_code",
            note,
            true,
            turn.map(|design| turn::Edit {
                design,
                parameter: None,
            }),
        )
        .await
    }

    fn saved_parameters(
        &self,
        project_id: &str,
        parent: Option<u32>,
    ) -> Result<BTreeMap<String, crate::engine::SavedParameter>, ModelingError> {
        let mut saved_parameters = BTreeMap::new();
        if let Some(number) = parent {
            let previous = self.version_detail(project_id, number)?.result;
            for (name, spec) in previous.param_specs {
                if let Some(&value) = previous.params.get(&name)
                    && value != spec.default
                {
                    saved_parameters.insert(
                        name,
                        crate::engine::SavedParameter {
                            value,
                            default: spec.default,
                            unit: spec.unit,
                            provenance: spec.provenance,
                            source: spec.source,
                            label: spec.label,
                        },
                    );
                }
            }
        }
        Ok(saved_parameters)
    }

    // The caller holds the project lock across preparation, measurement and validation.
    pub(crate) fn validate_candidate(
        &self,
        project_id: &str,
        chat_id: &str,
        result: &EngineResult,
        design: &DesignTurn,
    ) -> Result<(), ModelingError> {
        let parent = self.store.chat(project_id, chat_id)?.current_version;
        self.protect_design(
            project_id,
            parent,
            result,
            turn::Edit {
                design,
                parameter: None,
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn build_version_as(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        code: &str,
        params: BTreeMap<String, f64>,
        origin: &str,
        note: &str,
        require_use: bool,
        edit: Option<turn::Edit<'_>>,
    ) -> Result<BuildReport, ModelingError> {
        if code.len() > MAX_CODE_BYTES {
            return Err(ModelingError::Invalid(format!(
                "the model script is larger than {MAX_CODE_BYTES} bytes"
            )));
        }
        let lock = self.project_lock(project_id);
        let _guard = lock.lock().await;
        let parent = self.store.chat(project_id, chat_id)?.current_version;
        let settings = self.settings()?;
        let built_for = BuiltFor::of(
            &settings,
            &self
                .data
                .root()
                .join("calibration")
                .join(format!("{}.json", settings.printer_id)),
        );
        let (context, mut files) = self.context()?;
        files.push(("model.py", JobFile::Bytes(code.as_bytes().to_vec())));
        // No picture: no caller of a build reads one. Pictures are rendered on request
        // from the stored geometry (`render_views`), for the assistant's look among
        // others; a version keeps no `views/` of its own.
        let outputs = Outputs::default();
        let requested_views = outputs.views.clone();
        // The worker parses the next script before applying compatible slider values.
        // The current chat's parent is chosen under the same lock as the build.
        let saved_parameters = self.saved_parameters(project_id, parent.filter(|_| require_use))?;
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".to_owned(),
            params,
            saved_parameters,
            context,
            outputs,
            checks: CheckOptions {
                require_use,
                min_wall: crate::profiles::wall_limit(&settings),
                ..CheckOptions::product()
            },
            orient: Some(BuildOrient {
                margin: PRINT_MARGIN_MM,
                copies: BTreeMap::new(),
                orientations: BTreeMap::new(),
            }),
            ..BuildRequest::default()
        });
        let mut job = self.jobs.run(scope, &request, files).await?;
        if job.result.status == EngineStatus::ModelError {
            return Ok(BuildReport {
                version: None,
                result: job.result.clone(),
                printability: None,
                verdict_rows: Vec::new(),
                print_rows: None,
            });
        }
        // Still under the project lock. Check both script and parameter writes before
        // creating a version, changing the active pointer, or computing a new print plan.
        if let Some(edit) = edit {
            self.protect_design(project_id, parent, &job.result, edit)?;
        }
        // The orient stage's fields feed the verdict and are not stored with the version:
        // its result is what it was before the print verdict.
        let orientations = std::mem::take(&mut job.result.orientations);
        let facts = job.result.facts.take();
        job.result.stage = None;
        // Boxed: its state (plans, the dry run's answers) stays off the stack of whatever
        // awaits a build.
        let printability =
            Box::pin(self.verdict_timed(scope, project_id, &settings, orientations, facts)).await;

        let staging = self
            .data
            .versions_dir(project_id)?
            .join(format!(".staging-{}", job.id));
        let code_owned = code.to_owned();
        let design_record = turn::record(&job.result, parent, scope.run_id.as_deref(), edit);
        let staged_dir = staging.clone();
        let kept_verdict = printability.clone();
        let staged = tokio::task::spawn_blocking(move || {
            let outcome = stage_version(
                &job,
                &staged_dir,
                &code_owned,
                &built_for,
                Some(&kept_verdict),
                &requested_views,
                &design_record,
            );
            if outcome.is_err() {
                let _ = std::fs::remove_dir_all(&staged_dir);
            }
            outcome
        })
        .await
        .map_err(|e| ModelingError::Io {
            path: staging.clone(),
            source: std::io::Error::other(e),
        })
        .and_then(|outcome| outcome);
        let staged = match staged {
            Ok(staged) => staged,
            Err(error) => {
                // The job itself was audited as finished; record that its files were refused.
                let _ = self.store.audit(NewAudit {
                    project_id: Some(project_id.to_owned()),
                    run_id: scope.run_id.clone(),
                    kind: "version",
                    name: origin.to_owned(),
                    args_sha256: Some(sha256_hex(code.as_bytes())),
                    outcome: error.code().to_owned(),
                    detail: json!({"error": crate::util::truncate(&error.to_string(), 2000)}),
                });
                return Err(error);
            }
        };

        let new = NewVersion {
            parent,
            origin: origin.to_owned(),
            note: note.to_owned(),
            status: if staged.status == EngineStatus::Ok {
                VersionStatus::Ok
            } else {
                VersionStatus::CheckError
            },
            code_sha256: sha256_hex(code.as_bytes()),
            params: staged.params.clone(),
        };
        let version = match self
            .store
            .create_version(&self.data, project_id, chat_id, &staging, new)
        {
            Ok(version) => version,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(error.into());
            }
        };
        if version.status == VersionStatus::Ok
            && let Some(edit) = edit
        {
            edit.design.remember(version.number);
        }
        let _ = self.store.audit(NewAudit {
            project_id: Some(project_id.to_owned()),
            run_id: scope.run_id.clone(),
            kind: "version",
            name: origin.to_owned(),
            args_sha256: Some(version.code_sha256.clone()),
            outcome: "ok".to_owned(),
            detail: json!({"version": version.number, "status": staged.status.as_str()}),
        });
        let verdict_rows = verdict_text::with_guesses(
            verdict_text::rows(&printability).unwrap_or_default(),
            &self.guesses_of(project_id, version.number, &staged).0,
        );
        // A new version is not sliced yet: the verdict's rows, then the row that says so.
        let print_rows = summary_text::PrintRows::compose(
            Vec::new(),
            &verdict_rows,
            summary_text::no_slice_row(),
        );
        Ok(BuildReport {
            version: Some(version),
            result: staged,
            verdict_rows,
            print_rows,
            printability: Some(printability),
        })
    }

    /// The print verdict of a build's orient stage, recorded in the timeline as the `plan`
    /// step `verdict`. A fault working it out gives `not_judged`: the build stands. With a
    /// slicer installed, a planned verdict's settings are held against the slicer's installed
    /// profiles in memory; when those were never read, the verdict says `not_checked` and
    /// the sandboxed profile reader reads them off the build's path (its own step,
    /// `settings_read`), for the next build.
    async fn verdict_timed(
        &self,
        scope: &JobScope,
        project_id: &str,
        settings: &Settings,
        orientations: Vec<crate::engine::Orientation>,
        facts: Option<Value>,
    ) -> Printability {
        let started = std::time::Instant::now();
        let judged = match facts {
            None => Ok(None),
            Some(facts) => self.proven_for(settings).and_then(|proven| {
                let pieces = orientations.iter().map(|o| o.copies as usize).sum();
                let basis = PlanBasis::new(settings, facts, pieces).with_proven(proven);
                judge(&basis, &orientations).map(|verdict| Some((basis, verdict)))
            }),
        };
        let ok = judged.is_ok();
        let printability = match judged {
            Ok(Some((basis, verdict))) => {
                let mut printability = self
                    .checked(scope, project_id, settings, &basis, verdict)
                    .await;
                // What it was made for, by the one function that gives it at show time too.
                if printability.status != VerdictStatus::NotJudged {
                    printability.made_for = self.made_for(settings).ok();
                }
                printability
            }
            Ok(None) | Err(_) => Printability::not_judged(),
        };
        self.store.timeline_record(
            crate::store::Step::new(
                project_id,
                crate::store::StepKind::Plan,
                "verdict",
                started.elapsed(),
            )
            .run(scope.run_id.as_deref())
            .ok(ok),
        );
        printability
    }

    /// A planned verdict held against the installed slicer's profiles: `checked` with every
    /// setting a real slice refuses, or `not_checked` (and the reading started for the next
    /// build). See [`Self::works_on`] for the plate that works.
    async fn checked(
        &self,
        scope: &JobScope,
        project_id: &str,
        settings: &Settings,
        basis: &PlanBasis,
        verdict: Verdict,
    ) -> Printability {
        use crate::gateway::SettingsAnswer;
        let Verdict {
            mut printability,
            computed,
        } = verdict;
        let backend = self.slice_backend();
        let planned = computed
            .and_then(|computed| computed.plan.settings)
            .filter(|_| printability.status == VerdictStatus::Planned);
        if let (Some(plan_settings), Some(backend)) = (planned, backend.as_ref()) {
            let asked = settings_check(settings, plan_settings);
            printability.slicer_check = match backend.check_settings(asked.clone()).await {
                Ok(SettingsAnswer::Checked { refused })
                    if crate::gateway::SettingRefusal::all_kept(&refused) =>
                {
                    SlicerCheck::Checked { refused }
                }
                Ok(SettingsAnswer::NotRead) => {
                    // The reading starts now and runs on whatever happens here; the verdict
                    // waits for it a short while and checks when it is in.
                    let mut reading = self.read_installed_later(
                        scope,
                        project_id,
                        Arc::clone(backend),
                        asked.clone(),
                    );
                    match tokio::time::timeout(self.verdict.settings_read_wait, &mut reading).await
                    {
                        Ok(Ok(true)) => match backend.check_settings(asked).await {
                            Ok(SettingsAnswer::Checked { refused })
                                if crate::gateway::SettingRefusal::all_kept(&refused) =>
                            {
                                SlicerCheck::Checked { refused }
                            }
                            _ => SlicerCheck::NotChecked,
                        },
                        // Not in yet (it carries on for the next build), or it failed.
                        _ => SlicerCheck::NotChecked,
                    }
                }
                _ => SlicerCheck::NotChecked,
            };
        }
        let refused = matches!(
            &printability.slicer_check,
            SlicerCheck::Checked { refused } if !refused.is_empty()
        );
        // A chosen plate that is blocked, or a plan a real slice refuses: name the plate
        // that works. Without a plate chosen nothing is blocked by the plate.
        if (printability.status == VerdictStatus::Blocked && !printability.assumed) || refused {
            printability.works_on = self
                .works_on(settings, basis, &printability, backend.as_deref())
                .await;
        }
        printability
    }

    /// The first other plate type, in the order tried, whose plan is not blocked and, when
    /// the slicer's profiles can be checked for it, has no refusal at all.
    async fn works_on(
        &self,
        settings: &Settings,
        basis: &PlanBasis,
        printability: &Printability,
        backend: Option<&dyn crate::gateway::SliceBackend>,
    ) -> Option<String> {
        use crate::gateway::SettingsAnswer;
        let plate = printability
            .plate_type
            .as_deref()
            .and_then(hotend_settings::model::PlateType::from_token);
        for (other, computed) in printability::other_plates(basis, plate).unwrap_or_default() {
            let Some(other_settings) = computed.plan.settings else {
                continue;
            };
            let passes = match backend {
                None => true,
                Some(backend) => match backend
                    .check_settings(settings_check(settings, other_settings))
                    .await
                {
                    Ok(SettingsAnswer::Checked { refused }) => refused.is_empty(),
                    // Not checkable: the plan alone decides.
                    Ok(SettingsAnswer::NotRead | SettingsAnswer::NotApplicable)
                    | Err(crate::gateway::SliceError::NotConfigured) => true,
                    Err(_) => false,
                },
            };
            if passes {
                return Some(other.as_str().to_owned());
            }
        }
        None
    }

    /// Starts the sandboxed profile reader for the installed values of `request` in a task of
    /// its own, recorded as the `plan` step `settings_read`; its handle answers whether a
    /// reading was made. Dropping the handle leaves the task running. A failure, or no answer
    /// within [`SETTINGS_READ_SECONDS`], leaves the values unread: later verdicts stay
    /// `not_checked` until a reading succeeds.
    fn read_installed_later(
        &self,
        scope: &JobScope,
        project_id: &str,
        backend: Arc<dyn crate::gateway::SliceBackend>,
        request: crate::gateway::SettingsCheck,
    ) -> tokio::task::JoinHandle<bool> {
        let store = Arc::clone(&self.store);
        let project_id = project_id.to_owned();
        let run_id = scope.run_id.clone();
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let read = tokio::time::timeout(
                std::time::Duration::from_secs(SETTINGS_READ_SECONDS),
                backend.read_installed(request),
            )
            .await;
            store.timeline_record(
                crate::store::Step::new(
                    &project_id,
                    crate::store::StepKind::Plan,
                    "settings_read",
                    started.elapsed(),
                )
                .run(run_id.as_deref())
                .ok(matches!(read, Ok(Ok(_)))),
            );
            matches!(read, Ok(Ok(_)))
        })
    }

    /// Rebuilds the current version of chat `chat_id` with one parameter changed, as the
    /// chat's new version.
    pub async fn set_parameter(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        name: &str,
        value: f64,
    ) -> Result<BuildReport, ModelingError> {
        self.set_parameter_in_turn(scope, project_id, chat_id, name, value, None)
            .await
    }

    pub(crate) async fn set_parameter_in_turn(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        name: &str,
        value: f64,
        turn: Option<&DesignTurn>,
    ) -> Result<BuildReport, ModelingError> {
        if !is_model_name(name) || !value.is_finite() {
            return Err(ModelingError::Invalid(
                "a parameter needs a valid name and a finite number".to_owned(),
            ));
        }
        let current = self.current_version(project_id, chat_id)?;
        let code = self.read_code(&current)?;
        let mut params = current.params.clone();
        params.insert(name.to_owned(), value);
        self.build_version_as(
            scope,
            project_id,
            chat_id,
            &code,
            params,
            "set_parameter",
            &format!("{name} = {value}"),
            false,
            turn.map(|design| turn::Edit {
                design,
                parameter: Some(name),
            }),
        )
        .await
    }

    /// Runs the checks on the current version of chat `chat_id` without creating a version.
    pub async fn run_checks(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        only: Option<Vec<String>>,
        sample_ranges: bool,
    ) -> Result<EngineResult, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        let code = self.read_code(&current)?;
        let min_wall = crate::profiles::wall_limit(&self.settings()?);
        let (context, mut files) = self.context()?;
        files.push(("model.py", JobFile::Bytes(code.into_bytes())));
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".to_owned(),
            params: current.params,
            saved_parameters: BTreeMap::new(),
            context,
            outputs: Outputs::none(),
            checks: CheckOptions {
                only,
                sample_ranges,
                min_wall,
                ..CheckOptions::product()
            },
            limits: EngineLimits::default(),
            orient: None,
        });
        Ok(self.jobs.run(scope, &request, files).await?.result.clone())
    }

    /// Builds the current version at a few parameter settings, one after the other, without
    /// creating a version or storing anything (the engine's `sweep` op: the range sampler in
    /// the model process). Each setting overrides some of the version's parameters. The
    /// report is advice for the agent; nothing in it becomes a check outcome of a version.
    pub async fn sweep(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        settings: Vec<BTreeMap<String, f64>>,
    ) -> Result<EngineResult, ModelingError> {
        if settings.is_empty() || settings.len() > crate::engine::MAX_SWEEP_SETTINGS {
            return Err(ModelingError::Invalid(format!(
                "a sweep builds 1 to {} settings",
                crate::engine::MAX_SWEEP_SETTINGS
            )));
        }
        let current = self.current_version(project_id, chat_id)?;
        let code = self.read_code(&current)?;
        let min_wall = crate::profiles::wall_limit(&self.settings()?);
        let (context, mut files) = self.context()?;
        files.push(("model.py", JobFile::Bytes(code.into_bytes())));
        let limits = EngineLimits {
            wall_seconds: SWEEP_WALL_SECONDS,
            ..EngineLimits::default()
        };
        let request = EngineRequest::Sweep(crate::engine::SweepRequest {
            model_path: "model.py".to_owned(),
            params: current.params,
            settings,
            context,
            min_wall,
            budget_seconds: SWEEP_BUDGET_SECONDS,
            limits,
        });
        Ok(self.jobs.run(scope, &request, files).await?.result.clone())
    }

    /// The geometry files of a version that the measure, export and views ops load.
    fn geometry_files(
        &self,
        project_id: &str,
        number: u32,
    ) -> Result<Vec<(&'static str, JobFile)>, ModelingError> {
        let dir = self.data.version_dir(project_id, number)?;
        Ok(["model.brep", "model.parts.json"]
            .into_iter()
            .map(|name| (name, JobFile::Copy(dir.join(name))))
            .collect())
    }

    /// Whether two versions hold the same geometry: the same stored bodies, byte for byte,
    /// under the same part names. What cannot be read counts as another shape.
    pub(crate) fn same_shape(&self, project_id: &str, one: u32, other: u32) -> bool {
        let read = |number: u32, name: &str| {
            let dir = self.data.version_dir(project_id, number).ok()?;
            std::fs::read(dir.join(name)).ok()
        };
        ["model.brep", "model.parts.json"].iter().all(
            |name| matches!((read(one, name), read(other, name)), (Some(a), Some(b)) if a == b),
        )
    }

    /// Renders views of the current version of chat `chat_id`, optionally cut open by a
    /// section plane.
    pub async fn render_views(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        views: Vec<String>,
        section: Option<Section>,
        size: [u32; 2],
    ) -> Result<Vec<RenderedView>, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        self.render_version_views(scope, project_id, current.number, views, section, size)
            .await
    }

    /// Renders views of version `number`, optionally cut open by a section plane.
    pub async fn render_version_views(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        views: Vec<String>,
        section: Option<Section>,
        size: [u32; 2],
    ) -> Result<Vec<RenderedView>, ModelingError> {
        if views.is_empty()
            || views.len() > VIEW_NAMES.len()
            || views.iter().any(|v| !VIEW_NAMES.contains(&v.as_str()))
        {
            return Err(ModelingError::Invalid(format!(
                "views must be one or more of: {}",
                VIEW_NAMES.join(", ")
            )));
        }
        let request = EngineRequest::Views(ViewsRequest {
            views: views.clone(),
            size,
            section,
            limits: EngineLimits::default(),
        });
        let files = self.geometry_files(project_id, number)?;
        let job = self.jobs.run(scope, &request, files).await?;
        tokio::task::spawn_blocking(move || {
            let mut rendered = Vec::new();
            for name in views {
                if rendered.iter().any(|r: &RenderedView| r.name == name) {
                    continue;
                }
                let expected = format!("views/{name}.png");
                if job.result.artifacts.views.get(&name) != Some(&expected) {
                    return Err(JobError::MalformedResult {
                        reason: format!("view `{name}` was not reported at {expected}"),
                    });
                }
                let png = job.read_artifact(&expected, MAX_PNG_BYTES)?;
                if !png.starts_with(PNG_MAGIC) {
                    return Err(JobError::MalformedResult {
                        reason: format!("{expected} is not a PNG image"),
                    });
                }
                rendered.push(RenderedView { name, png });
            }
            Ok(rendered)
        })
        .await
        .map_err(|e| ModelingError::Invalid(format!("the view import was interrupted: {e}")))?
        .map_err(ModelingError::Job)
    }

    /// Exact measurements on the current version of chat `chat_id`. Returns one result
    /// object per query.
    pub async fn measure(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        queries: Vec<Value>,
    ) -> Result<Vec<Value>, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        let request = EngineRequest::Measure(MeasureRequest {
            queries,
            limits: EngineLimits::default(),
        });
        let files = self.geometry_files(project_id, current.number)?;
        Ok(self
            .jobs
            .run(scope, &request, files)
            .await?
            .result
            .results
            .clone())
    }

    /// Searches the documentation of the CAD libraries installed in the engine runtime.
    /// Returns the library versions and the best excerpts.
    pub async fn docs(
        &self,
        scope: &JobScope,
        query: &str,
        limit: u32,
    ) -> Result<(BTreeMap<String, Option<String>>, Vec<DocEntry>), ModelingError> {
        let (versions, docs, _) = self.docs_with_devices(scope, query, limit).await?;
        Ok((versions, docs))
    }

    /// [`Modeler::docs`], with the ids of the device files the job was given: the catalogue
    /// of components lists them among the shipped ones, and only the core knows which are
    /// which.
    pub async fn docs_with_devices(
        &self,
        scope: &JobScope,
        query: &str,
        limit: u32,
    ) -> Result<DocsAnswer, ModelingError> {
        let devices = self.devices();
        let bytes = devices.job_bytes();
        let request = EngineRequest::Docs(DocsRequest {
            query: query.to_owned(),
            limit: limit.clamp(1, 20),
            limits: EngineLimits::default(),
            devices_path: bytes.as_ref().map(|_| crate::devices::JOB_FILE.to_owned()),
        });
        let files = bytes
            .map(|bytes| vec![(crate::devices::JOB_FILE, JobFile::Bytes(bytes))])
            .unwrap_or_default();
        let job = self.jobs.run(scope, &request, files).await?;
        Ok((
            job.result.versions.clone(),
            job.result.docs.clone(),
            devices.used(),
        ))
    }

    /// Exports a version (the active chat's current one when `version` is `None`) into
    /// `destination`, an existing folder the user chose. Existing files of the same name are
    /// replaced.
    pub async fn export(
        &self,
        scope: &JobScope,
        project_id: &str,
        version: Option<u32>,
        formats: Vec<ExportFormat>,
        parts: Option<Vec<String>>,
        destination: &Path,
    ) -> Result<Vec<ExportedFile>, ModelingError> {
        if formats.is_empty() {
            return Err(ModelingError::Invalid(
                "name at least one export format".to_owned(),
            ));
        }
        if parts
            .as_ref()
            .is_some_and(|p| p.iter().any(|name| !is_model_name(name)))
        {
            return Err(ModelingError::Invalid(
                "a part name is not valid".to_owned(),
            ));
        }
        if !destination.is_dir() {
            return Err(ModelingError::Invalid(format!(
                "the export folder {} does not exist",
                destination.display()
            )));
        }
        let number = self.version_or_active(project_id, version)?;
        let request = EngineRequest::Export(ExportRequest {
            formats: formats.clone(),
            parts: parts.clone(),
            limits: EngineLimits::default(),
        });
        let files = self.geometry_files(project_id, number)?;
        let job = self.jobs.run(scope, &request, files).await?;
        let destination = destination.to_path_buf();
        tokio::task::spawn_blocking(move || {
            export_files(&job, &destination, &formats, parts.as_deref())
        })
        .await
        .map_err(|e| ModelingError::Invalid(format!("the export was interrupted: {e}")))?
        .map_err(ModelingError::Job)
    }
}

/// Requires that the child reported `expected` for an artefact the core stores under a
/// fixed name.
fn expect_path(
    reported: Option<&String>,
    expected: &str,
    required: bool,
) -> Result<bool, JobError> {
    match reported {
        Some(path) if path == expected => Ok(true),
        Some(_) => Err(JobError::MalformedResult {
            reason: format!("an artefact was not reported at its fixed path `{expected}`"),
        }),
        None if required => Err(JobError::MalformedResult {
            reason: format!("the build did not report `{expected}`"),
        }),
        None => Ok(false),
    }
}

/// The file of a version that keeps the print verdict of its build.
const VERDICT_FILE: &str = "printability.json";
/// The largest verdict file that is read back.
const MAX_VERDICT_BYTES: u64 = 256 * 1024;

/// The print verdict kept with a version, when it is a plain file of a sane size that parses
/// and stays within what a build writes ([`Printability::within_bounds`]); otherwise none.
fn read_verdict(dir: &Path) -> Option<Printability> {
    let path = dir.join(VERDICT_FILE);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_VERDICT_BYTES {
        return None;
    }
    let verdict: Printability = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    verdict.within_bounds().then_some(verdict)
}

/// Copies a finished build into a staging folder laid out as a version folder and returns
/// the result as it is stored (artefacts limited to what was copied). The print verdict, when
/// there is one, is kept beside it.
///
/// The reported views must equal the requested views (`requested_views`, the build's
/// `outputs.views`): a sandboxed job never puts a file nobody asked for into a version.
/// No view is copied: a version keeps none, and pictures are rendered on request.
fn stage_version(
    job: &FinishedJob,
    staging: &Path,
    code: &str,
    built_for: &BuiltFor,
    printability: Option<&Printability>,
    requested_views: &[String],
    design_record: &Value,
) -> Result<EngineResult, ModelingError> {
    let reported_views: BTreeSet<&str> = job
        .result
        .artifacts
        .views
        .keys()
        .map(String::as_str)
        .collect();
    let requested: BTreeSet<&str> = requested_views.iter().map(String::as_str).collect();
    if reported_views != requested {
        return Err(JobError::MalformedResult {
            reason: format!(
                "the build reported the views {reported_views:?}, not the views it was asked \
                 for {requested:?}"
            ),
        }
        .into());
    }
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ModelingError::Io { path, source }
    };
    std::fs::create_dir_all(staging).map_err(io(staging))?;
    let reported = &job.result.artifacts;
    let mut stored = Artifacts::default();

    for (path, slot, max, required) in [
        ("model.step", &reported.step, MAX_GEOMETRY_BYTES, true),
        ("model.brep", &reported.brep, MAX_GEOMETRY_BYTES, true),
        (
            "model.parts.json",
            &reported.parts_index,
            MAX_INDEX_BYTES,
            true,
        ),
        ("mesh.json", &reported.mesh, MAX_GEOMETRY_BYTES, false),
        // The regions the script declared to print alone first, when one passed its checks.
        (
            TEST_PIECES_BREP,
            &reported.test_pieces,
            MAX_GEOMETRY_BYTES,
            false,
        ),
        (
            TEST_PIECES_INDEX,
            &reported.test_pieces_index,
            MAX_INDEX_BYTES,
            false,
        ),
    ] {
        if expect_path(slot.as_ref(), path, required)? {
            job.copy_artifact(path, &staging.join(path), max)?;
        }
    }
    // Both test piece files or neither.
    if reported.test_pieces.is_some() != reported.test_pieces_index.is_some() {
        return Err(JobError::MalformedResult {
            reason: "the build reported one of the two test piece files".to_owned(),
        }
        .into());
    }
    stored.step = reported.step.clone();
    stored.brep = reported.brep.clone();
    stored.parts_index = reported.parts_index.clone();
    stored.mesh = reported.mesh.clone();
    stored.test_pieces = reported.test_pieces.clone();
    stored.test_pieces_index = reported.test_pieces_index.clone();

    let mut result = job.result.clone();
    result.artifacts = stored;
    let write = |name: &str, bytes: Vec<u8>| {
        let path = staging.join(name);
        std::fs::write(&path, bytes).map_err(io(&path))
    };
    // A value that cannot be written is an error, never an empty file.
    let json_error = |error: serde_json::Error| io(staging)(std::io::Error::other(error));
    let to_json = |value: Value| serde_json::to_vec_pretty(&value).map_err(json_error);
    write("model.py", code.as_bytes().to_vec())?;
    write("params.json", to_json(json!(result.params))?)?;
    // Compact: for a design around a device indenting adds about 40 % (97 kB for 70 kB), and
    // the bounds of `EngineResult` count compact text. Readers parse it, old files included.
    let compact = serde_json::to_vec(&result).map_err(json_error)?;
    write("result.json", compact)?;
    write("design.json", to_json(design_record.clone())?)?;
    write(BuiltFor::FILE, to_json(json!(built_for))?)?;
    if let Some(printability) = printability {
        let value = serde_json::to_value(printability).map_err(json_error)?;
        write(VERDICT_FILE, to_json(value)?)?;
    }
    seal(staging);
    Ok(result)
}

/// Marks every file of a version folder read-only. Best effort: immutability is enforced by
/// the store offering no way to change a version, this only guards against accidents.
fn seal(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            seal(&path);
        } else {
            let mut permissions = metadata.permissions();
            permissions.set_readonly(true);
            let _ = std::fs::set_permissions(&path, permissions);
        }
    }
}

fn export_files(
    job: &FinishedJob,
    destination: &Path,
    formats: &[ExportFormat],
    selected: Option<&[String]>,
) -> Result<Vec<ExportedFile>, JobError> {
    let artifacts = &job.result.artifacts;
    export::validate(&job.result, formats, selected)?;
    let mut wanted: Vec<(ExportFormat, Option<String>, String, String)> = Vec::new();
    if expect_path(artifacts.step.as_ref(), "export/model.step", false)? {
        wanted.push((
            ExportFormat::Step,
            None,
            "export/model.step".into(),
            "model.step".into(),
        ));
    }
    if expect_path(artifacts.threemf.as_ref(), "export/model.3mf", false)? {
        wanted.push((
            ExportFormat::ThreeMf,
            None,
            "export/model.3mf".into(),
            "model.3mf".into(),
        ));
    }
    for (part, path) in &artifacts.stl {
        let expected = format!("export/{part}.stl");
        expect_path(Some(path), &expected, true)?;
        wanted.push((
            ExportFormat::Stl,
            Some(part.clone()),
            expected,
            format!("{part}.stl"),
        ));
    }
    // The worker is gone. Check every copied file against its readback before
    // replacing anything in the folder, even when exporting several formats.
    let staging = tempfile::Builder::new()
        .prefix(".hotend-export-")
        .tempdir_in(destination)
        .map_err(|source| JobError::Io {
            path: destination.to_owned(),
            source,
        })?;
    let mut written = Vec::new();
    for (index, (format, part, source, name)) in wanted.into_iter().enumerate() {
        let staged = staging.path().join(index.to_string());
        let (bytes, sha256) = job.copy_artifact(&source, &staged, MAX_GEOMETRY_BYTES)?;
        export::verify_copy(&job.result, format, bytes, &sha256)?;
        written.push(ExportedFile {
            format,
            part,
            path: destination.join(name),
            bytes,
            sha256,
        });
    }
    export::install(staging, &written)?;
    Ok(written)
}

#[cfg(test)]
pub(crate) mod use_source_tests {
    #![allow(clippy::unwrap_used)]

    /// A version whose brief rests on the notes r1 and r9, in a project with no note.
    pub(crate) fn result() -> serde_json::Value {
        serde_json::json!({
            "protocol": 0, "op": "build", "status": "ok", "error": null,
            "use_brief": {"kind": "case", "purpose": "a case", "purpose_cut": false,
                          "holds": null, "needs": [], "family": null, "material": null,
                          "families": [], "sources": ["r1", "r9"]}
        })
    }

    /// The version as the window reads it: its sources are the project's notes, and when the
    /// notes cannot be read they stay as declared, with no host, never all dropped.
    #[test]
    fn a_version_keeps_its_sources_when_the_notes_cannot_be_read() {
        let (_tmp, modeler, project) = crate::testutil::offline_version(&result());
        let read = modeler.version_detail(&project, 1).unwrap();
        assert!(read.result.use_brief.unwrap().sources.is_empty());
        modeler.store().break_research_notes();
        let brief = modeler
            .version_detail(&project, 1)
            .unwrap()
            .result
            .use_brief
            .unwrap();
        assert_eq!(brief.sources, ["r1", "r9"]);
        assert!(brief.hosts.is_empty());
    }
}

#[cfg(test)]
mod built_for_tests {
    #![allow(clippy::unwrap_used)]
    use super::BuiltFor;

    #[test]
    fn a_job_record_without_a_family_compares_the_material_id_only() {
        let dir = tempfile::tempdir().unwrap();
        let built = BuiltFor {
            printer_id: "bambu-x2d".into(),
            material_id: "petg-basic".into(),
            material_family: Some("PLA".into()),
            calibration_sha256: None,
            nozzle_mm: None,
        };
        std::fs::write(
            dir.path().join("built_for.json"),
            serde_json::to_vec(&built).unwrap(),
        )
        .unwrap();
        let calibration = dir.path().join("none.json");
        let warning = |family: Option<&str>| {
            BuiltFor::print_warning(
                dir.path(),
                1,
                "bambu-x2d",
                "petg-basic",
                family,
                Some(0.4),
                &calibration,
            )
        };
        assert!(warning(Some("PETG")).unwrap().contains("as PLA (now PETG)"));
        // A record written before the family was recorded (none, or an empty one).
        assert_eq!(warning(None), None);
        assert_eq!(warning(Some("")), None);
        // A record without a nozzle size was built for 0.4 mm (see the next test).
        assert_eq!(warning(Some("PLA")), None);
    }

    #[test]
    fn a_record_without_a_nozzle_size_was_built_for_0_4_mm() {
        let dir = tempfile::tempdir().unwrap();
        let built = BuiltFor {
            printer_id: "bambu-x2d".into(),
            material_id: "pla-basic".into(),
            material_family: Some("PLA".into()),
            calibration_sha256: None,
            nozzle_mm: None,
        };
        std::fs::write(
            dir.path().join("built_for.json"),
            serde_json::to_vec(&built).unwrap(),
        )
        .unwrap();
        let calibration = dir.path().join("none.json");
        let warning = |nozzle: Option<f64>| {
            BuiltFor::print_warning(
                dir.path(),
                2,
                "bambu-x2d",
                "pla-basic",
                Some("PLA"),
                nozzle,
                &calibration,
            )
        };
        assert_eq!(
            warning(Some(0.6)).unwrap(),
            "Version 2 was built and checked for a 0.4 mm nozzle (now 0.6 mm). Its fits and \
             checks do not hold for what the settings say now: build it again before you print it."
        );
        assert_eq!(warning(Some(0.4)), None);
        assert_eq!(warning(None), None);
        // A version with no record at all stays silent.
        let bare = tempfile::tempdir().unwrap();
        assert_eq!(
            BuiltFor::print_warning(
                bare.path(),
                2,
                "bambu-x2d",
                "pla-basic",
                Some("PLA"),
                Some(0.6),
                &calibration,
            ),
            None
        );
    }

    #[test]
    fn a_version_built_for_another_nozzle_says_so_in_one_line() {
        let dir = tempfile::tempdir().unwrap();
        let built = BuiltFor {
            printer_id: "bambu-x2d".into(),
            material_id: "pla-basic".into(),
            material_family: Some("PLA".into()),
            calibration_sha256: None,
            nozzle_mm: Some(0.4),
        };
        std::fs::write(
            dir.path().join("built_for.json"),
            serde_json::to_vec(&built).unwrap(),
        )
        .unwrap();
        let calibration = dir.path().join("none.json");
        let warning = |nozzle: Option<f64>| {
            BuiltFor::print_warning(
                dir.path(),
                3,
                "bambu-x2d",
                "pla-basic",
                Some("PLA"),
                nozzle,
                &calibration,
            )
        };
        assert_eq!(
            warning(Some(0.6)).unwrap(),
            "Version 3 was built and checked for a 0.4 mm nozzle (now 0.6 mm). Its fits and \
             checks do not hold for what the settings say now: build it again before you print it."
        );
        assert_eq!(warning(Some(0.4)), None);
        assert_eq!(warning(None), None);
        // The sizes are written as the brief writes numbers.
        assert!(
            warning(Some(0.600_000_000_1))
                .unwrap()
                .contains("a 0.4 mm nozzle (now 0.6 mm)")
        );
    }
}
