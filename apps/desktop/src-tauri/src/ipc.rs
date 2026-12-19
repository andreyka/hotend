//! The window's commands: one table, from which the Tauri commands, the TypeScript binding
//! and the development bridge's dispatcher are all generated.
//!
//! Guarantee: a command exists for the window if and only if it is a row of the table
//! below (plus `events_subscribe`, the event stream). Each row calls the method of the same
//! name on [`Shell`]; the Tauri command and the bridge's `dispatch` arm are the same row, so
//! the two transports expose the same commands with the same argument names. Command names
//! are those of PROTOCOL.md section 8; argument names are camelCase on the wire (Tauri's
//! convention: `project_id` is sent as `projectId`), which the generated binding hides.
//!
//! The capability file grants these commands, one permission each, to the main window and
//! nothing else; `tests/window.rs` keeps the three lists (this table,
//! `build/command_names.rs`, `capabilities/main.json`) equal.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use hotend_core::engine::Section;
use hotend_core::{
    ApiError, AuditEntry, BaselineKept, BuildReport, Calibration, CalibrationUpdate, CardRef, Chat,
    DeliveryChoice, DoctorReport, EditableProject, EngineResult, ExportFormat, ExportedFile,
    GaugeExport, GaugeReading, HandOffStatus, LanPrinterStatus, PersonPicture, Preparation,
    PrepareOptions, PrintJob, PrintOutcomeInput, PrintReview, PrinterInfo, Project,
    ProjectDestination, ProjectDetail, ProjectReview, ProviderKind, Question, RenderedView,
    ResearchCaps, ResearchStatus, SearchService, SearchSource, SearchSourceOption, Settings,
    SliceOutcome, SlicerInstallation, Snapshot, SnapshotExport, Version, VersionDetail,
};
use serde_json::Value;
use tauri::ipc::Channel;

use crate::confirm::{
    AttachmentConsentAnswer, CertificateConfirmation, PrintConfirmation, ProjectConfirmation,
    ResearchCapsAnswer, ResearchConsentAnswer, ReviewConsentAnswer,
};
use crate::events::ShellEvent;
use crate::shell::{LanSetup, MessageStarted, Shell};
use crate::wire::{self as w, IntoPlain, LinkId, Wire};
use hotend_core::review::DesignReview;
use hotend_core::{Attachment, Chosen, ReportPicture};

/// A failed command as the window receives it.
pub type Failure = Wire<ApiError, w::ApiError>;

/// Why the bridge's dispatcher did not run a command.
#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error("`{0}` is not a command of the window")]
    UnknownCommand(String),
    #[error("the arguments of `{command}` are not valid: {reason}")]
    BadArguments { command: String, reason: String },
    /// The command ran and failed.
    #[error("{}", .0.message())]
    Failed(ApiError),
}

macro_rules! shell_commands {
    ($(
        $(#[$meta:meta])*
        fn $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) -> $ret:ty;
    )*) => {
        $(
            $(#[$meta])*
            #[tauri::command]
            #[specta::specta]
            pub async fn $name(
                shell: tauri::State<'_, Arc<Shell>>,
                $($arg: $ty),*
            ) -> Result<$ret, Failure> {
                shell
                    .$name($($arg.into_plain()),*)
                    .await
                    .map(<$ret>::from)
                    .map_err(Failure::from)
            }
        )*

        /// The names of the commands in the table, in its order.
        pub const SHELL_COMMANDS: &[&str] = &[$(stringify!($name)),*];

        /// The commands for the Tauri invoke handler and the binding generator.
        pub fn collect<R: tauri::Runtime>() -> tauri_specta::Commands<R> {
            tauri_specta::collect_commands![$($name,)* events_subscribe]
        }

        /// Runs a command of the table by name with JSON arguments: what the Tauri invoke
        /// handler does for the window, for the development bridge and the tests.
        pub async fn dispatch(
            shell: &Shell,
            command: &str,
            args: Value,
        ) -> Result<Value, DispatchError> {
            // Arguments are named, as Tauri sends them: an object, never a list. A command
            // without arguments may be called without one.
            let args = match args {
                Value::Null => Value::Object(Default::default()),
                Value::Object(_) => args,
                _ => {
                    return Err(DispatchError::BadArguments {
                        command: command.chars().take(64).collect(),
                        reason: "the arguments must be an object of named values".to_owned(),
                    });
                }
            };
            match command {
                $(stringify!($name) => {
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields, rename_all = "camelCase")]
                    struct Args {
                        $($arg: $ty,)*
                    }
                    let Args { $($arg,)* } = serde_json::from_value(args).map_err(|error| {
                        DispatchError::BadArguments {
                            command: command.to_owned(),
                            reason: error.to_string(),
                        }
                    })?;
                    let answer: $ret = shell
                        .$name($($arg.into_plain()),*)
                        .await
                        .map(<$ret>::from)
                        .map_err(DispatchError::Failed)?;
                    serde_json::to_value(answer).map_err(|error| {
                        DispatchError::Failed(ApiError::Internal {
                            message: format!("the answer of `{command}` could not be written: {error}"),
                            next_step: "Try again.".to_owned(),
                        })
                    })
                })*
                other => Err(DispatchError::UnknownCommand(other.chars().take(64).collect())),
            }
        }
    };
}

shell_commands! {
    // ---- projects and versions ----
    /// Every project, most recently changed first.
    fn projects_list() -> Wire<Vec<Project>, Vec<w::Project>>;
    /// A new, empty project.
    fn project_create(name: String) -> Wire<Project, w::Project>;
    /// Choose a STEP model in a native picker and create a project. Null on cancel.
    fn project_import_step() -> Wire<Option<Project>, Option<w::Project>>;
    /// Split an oversized solid from a saved version into a separate project for print review.
    fn project_split_for_print(project_id: String, version: u32) -> Wire<Project, w::Project>;
    /// A project with its versions, its chats, and the conversation and line of one chat.
    /// Changes nothing.
    fn project_get(project_id: String, chat_id: String) -> Wire<ProjectDetail, w::ProjectDetail>;

    // ---- chats ----
    /// A new chat from a version of the project, with an empty conversation and an
    /// optional name.
    fn chat_create(project_id: String, from_version: u32, name: Option<String>) -> Wire<Chat, w::Chat>;
    /// Renames a chat.
    fn chat_rename(project_id: String, chat_id: String, name: String) -> Wire<Chat, w::Chat>;
    /// Archives a chat (`archived`), which makes it read only and hidden, or brings it back.
    fn chat_archive(project_id: String, chat_id: String, archived: bool) -> Wire<Chat, w::Chat>;
    /// Adds a picture to a chat's next message: without `source` the one picked in the
    /// system's own picker, with `source` a picture kept with a report, after Hotend's own
    /// dialog, outside the page. `null` when cancelled. Nothing is sent until a message is.
    fn chat_attachment_add(project_id: String, chat_id: String, source: Wire<Option<ReportPicture>, Option<w::ReportPicture>>) -> Wire<Option<Vec<Attachment>>, Option<Vec<w::Attachment>>>;
    /// A chat's attachments, oldest first, with their previews.
    fn chat_attachment_list(project_id: String, chat_id: String) -> Wire<Vec<Attachment>, Vec<w::Attachment>>;
    /// Takes a picture off the chat's next message; one already sent stays with the chat.
    fn chat_attachment_remove(project_id: String, chat_id: String, sha256: String) -> Wire<Vec<Attachment>, Vec<w::Attachment>>;
    /// The versions of a project, oldest first.
    fn versions_list(project_id: String) -> Wire<Vec<Version>, Vec<w::Version>>;
    /// A version with the engine's result: parameters, parts, checks.
    fn version_get(project_id: String, number: u32) -> Wire<VersionDetail, w::VersionDetail>;
    /// The text of a version's `mesh.json`, which three-cad-viewer loads unchanged.
    fn version_mesh(project_id: String, number: u32) -> String;
    /// Makes an earlier version on the chat's line the chat's current one again. Nothing is
    /// changed or removed; a version off the line is refused (`not_on_line`).
    fn version_revert(project_id: String, chat_id: String, number: u32) -> Wire<Version, w::Version>;
    /// What the contract of a version still asks the maker.
    fn questions_list(project_id: String, version: u32) -> Wire<Vec<Question>, Vec<w::Question>>;
    /// Exact measurements on the chat's current version, one answer per query.
    fn measure_run(project_id: String, chat_id: String, queries: Vec<Value>) -> Vec<Value>;
    /// Builds a model script and stores it as the chat's next version if it built.
    fn model_build(project_id: String, chat_id: String, code: String, params: Wire<BTreeMap<String, f64>, BTreeMap<String, w::Num>>, note: String) -> Wire<BuildReport, w::BuildReport>;
    /// Rebuild the specified current version for the latest settings, keeping its sizes.
    fn version_rebuild(project_id: String, chat_id: String, version: u32) -> Wire<BuildReport, w::BuildReport>;
    /// Rebuilds the chat's current version with one size changed. A refused value is a
    /// report without a version.
    fn parameter_set(project_id: String, chat_id: String, name: String, value: Wire<f64, w::Num>) -> Wire<BuildReport, w::BuildReport>;
    /// Runs the checks (all, or the named ones) on the chat's current version.
    fn checks_run(project_id: String, chat_id: String, checks: Option<Vec<String>>, sample_ranges: bool) -> Wire<EngineResult, w::EngineResult>;
    /// Renders PNG views of the chat's current version, optionally cut open.
    fn views_render(project_id: String, chat_id: String, views: Vec<String>, section: Wire<Option<Section>, Option<w::Section>>, size: [u32; 2]) -> Wire<Vec<RenderedView>, Vec<w::RenderedView>>;
    /// Writes STEP, 3MF or STL files of a version into a folder picked with `folder_pick`.
    fn export_run(project_id: String, version: u32, formats: Wire<Vec<ExportFormat>, Vec<w::ExportFormat>>, parts: Option<Vec<String>>, destination: String) -> Wire<Vec<ExportedFile>, Vec<w::ExportedFile>>;

    // ---- snapshots ----
    /// The snapshots of a project, oldest first.
    fn snapshots_list(project_id: String) -> Wire<Vec<Snapshot>, Vec<w::Snapshot>>;
    /// Names a version. Changes no version.
    fn snapshot_create(project_id: String, name: String, version: u32, note: String) -> Wire<Snapshot, w::Snapshot>;
    /// Removes a snapshot's name; the version and its files stay.
    fn snapshot_delete(project_id: String, name: String) -> Wire<Snapshot, w::Snapshot>;
    /// Makes the snapshot's version the chat's current one again. Nothing is removed; a
    /// version off the chat's line is refused (`not_on_line`).
    fn snapshot_restore(project_id: String, chat_id: String, name: String) -> Wire<Version, w::Version>;
    /// Writes a snapshot's files into a new folder below a folder picked with `folder_pick`
    /// under the title "Save snapshot files" (and under no other title).
    fn snapshot_export(project_id: String, name: String, folder: String) -> Wire<SnapshotExport, w::SnapshotExport>;

    // ---- preparation, gauges, calibration ----
    /// Lays a version out for printing: orientation of each part, copies, plates.
    fn prepare_run(project_id: String, version: u32, options: Wire<PrepareOptions, w::PrepareOptions>) -> Wire<Preparation, w::Preparation>;
    /// The stored layout of a version, if it was prepared.
    fn preparation_get(project_id: String, version: u32) -> Wire<Option<Preparation>, Option<w::Preparation>>;
    /// Writes gauge plates into a folder picked with `folder_pick`. A project is named with
    /// the version whose cards are meant.
    fn gauge_export(project_id: Option<String>, version: Option<u32>, cards: Wire<Option<Vec<CardRef>>, Option<Vec<w::CardRef>>>, nozzle_id: Option<i64>, destination: String) -> Wire<GaugeExport, w::GaugeExport>;
    /// The calibration table of the printer in the settings.
    fn calibration_get() -> Wire<Calibration, w::Calibration>;
    /// Records caliper readings of a printed gauge. The core dates them.
    fn calibration_record(readings: Wire<Vec<GaugeReading>, Vec<w::GaugeReading>>, nozzle_id: Option<i64>) -> Wire<CalibrationUpdate, w::CalibrationUpdate>;

    // ---- slicing ----
    /// Prepares a version if needed and slices one plate.
    /// With `test_piece`, that test piece of the version, laid out and sliced on its own.
    fn slice_run(project_id: String, version: u32, profile: String, plate: Option<u32>, test_piece: Option<String>) -> Wire<SliceOutcome, w::SliceOutcome>;
    /// The newest slice of a version as it is laid out now.
    fn slice_get(project_id: String, version: u32) -> Wire<Option<SliceOutcome>, Option<w::SliceOutcome>>;
    /// Every slicer kind of the build, installed or not.
    fn slicers_list() -> Wire<Vec<SlicerInstallation>, Vec<w::SlicerInstallation>>;
    /// Makes a slicer the one in use. `executable` must come from `file_pick`.
    fn slicer_choose(kind: String, executable: Option<String>) -> Wire<Settings, w::Settings>;

    // ---- printing ----
    /// The printers (one, simulated) and the ways a confirmed job can be delivered.
    fn printers_list() -> Wire<Vec<PrinterInfo>, Vec<w::PrinterInfo>>;
    /// Proposes the sliced file of a version as a pending print job.
    /// With `test_piece`, from the newest slice of that test piece; without, of the whole
    /// version. A slice of the other kind is never taken.
    fn print_propose(project_id: String, version: u32, note: String, test_piece: Option<String>) -> Wire<PrintJob, w::PrintJob>;
    /// The print jobs of a project, newest first.
    fn print_jobs(project_id: String) -> Wire<Vec<PrintJob>, Vec<w::PrintJob>>;
    /// One print job as it is now.
    fn print_status(job_id: String) -> Wire<PrintJob, w::PrintJob>;
    /// Checks a pending job's sliced file and returns the confirmation summary read from it.
    fn print_review(job_id: String, delivery: Wire<DeliveryChoice, w::DeliveryChoice>) -> Wire<PrintReview, w::PrintReview>;
    /// Opens Hotend's own confirmation dialog for a pending job, outside the page. The job
    /// is delivered only if the person confirms there; the answer says whether they did.
    fn print_confirm(job_id: String, delivery: Wire<DeliveryChoice, w::DeliveryChoice>) -> Wire<PrintConfirmation, w::PrintConfirmation>;
    /// Withdraws a pending job, or stops one on the simulated printer.
    fn print_cancel(job_id: String) -> Wire<PrintJob, w::PrintJob>;
    /// Adds the person's report of how a print whose file left Hotend came out. Refused,
    /// naming the field, for a report the job does not take.
    fn print_outcome_record(job_id: String, report: Wire<PrintOutcomeInput, w::PrintOutcomeInput>) -> Wire<PrintJob, w::PrintJob>;
    /// Keeps the sticking settings of a print reported fine as the proven baseline of its
    /// printer, plate and material, from what it was confirmed with; no value is typed.
    fn baseline_keep(job_id: String) -> Wire<BaselineKept, w::BaselineKept>;
    /// Opens the system's picker for a picture of the print and adds the one chosen to the
    /// report, drawn again by the engine; at most three per report. `null` when cancelled.
    /// Nothing is sent anywhere.
    fn print_picture_add(report_id: String) -> Wire<Option<Vec<PersonPicture>>, Option<Vec<w::PersonPicture>>>;
    /// The person's pictures of a report, oldest first, with their previews.
    fn print_picture_list(report_id: String) -> Wire<Vec<PersonPicture>, Vec<w::PersonPicture>>;
    /// Removes one of a report's pictures; the ones left. A chat that took it keeps its own.
    fn print_picture_remove(report_id: String, sha256: String) -> Wire<Vec<PersonPicture>, Vec<w::PersonPicture>>;
    /// Where the camera's video decoder stands (its file hashed now), Cisco's sentence and
    /// whether the decode helper is installed.
    fn camera_decoder_status() -> Wire<hotend_core::camera::CameraDecoder, w::CameraDecoder>;
    /// Fetches Cisco's decoder and Cisco's licence for it, on the person's click in the camera
    /// card; where the decoder stands then (its `licence` included). Refused with the reason
    /// when the fetch fails.
    fn camera_decoder_fetch() -> Wire<hotend_core::camera::CameraDecoder, w::CameraDecoder>;
    /// Removes the fetched decoder and its licence; where it stands then.
    fn camera_decoder_remove() -> Wire<hotend_core::camera::CameraDecoder, w::CameraDecoder>;
    /// One picture from the printer's camera now; stored nowhere, sent nowhere. With `watch`,
    /// for the watch view, the core keeps one connection to the camera open between calls, and
    /// each answer is the next whole picture: it closes a few seconds after the last call.
    fn camera_take_picture(watch: bool) -> Wire<hotend_core::camera::CameraPicture, w::CameraPicture>;
    /// The camera's stills of a print, oldest first, with their previews, and whether the
    /// camera rests for it.
    fn print_camera_pictures(job_id: String) -> Wire<hotend_core::camera_stills::PrintCameraPictures, w::PrintCameraPictures>;
    /// Removes every still of a print; what is left (nothing).
    fn print_camera_pictures_delete(job_id: String) -> Wire<hotend_core::camera_stills::PrintCameraPictures, w::PrintCameraPictures>;
    /// The hand-off as it is set up now: the folder, its Windows form, what opens a file.
    fn handoff_status() -> Wire<HandOffStatus, w::HandOffStatus>;
    /// Makes the editable Bambu Studio project of one plate of a version (plate 1 by
    /// default). Nothing is opened or handed over.
    fn print_project_make(project_id: String, version: u32, plate: Option<u32>) -> Wire<EditableProject, w::EditableProject>;
    /// The editable projects of a project, newest first.
    fn print_projects(project_id: String) -> Wire<Vec<EditableProject>, Vec<w::EditableProject>>;
    /// Checks an editable project again and returns what a person must see before it is
    /// handed over to the destination. A folder must come from `folder_pick`.
    fn print_project_review(project_export_id: String, destination: Wire<ProjectDestination, w::ProjectDestination>) -> Wire<ProjectReview, w::ProjectReview>;
    /// Opens Hotend's own confirmation dialog for handing a project over, outside the page.
    /// The project is handed over only if the person confirms there; the answer says
    /// whether they did.
    fn print_project_confirm(project_export_id: String, destination: Wire<ProjectDestination, w::ProjectDestination>) -> Wire<ProjectConfirmation, w::ProjectConfirmation>;

    // ---- a real printer's status over the local network (read-only) ----
    /// How reading the printer's status is set up, and whether an access code is there.
    /// Never the code.
    fn printer_lan_get() -> Wire<LanSetup, w::PrinterLanSetup>;
    /// The printer's address (a private-range IPv4 address) and serial number.
    fn printer_lan_set(ip: String, serial: String) -> Wire<LanSetup, w::PrinterLanSetup>;
    /// Forgets the printer's address and serial.
    fn printer_lan_clear() -> ();
    /// Stores the printer's LAN access code. Write-only: no command returns it.
    fn printer_lan_key_set(code: String) -> ();
    /// Removes the stored access code.
    fn printer_lan_key_delete() -> ();
    /// Takes a first look at the printer's certificate and shows it in Hotend's own
    /// dialog, outside the page; it is pinned only if the person confirms there. The answer
    /// says whether they did. The window sends no fingerprint.
    fn printer_certificate_check() -> Wire<CertificateConfirmation, w::CertificateConfirmation>;
    /// Forgets the confirmed certificate.
    fn printer_certificate_forget() -> ();
    /// Follows the printer (read-only) until `printer_watch_stop`; its reports arrive on
    /// the event stream (channel `printer`).
    fn printer_watch_start() -> ();
    /// Stops following the printer. False when nothing was followed.
    fn printer_watch_stop() -> bool;
    /// The latest report of the session; null before the first.
    fn printer_watch_latest() -> Wire<Option<LanPrinterStatus>, Option<w::LanPrinterStatus>>;

    // ---- settings, keys, audit, doctor ----
    /// The newest audit entries of one project, or of everything.
    fn audit_log(project_id: Option<String>, limit: u32) -> Wire<Vec<AuditEntry>, Vec<w::AuditEntry>>;
    /// The saved settings, or the defaults.
    fn settings_get() -> Wire<Settings, w::Settings>;
    /// Validates and saves the settings.
    fn settings_set(settings: Wire<Settings, w::Settings>) -> ();
    /// Stores a provider's API key. Write-only: no command returns a key.
    fn provider_key_set(kind: Wire<ProviderKind, w::ProviderKind>, key: String) -> ();
    /// Removes a provider's API key.
    fn provider_key_delete(kind: Wire<ProviderKind, w::ProviderKind>) -> ();
    /// Whether a provider's API key is stored.
    fn provider_key_status(kind: Wire<ProviderKind, w::ProviderKind>) -> bool;

    // ---- where web research comes from ----
    /// The research sources: available or why not, who receives the queries, whether a key
    /// is stored, which is chosen and which the person's agreement covers.
    fn research_source_options() -> Wire<Vec<SearchSourceOption>, Vec<w::SearchSourceOption>>;
    /// Chooses where web research comes from; an agreement for another source does not
    /// cover it.
    fn research_source_set(source: Wire<SearchSource, w::SearchSource>) -> Wire<Settings, w::Settings>;
    /// Shows Hotend's own dialog, outside the page, with who receives the queries of
    /// `source`; the agreement is recorded only if the person agrees there, and only for the
    /// chosen source. The answer says whether they did.
    fn research_consent_ask(source: Wire<SearchSource, w::SearchSource>) -> Wire<ResearchConsentAnswer, w::ResearchConsentAnswer>;
    /// Withdraws the agreement to web research.
    fn research_consent_withdraw() -> ();

    // ---- the design review ----
    /// Returns whether the person has enabled design reviews in Settings.
    fn review_consent_ask(project_id: String, version: u32) -> Wire<ReviewConsentAnswer, w::ReviewConsentAnswer>;
    /// Turns design reviews off.
    fn review_consent_withdraw() -> ();
    /// A design review of a version by the chosen model, on the person's click. Needs their
    /// agreement; the doubts it returns never block anything. `run_id` is a new UUID the
    /// window chose: `run_cancel` with it stops the review.
    fn review_run(project_id: String, version: u32, run_id: String) -> Wire<DesignReview, w::DesignReview>;
    /// A project's web research: its state, and what it used and has left of each cap.
    fn research_status(project_id: String) -> Wire<ResearchStatus, w::ResearchStatus>;
    /// Changes a project's web research caps. Lowering applies at once; raising shows
    /// Hotend's own dialog, outside the page, and applies only if the person confirms there.
    fn research_caps_set(project_id: String, caps: Wire<ResearchCaps, w::ResearchCaps>) -> Wire<ResearchCapsAnswer, w::ResearchCapsAnswer>;
    /// The one line about web research limits that moved to new defaults, once; null after.
    fn research_limits_notice() -> Option<String>;
    /// Stores a search service's API key. Write-only: no command returns a key.
    fn search_key_set(service: Wire<SearchService, w::SearchService>, key: String) -> ();
    /// Removes a search service's API key.
    fn search_key_delete(service: Wire<SearchService, w::SearchService>) -> ();
    /// Whether a search service's API key is stored.
    fn search_key_status(service: Wire<SearchService, w::SearchService>) -> bool;
    /// What this machine has and lacks. Works even when the core could not start.
    fn doctor_report(skip_self_tests: bool) -> Wire<DoctorReport, w::DoctorReport>;

    // ---- the agent ----
    /// Sends a message to the agent in chat `chat_id`. The run's events arrive on the event
    /// stream, each with the chat's id. With `answers` (a report's id) the message must be
    /// that report's fix proposal, byte for byte, and the run is linked to the report.
    /// `attachments` are the pictures of the chat chosen for it, each with its form.
    /// Shows Hotend's own dialog, outside the page, naming the provider attached pictures go
    /// to; the agreement is recorded only if the person agrees there, for the chosen provider.
    fn attachment_consent_ask(provider: Wire<ProviderKind, w::ProviderKind>) -> Wire<AttachmentConsentAnswer, w::AttachmentConsentAnswer>;
    /// Withdraws the agreement that attached pictures go to `provider`.
    fn attachment_consent_withdraw(provider: Wire<ProviderKind, w::ProviderKind>) -> ();
    fn message_send(project_id: String, chat_id: String, text: String, answers: Option<String>, attachments: Wire<Option<Vec<Chosen>>, Option<Vec<w::ChosenPicture>>>) -> Wire<MessageStarted, w::MessageStarted>;
    /// Asks a run to stop. False when no such run is in progress.
    fn run_cancel(run_id: String) -> bool;

    // ---- the desktop ----
    /// The system's folder picker. Null when the person cancelled.
    fn folder_pick(title: String) -> Option<String>;
    /// The system's file picker, for choosing a slicer program. Null when cancelled.
    fn file_pick(title: String) -> Option<String>;
    /// Opens one of Hotend's fixed links in the system browser.
    fn open_link(link: LinkId) -> ();
}

/// The one event subscription of the window. A new one (after a reload) ends the old one.
#[derive(Default)]
pub struct Subscription(Mutex<Option<tauri::async_runtime::JoinHandle<()>>>);

/// Streams the core's events (agent runs and print jobs) to the window through a channel,
/// from now on.
#[tauri::command]
#[specta::specta]
pub async fn events_subscribe(
    shell: tauri::State<'_, Arc<Shell>>,
    subscription: tauri::State<'_, Subscription>,
    on_event: Channel<Wire<ShellEvent, w::ShellEvent>>,
) -> Result<(), Failure> {
    let events = shell.core().map_err(Failure::from)?.events();
    let task = tauri::async_runtime::spawn(crate::events::forward(events, move |event| {
        on_event.send(Wire::new(event)).is_ok()
    }));
    let previous = subscription
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .replace(task);
    if let Some(previous) = previous {
        previous.abort();
    }
    Ok(())
}

/// Every command the window may call, by name.
pub fn command_names() -> Vec<&'static str> {
    let mut names = SHELL_COMMANDS.to_vec();
    names.push("events_subscribe");
    names
}

/// The tauri-specta builder: the invoke handler and the TypeScript binding come from it.
pub fn specta_builder<R: tauri::Runtime>() -> tauri_specta::Builder<R> {
    tauri_specta::Builder::<R>::new()
        .commands(collect::<R>())
        .function_casing(tauri_specta::Casing::SnakeCase)
        // Every type crosses in one direction or is written back whole, so one TypeScript
        // type per Rust type is enough.
        .disable_serde_phases()
        // Milliseconds, byte counts and row ids: all far below 2^53.
        .dangerously_cast_bigints_to_number()
}

/// Writes the TypeScript binding to `path`.
pub fn export_bindings(path: &std::path::Path) -> Result<(), String> {
    specta_builder::<tauri::Wry>()
        .export(
            specta_typescript::Typescript::default()
                .header("// Generated by tauri-specta from apps/desktop/src-tauri/src/ipc.rs. Do not edit:\n// run `pnpm bindings` in apps/desktop.\n"),
            path,
        )
        .map_err(|error| error.to_string())
}
