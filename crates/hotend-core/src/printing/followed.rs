//! Following a real printer's own status reports, read over the local network
//! ([`crate::printer_lan`]), and the handed-off job they belong to.
//!
//! Guarantees:
//! - A report is tied to a Hotend job in one of two ways, by the name the printer reports
//!   for its job (`subtask_name` when it gives one, else the stem of the file it prints),
//!   compared exactly, case included:
//!   - by its file ([`MatchedBy::File`]): the name is that of the file a Bambu Connect
//!     hand-off placed. The file's name carries its hash, so two jobs share it only when
//!     the same file was handed off again; then the newest of them whose end the printer
//!     has not reported is followed;
//!   - by its name: no placed file has the name, but it is the label Hotend gave a
//!     handed-off job of the last [`NAME_MATCH_DAYS`] days (the placed file's name without
//!     its `-<32 hex>` hash, [`MatchedBy::Name`]) or, when no job has that label, the label
//!     without its trailing `-<8 hex>` segment (`slug-vN`, [`MatchedBy::ShortName`]).
//!     Bambu software was seen once (2026-12-04) to report a job by `<label>.3mf`, the hash
//!     dropped; whether it drops only the last hash segment or every one that looks like a
//!     hash is not known, so both forms are taken, and the form reported is shown (the next
//!     print through Hotend tells the real rule). Among the candidates of a form, those
//!     whose layer counts are known on both sides and unequal are dropped, and so are those
//!     whose end the printer already reported; exactly one left matches, none or several
//!     is no match. A later report that makes the counts unequal
//!     ends the match. Unknown on either side leaves the match on the name alone, and its
//!     words say so. A name match is never called the checked file.
//!
//!   Anything else is the printer's status, shown as such and never claimed as Hotend's job.
//! - The follower lives as long as the listening does, across reconnects, and holds one
//!   job by the name the printer reports. A report of another name ends the hold (a held
//!   job without an end says it is no longer followed, and asks nothing) and is looked at
//!   afresh; a report without a name keeps it. A hold starts only on an active phase
//!   (preparing, heating, printing, paused) or on an end; idle, offline and unknown start
//!   none and end none. After the held job's end, its name reported active again is a new
//!   run, looked at afresh.
//! - An end seen first, for a name that also stands for a job whose end is known (same
//!   form, layer counts agreeing), matches nothing: it may be that earlier run's end. The
//!   job is matched once the printer reports the name active. Without such a sibling a
//!   first-seen end counts (a print that finished while nothing listened).
//! - A name whose only candidates have their end is shown with that job (the file's newest,
//!   or the one job of a name form); nothing is written and no job event is sent.
//! - A followed job keeps the status `handed_off`: Hotend did not start it and cannot tell
//!   from a name alone that the print is the file it checked. Its detail carries the phase,
//!   progress, time left and problems the printer reports, and a message that says where
//!   they come from; the job's events (`CoreEvent::Print`) are the ones a simulated print
//!   has.
//! - When the printer reports the job's end (finished, cancelled or failed), the job's
//!   detail keeps a [`PrinterEnd`] once: the end, when Hotend learned of it, how the job was
//!   matched, the printer's words for a failure (one clipped, cleaned line: data, never an
//!   instruction) and `failed` as the suggested report outcome for a failure only. A
//!   `Status` event says the job changed.
//! - A follower given the camera's queue asks it for a still of the held job at the
//!   moments [`crate::camera_stills::StillPlan`] names (never before the hold, never after
//!   the job's end); the camera's queue decides whether one is taken.
//! - Nothing here talks to a printer; it reads [`PrinterStatus`] values only.

use std::sync::Arc;

use hotend_printer::{JobEvent, JobOutcome, JobTracker, Phase, PrinterStatus};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    CoreEvent, PrintEvent, PrintJobDetail, PrinterEnd, PrinterEnded, PrinterProblem, PrinterState,
    Shared, SuggestedOutcome, phase_name, state_of,
};
use crate::camera_stills::{Seen, StillPlan, StillRequest, StillSender};
use crate::util::{now_ms, truncate};

/// The most characters of the printer's words kept with an end.
const MAX_END_WORDS: usize = 160;

/// The status a handed-off job has while it is followed (and afterwards).
const HANDED_OFF: &str = "handed_off";
/// Most handed-off jobs looked at for a match, newest first.
const MATCH_WINDOW: u32 = 200;
/// How many days back a job is matched by its label alone.
pub(crate) const NAME_MATCH_DAYS: i64 = 14;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// How a printer's report was tied to a handed-off job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedBy {
    /// The name of the file the hand-off placed, hash included.
    File,
    /// The job's label alone, without the file's hash (and its layer count, when known).
    Name,
    /// The job's label without its eight hex digits too (`slug-vN`), and its layer count
    /// when known.
    ShortName,
}

impl MatchedBy {
    /// Whether the match rests on a name without the file's hash.
    pub fn by_name(self) -> bool {
        self != Self::File
    }
}

/// A temperature and its target, °C.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TemperatureReading {
    pub current_c: Option<f64>,
    /// 0 means the heater is off.
    pub target_c: Option<f64>,
}

/// One nozzle's temperature, by the printer's extruder id.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NozzleReading {
    pub id: u8,
    pub current_c: Option<f64>,
    pub target_c: Option<f64>,
}

/// An outside spool holder as the printer reports it. Kept for the print review only; it is
/// not part of what the window receives.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutsideHolder {
    /// The holder's tray id in the printer's reports.
    pub id: u8,
    /// The material the printer reports there (the printer's words); `None` for nothing.
    pub material: Option<String>,
}

/// A spool position as the printer reports it, by Hotend's name for the position (the
/// settings' `spool.slot`: an AMS slot `1` to `16`, `external_main`, `external_auxiliary`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReportedSpool {
    pub slot: String,
    /// The material the printer reports there, in its words, cleaned and clipped; `None` for
    /// an empty position.
    pub material: Option<String>,
    /// The material family Hotend takes it for (`PLA`, `PETG`, `TPU`, `ABS`, `ASA`): only when
    /// the material's normal form is the family's own, so that a filled or special variant
    /// (`PLA-CF`, `TPU-AMS`, `PLA-S`) is no family. `None` when unsure.
    pub family: Option<String>,
    /// `#rrggbb`, when reported.
    pub colour: Option<String>,
    /// Whether the printer data confirm which nozzle this position feeds; `false` for an
    /// outside holder whose mapping is not yet confirmed on a real printer.
    #[serde(default)]
    pub confirmed: bool,
}

/// A real printer's status as read over the local network: what the person sees in
/// `hotend printer status` and what the window receives as `CoreEvent::Printer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LanPrinterStatus {
    /// Phase, headline, progress, time left, layers, job name and problems (HMS codes and
    /// the print error, explained where the meaning is known), as for the simulated printer.
    pub state: PrinterState,
    pub nozzles: Vec<NozzleReading>,
    pub bed: TemperatureReading,
    pub chamber: TemperatureReading,
    /// How many reports were merged. Hotend never asks for a full report, so until the
    /// printer sends one on its own some values may still be missing.
    pub reports: u64,
    /// The handed-off job these reports were matched to; `None`: printer status only.
    pub job_id: Option<String>,
    /// The name that matched, when one did.
    pub matched_name: Option<String>,
    /// How it matched, when one did.
    pub matched_by: Option<MatchedBy>,
    /// Whether the session with the printer is up.
    pub connected: bool,
    /// Why it ended, once it did.
    pub ended: Option<String>,
    /// The outside spool holders as reported, for the print review; never sent.
    #[serde(skip)]
    pub outside_holders: Vec<OutsideHolder>,
    /// When this report was taken in (milliseconds since the epoch); `None` from an older
    /// build.
    #[serde(default)]
    pub received_at_ms: Option<i64>,
    /// What the printer reports in each spool position Hotend can plan with, by Hotend's
    /// name for it ([`reported_spools`]).
    #[serde(default)]
    pub spools: Vec<ReportedSpool>,
    /// The units the printer reports that Hotend cannot name as a position, each named in
    /// words ("AMS HT 1", "AMS 2, not on the main nozzle").
    #[serde(default)]
    pub left_out: Vec<String>,
    /// The printer profile the session follows (`bambu-x2d`), so that a plan reads the report
    /// only for the printer it is made for; not sent.
    #[serde(skip)]
    pub printer_id: String,
    /// Whether this session's reports carried every position that can feed the main nozzle
    /// ([`reported_spools`]); a plan reads the report only then. Not sent.
    #[serde(skip)]
    pub spools_whole: bool,
}

/// The outside spool holders of a status, with what each reports loaded.
pub(crate) fn outside_holders(status: &PrinterStatus) -> Vec<OutsideHolder> {
    status
        .external
        .iter()
        .map(|tray| OutsideHolder {
            id: tray.id,
            material: tray.material.clone().filter(|_| tray.is_loaded()),
        })
        .collect()
}

/// The family Hotend takes a reported material for: the material family whose normal form
/// (`hotend_printer::normal_family`) is the material's own, whole. `None` for anything else.
pub(crate) fn reported_family(material: &str) -> Option<&'static str> {
    let normal = hotend_printer::normal_family(material);
    hotend_settings::model::Family::ALL
        .iter()
        .map(|family| family.as_str())
        .find(|family| hotend_printer::normal_family(family) == normal)
}

/// What the printer reports in each spool position Hotend can plan with, the units it leaves
/// out, and whether the reports carried every position that can feed the main nozzle. A
/// regular AMS unit that feeds the main nozzle gives the slots `unit x trays + tray + 1` up to
/// 16; an AMS HT, a unit on another nozzle, and a unit past slot 16 are left out and named.
/// The outside holders are named by the nozzle the printer data say they feed
/// (`external_main`, `external_auxiliary`). Only what this session's reports carried is
/// given: a tray, a holder or a unit's nozzle not yet reported is left out, never called
/// empty, and the report is whole only once the AMS list (`PrinterStatus::ams_carried`), the
/// nozzle and trays of every regular unit on the main nozzle, and the main nozzle's holder
/// have been carried.
pub(crate) fn reported_spools(
    status: &PrinterStatus,
    profile: &hotend_printer::PrinterProfile,
) -> (Vec<ReportedSpool>, Vec<String>, bool) {
    let rules = &profile.family().ams;
    let main = profile
        .nozzles()
        .iter()
        .find(|nozzle| nozzle.role == "main");
    let spool = |slot: String, tray: &hotend_printer::Tray, confirmed: bool| {
        let material = tray
            .material
            .as_deref()
            .filter(|_| tray.is_loaded())
            .map(|material| crate::research::plain(material, 40));
        ReportedSpool {
            slot,
            family: material
                .as_deref()
                .and_then(reported_family)
                .map(str::to_owned),
            confirmed,
            colour: material.as_ref().and(tray.colour.as_ref()).map(|colour| {
                format!(
                    "#{}",
                    colour
                        .hex()
                        .get(..6)
                        .unwrap_or("000000")
                        .to_ascii_lowercase()
                )
            }),
            material,
        }
    };
    let (mut spools, mut left_out) = (Vec::new(), Vec::new());
    let mut whole = status.ams_carried;
    let mut ordinary = 0;
    for unit in &status.ams {
        if rules.is_ht(unit.id) {
            left_out.push(format!(
                "AMS HT {}",
                u16::from(unit.id) - u16::from(rules.ht_unit_id_base) + 1
            ));
            continue;
        }
        ordinary += 1;
        // A unit whose nozzle is not yet reported may feed the main nozzle: not named.
        let Some(nozzle) = unit.nozzle else {
            whole = false;
            continue;
        };
        let feeds_main = main.is_some_and(|main| nozzle == main.device_extruder);
        let first = u16::from(unit.id) * u16::from(rules.trays_per_unit) + 1;
        if !feeds_main {
            left_out.push(format!("AMS {ordinary}, not on the main nozzle"));
            continue;
        }
        if first + u16::from(rules.trays_per_unit) - 1 > 16 {
            left_out.push(format!("AMS {ordinary}"));
            continue;
        }
        // A unit always reports its trays, empty ones included: none yet is not yet reported.
        if unit.trays.is_empty() {
            whole = false;
        }
        for tray in &unit.trays {
            if tray.id < rules.trays_per_unit {
                spools.push(spool((first + u16::from(tray.id)).to_string(), tray, true));
            }
        }
    }
    for nozzle in profile.nozzles() {
        let Some(holder) = nozzle.external_tray else {
            continue;
        };
        let slot = match nozzle.role.as_str() {
            "main" => "external_main",
            "auxiliary" => "external_auxiliary",
            _ => continue,
        };
        // A holder not yet reported is left out, not called empty.
        let Some(tray) = status.external.iter().find(|tray| tray.id == holder.id) else {
            whole &= slot != "external_main";
            continue;
        };
        spools.push(spool(slot.to_owned(), tray, holder.verified));
    }
    spools.sort_by_key(|spool| {
        (
            spool.slot.parse::<u16>().unwrap_or(u16::MAX),
            spool.slot.clone(),
        )
    });
    (spools, left_out, whole)
}

/// The name a job is known by on both sides: the file name without its folders and its
/// `.gcode.3mf`, `.3mf` or `.gcode` ending, case kept (names are compared exactly). `None`
/// when nothing is left.
pub(crate) fn job_key(text: &str) -> Option<String> {
    let name = text.rsplit(['/', '\\']).next()?.trim();
    let stem = [".gcode.3mf", ".3mf", ".gcode"]
        .iter()
        .find_map(|ending| name.strip_suffix(ending))
        .unwrap_or(name)
        .trim();
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// The label Hotend gave a job: its placed file's name (a [`job_key`]) without the trailing
/// `-` and 32 hex digits of the file's hash. `None` for a name without that hash.
pub(crate) fn label_of(key: &str) -> Option<&str> {
    let (label, hash) = key.rsplit_once('-')?;
    (!label.is_empty() && hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(label)
}

/// A label without its trailing `-` and eight hex digits (`slug-vN-0a1b2c3d` to
/// `slug-vN`), the form a printer may report when its software drops every segment that
/// looks like a hash. `None` unless what is left ends in `-v` and a version number.
pub(crate) fn short_label_of(label: &str) -> Option<&str> {
    let (short, digits) = label.rsplit_once('-')?;
    let (_, version) = short.rsplit_once("-v")?;
    (digits.len() == 8
        && digits.bytes().all(|b| b.is_ascii_hexdigit())
        && !version.is_empty()
        && version.bytes().all(|b| b.is_ascii_digit()))
    .then_some(short)
}

/// The name the printer reports for its job: `subtask_name` when it gives one, else the
/// stem of `gcode_file`. Never both: a report is matched by one name only.
fn reported_key(status: &PrinterStatus) -> Option<String> {
    match status.job_name.as_deref().and_then(job_key) {
        Some(name) => Some(name),
        None => status.gcode_file.as_deref().and_then(job_key),
    }
}

/// The handed-off job being followed.
struct Matched {
    job_id: String,
    name: String,
    by: MatchedBy,
    /// The checked file's layer count, when the hand-off kept it.
    file_layers: Option<u32>,
    tracker: JobTracker,
    ended: bool,
    /// When the camera looks at this job.
    stills: StillPlan,
}

/// What the reports of a name lead to.
enum Found {
    /// A job to follow: its detail and events follow the reports.
    Follow(Matched),
    /// A job the name stands for whose end the printer already reported: shown with the
    /// reports (`job_id`, `matched_by`), nothing written, no event of the job.
    Show(String, MatchedBy),
    /// The printer's status only.
    Nothing,
}

/// Whether two layer counts leave a name match standing: equal, or either unknown.
fn layers_agree(printer: Option<u32>, file: Option<u32>) -> bool {
    !matches!((printer, file), (Some(printer), Some(file)) if printer != file)
}

/// Turns a printer's reports into [`LanPrinterStatus`] values and, for a report matched to
/// a handed-off job, into that job's detail and events. Every observation is also sent as
/// `CoreEvent::Printer`.
pub(crate) struct Follower {
    shared: Arc<Shared>,
    matched: Option<Matched>,
    /// The camera's queue, for a follower of a session that goes on.
    stills: Option<StillSender>,
}

impl Follower {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            matched: None,
            stills: None,
        }
    }

    /// The same follower, asking `stills` for a still of the held job now and then.
    pub(crate) fn with_stills(mut self, stills: StillSender) -> Self {
        self.stills = Some(stills);
        self
    }

    /// Sends a change of the supervised connection (`CoreEvent::PrinterLink`).
    pub(crate) fn emit_link(&self, link: crate::printer_lan::PrinterLink) {
        let _ = self.shared.events.send(CoreEvent::PrinterLink { link });
    }

    /// Takes the status now (and whether the session is up) and reports it.
    pub(crate) fn observe(
        &mut self,
        status: &PrinterStatus,
        connected: bool,
        ended: Option<String>,
    ) -> LanPrinterStatus {
        let name = reported_key(status);
        let at_end = matches!(status.phase(), Phase::Finished | Phase::Failed);
        // A run that goes on. Idle, offline and unknown start no hold and end none.
        let active = matches!(
            status.phase(),
            Phase::Preparing | Phase::Heating | Phase::Printing | Phase::Paused
        );
        // The hold belongs to the reported name. Another name ends it, and that report is
        // looked at afresh; a report without a name keeps it. A held job whose end the
        // printer did not report says why it is no longer followed, and asks nothing.
        let other =
            matches!((&self.matched, &name), (Some(held), Some(name)) if held.name != *name);
        if other
            && let Some(held) = self.matched.take()
            && !held.ended
        {
            let now = crate::research::plain(name.as_deref().unwrap_or(""), 120).replace('`', "'");
            self.let_go(
                &held,
                format!(
                    "no longer followed: the printer now reports another job `{now}` (the \
                     printer's words)"
                ),
            );
        }
        // After the held job's end, the same name active again is a new run.
        if self
            .matched
            .as_ref()
            .is_some_and(|held| held.ended && active && name.as_deref() == Some(&held.name))
        {
            self.matched = None;
        }
        let mut newly = false;
        let mut shown_only = None;
        if self.matched.is_none()
            && let Some(name) = &name
        {
            match self.find(name, status.total_layers, at_end) {
                // A hold starts only on an active phase or on an end.
                Found::Follow(matched) if active || at_end => {
                    self.matched = Some(matched);
                    newly = true;
                }
                Found::Follow(_) => {}
                Found::Show(job_id, by) => shown_only = Some((job_id, name.clone(), by)),
                Found::Nothing => {}
            }
        }
        // A name match whose layer counts turn out unequal ends: the print is not that job.
        let unequal = self.matched.as_ref().is_some_and(|matched| {
            matched.by.by_name()
                && !matched.ended
                && name.as_deref() == Some(matched.name.as_str())
                && !layers_agree(status.total_layers, matched.file_layers)
        });
        if unequal && let Some(matched) = self.matched.take() {
            let message = format!(
                "no longer followed: the printer's job `{}` has {} layers and the checked \
                 file has {}, so it is not this job",
                truncate(&matched.name, 120),
                status
                    .total_layers
                    .map_or_else(|| "an unknown number of".to_owned(), |n| n.to_string()),
                matched
                    .file_layers
                    .map_or_else(|| "an unknown number".to_owned(), |n| n.to_string()),
            );
            self.let_go(&matched, message);
        }
        // The held job follows the reports of its name; a report without a name is the
        // printer's status only and keeps the hold (a reconnect brings the name back).
        let ours = self
            .matched
            .as_ref()
            .is_some_and(|matched| name.as_deref() == Some(matched.name.as_str()));
        let state = state_of(status, &self.shared.profile);
        let mut shown = shown_only;
        if ours && let Some(mut matched) = self.matched.take() {
            self.follow(&mut matched, status, &state, newly, ended.as_deref());
            shown = Some((matched.job_id.clone(), matched.name.clone(), matched.by));
            self.matched = Some(matched);
        }
        let spools = reported_spools(status, &self.shared.profile);
        let view = LanPrinterStatus {
            nozzles: status
                .nozzles
                .iter()
                .map(|(id, reading)| NozzleReading {
                    id: *id,
                    current_c: reading.current,
                    target_c: reading.target,
                })
                .collect(),
            bed: TemperatureReading {
                current_c: status.bed.current,
                target_c: status.bed.target,
            },
            chamber: TemperatureReading {
                current_c: status.chamber.current,
                target_c: status.chamber.target,
            },
            reports: status.reports,
            outside_holders: outside_holders(status),
            received_at_ms: Some(now_ms()),
            spools: spools.0,
            left_out: spools.1,
            spools_whole: spools.2,
            printer_id: self.shared.profile.id().to_owned(),
            matched_name: shown.as_ref().map(|(_, name, _)| name.clone()),
            matched_by: shown.as_ref().map(|(_, _, by)| *by),
            job_id: shown.map(|(job_id, _, _)| job_id),
            connected,
            ended,
            state,
        };
        let _ = self.shared.events.send(CoreEvent::Printer {
            status: Box::new(view.clone()),
        });
        view
    }

    /// The handed-off job `name` belongs to (case included): the one whose placed file has
    /// exactly that name; else, when no placed file has it, the one job of the last
    /// [`NAME_MATCH_DAYS`] days whose label it is, provided the layer counts agree
    /// (`printer_layers` against the checked file's). None when no job or more than one has.
    fn find(&self, name: &str, printer_layers: Option<u32>, at_end: bool) -> Found {
        /// A handed-off job as the matcher sees it.
        struct Placed {
            id: String,
            at: i64,
            /// The placed file's name without its extension.
            key: String,
            layers: Option<u32>,
            /// Whether the printer already reported the end of it.
            ended: bool,
        }

        let Ok(jobs) = self
            .shared
            .store
            .print_jobs_with_status(HANDED_OFF, MATCH_WINDOW)
        else {
            return Found::Nothing;
        };
        let placed: Vec<Placed> = jobs
            .into_iter()
            .filter_map(|job| {
                let detail: PrintJobDetail = serde_json::from_value(job.detail.clone()).ok()?;
                let file = detail.path.as_ref()?.file_name()?.to_str()?.to_owned();
                Some(Placed {
                    id: job.id,
                    at: job.created_at_ms,
                    key: job_key(&file)?,
                    layers: detail.layers,
                    ended: detail.printer_end.is_some(),
                })
            })
            .collect();
        let by_file: Vec<_> = placed.iter().filter(|job| job.key == name).collect();
        let (open, ended, by) = if by_file.is_empty() {
            let since = crate::util::now_ms() - NAME_MATCH_DAYS * DAY_MS;
            let recent: Vec<_> = placed
                .iter()
                .filter(|job| job.at >= since)
                .filter_map(|job| Some((job, label_of(&job.key)?)))
                .collect();
            let by_label: Vec<_> = recent
                .iter()
                .filter(|(_, label)| *label == name)
                .map(|(job, _)| *job)
                .collect();
            let (candidates, by) = if by_label.is_empty() {
                let short: Vec<_> = recent
                    .iter()
                    .filter(|(_, label)| short_label_of(label) == Some(name))
                    .map(|(job, _)| *job)
                    .collect();
                (short, MatchedBy::ShortName)
            } else {
                (by_label, MatchedBy::Name)
            };
            // Candidates whose layer counts are known and unequal are not this print.
            let (ended, open): (Vec<_>, Vec<_>) = candidates
                .into_iter()
                .filter(|job| layers_agree(printer_layers, job.layers))
                .partition(|job| job.ended);
            // Several without an end: no guess.
            if open.len() > 1 {
                return Found::Nothing;
            }
            (open, ended, by)
        } else {
            // The same file handed off again: the newest hand-off the printer has not
            // reported the end of. Still a match by the file's own name.
            let (ended, open): (Vec<_>, Vec<_>) = by_file.into_iter().partition(|job| job.ended);
            let newest = open.into_iter().max_by_key(|job| job.at);
            (newest.into_iter().collect(), ended, MatchedBy::File)
        };
        match (open.as_slice(), ended.as_slice()) {
            // An end seen first, with a sibling the name stands for whose end is known: the
            // end may be that earlier run's. The job is matched once the name is active.
            ([_], [_, ..]) if at_end => Found::Nothing,
            ([job], _) => Found::Follow(Matched {
                job_id: job.id.clone(),
                name: name.to_owned(),
                by,
                file_layers: job.layers,
                tracker: JobTracker::new(),
                ended: false,
                stills: StillPlan::default(),
            }),
            // Only jobs with an end: shown with the newest of the file, or the one of a name.
            ([], [_, ..]) if by == MatchedBy::File => ended
                .iter()
                .max_by_key(|job| job.at)
                .map_or(Found::Nothing, |job| Found::Show(job.id.clone(), by)),
            ([], [job]) => Found::Show(job.id.clone(), by),
            _ => Found::Nothing,
        }
    }

    /// Ends the following of a job whose end the printer did not report: its detail says
    /// why, and a `Status` event says it changed. No end is recorded, so it asks nothing.
    fn let_go(&self, matched: &Matched, message: String) {
        let Ok(job) = self.shared.store.print_job(&matched.job_id) else {
            return;
        };
        let mut detail: PrintJobDetail =
            serde_json::from_value(job.detail.clone()).unwrap_or_default();
        detail.message = Some(message);
        if let Ok((job, true)) = self.shared.store.update_print_job(
            &job.id,
            &[HANDED_OFF],
            HANDED_OFF,
            None,
            &json!(detail),
        ) {
            self.shared.emit(
                &job,
                PrintEvent::Status {
                    job: Box::new(self.shared.shown(job.clone())),
                },
            );
        }
    }

    fn follow(
        &self,
        matched: &mut Matched,
        status: &PrinterStatus,
        state: &PrinterState,
        newly: bool,
        session_ended: Option<&str>,
    ) {
        let Ok(job) = self.shared.store.print_job(&matched.job_id) else {
            return;
        };
        let mut detail: PrintJobDetail =
            serde_json::from_value(job.detail.clone()).unwrap_or_default();
        let mut outcome = None;
        for event in matched.tracker.observe(status, &self.shared.profile) {
            match event {
                JobEvent::Phase { phase, headline } => self.shared.emit(
                    &job,
                    PrintEvent::Phase {
                        phase: phase_name(phase),
                        headline,
                    },
                ),
                JobEvent::Progress {
                    percent,
                    remaining_minutes,
                } => self.shared.emit(
                    &job,
                    PrintEvent::Progress {
                        percent,
                        remaining_minutes,
                    },
                ),
                JobEvent::Problem(explanation) => {
                    let problem = PrinterProblem::from(explanation);
                    if !detail.problems.contains(&problem) {
                        detail.problems.push(problem.clone());
                    }
                    self.shared.emit(&job, PrintEvent::Problem { problem });
                }
                JobEvent::Ended(ended) => {
                    if let JobOutcome::Failed { problems } = &ended {
                        for problem in problems.iter().cloned().map(PrinterProblem::from) {
                            if !detail.problems.contains(&problem) {
                                detail.problems.push(problem);
                            }
                        }
                    }
                    outcome = Some(ended);
                }
            }
        }
        // The camera looks at the held job until its end; a dropped queue is no matter.
        if !matched.ended
            && let Some(stills) = &self.stills
        {
            let seen = Seen {
                printing: matches!(status.phase(), Phase::Printing),
                layer: status.layer,
                total_layers: status.total_layers,
                remaining_minutes: status.remaining_minutes,
                ended: outcome.is_some(),
            };
            if let Some(moment) = matched.stills.due(seen, now_ms()) {
                let _ = stills.send(StillRequest {
                    job_id: matched.job_id.clone(),
                    moment,
                    layer: status.layer,
                    total_layers: status.total_layers,
                });
            }
        }
        // Once the printer said how the job ended, that stays the job's last word.
        if matched.ended && outcome.is_none() {
            return;
        }
        detail.phase = Some(state.phase.clone());
        detail.headline = Some(state.headline.clone());
        detail.progress_percent = state.progress_percent;
        detail.remaining_minutes = state.remaining_minutes;
        let source = match matched.by {
            MatchedBy::File => format!(
                "followed from the printer's own status reports, matched by the job name `{}`; \
                 Hotend did not start this print and sends the printer nothing",
                truncate(&matched.name, 120)
            ),
            MatchedBy::Name | MatchedBy::ShortName => {
                let layers = match (status.total_layers, matched.file_layers) {
                    (Some(layers), Some(_)) => format!(" and its layer count ({layers})"),
                    _ => " alone (the layer counts could not be compared)".to_owned(),
                };
                format!(
                    "followed from the printer's own status reports, matched only by the job \
                     name `{}`{layers}: the name Hotend gave this job, without the file's full \
                     hash, so the print may not be the checked file; Hotend did not start this \
                     print and sends the printer nothing",
                    truncate(&matched.name, 120)
                )
            }
        };
        detail.message = Some(match (&outcome, session_ended) {
            (Some(JobOutcome::Finished), _) => {
                format!("the printer reports this job finished ({source})")
            }
            (Some(JobOutcome::Cancelled), _) => {
                format!("the printer reports this job cancelled ({source})")
            }
            (Some(JobOutcome::Failed { .. }), _) => {
                format!("the printer reports this job failed ({source})")
            }
            (None, Some(why)) => format!(
                "no longer followed: the printer status connection ended ({}); {source}",
                truncate(why, 300)
            ),
            (None, None) => source,
        });
        let mut recorded = false;
        if let Some(outcome) = &outcome {
            matched.ended = true;
            if detail.printer_end.is_none() {
                detail.printer_end = Some(printer_end(outcome, state, matched.by));
                recorded = true;
            }
        }
        let updated = self.shared.store.update_print_job(
            &job.id,
            &[HANDED_OFF],
            HANDED_OFF,
            None,
            &json!(detail),
        );
        if (newly || recorded)
            && let Ok((job, true)) = updated
        {
            self.shared.emit(
                &job,
                PrintEvent::Status {
                    job: Box::new(self.shared.shown(job.clone())),
                },
            );
        }
    }
}

/// The end the printer reported, as it is kept with the job.
fn printer_end(outcome: &JobOutcome, state: &PrinterState, matched: MatchedBy) -> PrinterEnd {
    let (ended, words) = match outcome {
        JobOutcome::Finished => (PrinterEnded::Finished, None),
        JobOutcome::Cancelled => (PrinterEnded::Cancelled, None),
        JobOutcome::Failed { problems } => {
            let said = problems.first().map_or_else(
                || state.headline.clone(),
                |problem| format!("{} ({})", problem.message, problem.raw_code),
            );
            let words = crate::research::plain(&said, MAX_END_WORDS).replace('"', "'");
            (PrinterEnded::Failed, (!words.is_empty()).then_some(words))
        }
    };
    PrinterEnd {
        ended,
        words,
        at_ms: now_ms(),
        suggested: (ended == PrinterEnded::Failed).then_some(SuggestedOutcome::Failed),
        matched,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_the_placed_name_without_its_hash() {
        let hash = "0123456789abcdef0123456789ABCDEF";
        assert_eq!(label_of(&format!("Box-v3-{hash}")), Some("Box-v3"));
        assert_eq!(
            label_of(&format!("Box-v3-0a1b2c3d-{hash}")),
            Some("Box-v3-0a1b2c3d")
        );
        assert_eq!(label_of("Box-v3"), None, "no hash: not a placed name");
        assert_eq!(label_of(&format!("Box-v3-{}", &hash[1..])), None);
        assert_eq!(label_of(&format!("-{hash}")), None);
        assert_eq!(label_of(&format!("Box-{}", "g".repeat(32))), None);
    }

    #[test]
    fn a_short_label_drops_the_eight_hex_after_the_version() {
        assert_eq!(short_label_of("Box-v3-0a1b2c3d"), Some("Box-v3"));
        assert_eq!(short_label_of("My_box_-v12-ABCDEF01"), Some("My_box_-v12"));
        assert_eq!(
            short_label_of("Box-v3"),
            None,
            "an old label has no hex to drop"
        );
        assert_eq!(short_label_of("Box-0a1b2c3d"), None, "no version before it");
        assert_eq!(short_label_of("Box-v3-0a1b2c3"), None);
        assert_eq!(short_label_of("Box-vx-0a1b2c3d"), None);
        assert_eq!(short_label_of("Box-v3-0a1b2c3g"), None);
    }

    #[test]
    fn a_new_label_carries_eight_hex_of_the_file_hash() {
        let sha = "0A1B2C3D4E5F60718293a4b5c6d7e8f90A1B2C3D4E5F60718293a4b5c6d7e8f9";
        assert_eq!(crate::printing::job_name("Box", 3, sha), "Box-v3-0a1b2c3d");
        assert_eq!(
            crate::printing::job_name("My box!", 1, sha),
            "My_box_-v1-0a1b2c3d"
        );
        assert_eq!(
            crate::printing::job_name("Box", 3, ""),
            "Box-v3",
            "project files keep their names"
        );
    }

    #[test]
    fn layer_counts_agree_when_equal_or_either_is_unknown() {
        assert!(layers_agree(Some(40), Some(40)));
        assert!(layers_agree(None, Some(40)));
        assert!(layers_agree(Some(40), None));
        assert!(layers_agree(None, None));
        assert!(!layers_agree(Some(40), Some(41)));
    }

    #[test]
    fn a_job_is_known_by_its_file_name_without_folders_and_ending() {
        assert_eq!(
            job_key("/mnt/d/Models/Hotend/Box-v3-0123abcd.gcode.3mf").as_deref(),
            Some("Box-v3-0123abcd"),
            "case is kept"
        );
        assert_eq!(job_key(r"D:\Models\box.3mf").as_deref(), Some("box"));
        assert_eq!(job_key("box-v3").as_deref(), Some("box-v3"));
        assert_eq!(
            job_key("/data/Metadata/plate_1.gcode").as_deref(),
            Some("plate_1")
        );
        assert_eq!(job_key("  "), None);
        assert_eq!(job_key(".gcode.3mf"), None);
        assert_eq!(job_key("dir/"), None);
    }

    #[test]
    fn the_reported_name_is_subtask_name_when_given_else_the_gcode_file_stem() {
        let status = |subtask: Option<&str>, file: Option<&str>| PrinterStatus {
            job_name: subtask.map(str::to_owned),
            gcode_file: file.map(str::to_owned),
            ..PrinterStatus::default()
        };
        assert_eq!(
            reported_key(&status(
                Some("Box-v3-0123abcd"),
                Some("/data/Other.gcode.3mf")
            )),
            Some("Box-v3-0123abcd".to_owned()),
            "subtask_name wins; the file is not a second chance"
        );
        assert_eq!(
            reported_key(&status(None, Some("/data/Box-v3-0123abcd.gcode.3mf"))),
            Some("Box-v3-0123abcd".to_owned())
        );
        assert_eq!(
            reported_key(&status(Some("  "), Some("/data/Box.gcode.3mf"))),
            Some("Box".to_owned())
        );
        assert_eq!(reported_key(&status(None, None)), None);
        assert_ne!(
            reported_key(&status(Some("BOX-V3-0123ABCD"), None)),
            job_key("Box-v3-0123abcd.gcode.3mf"),
            "compared case-sensitively"
        );
    }
}

#[cfg(test)]
mod reported_spool_tests {
    #![allow(clippy::expect_used)]
    use super::*;
    use hotend_printer::status::Rgba;
    use hotend_printer::{AmsUnit, Tray};

    fn x2d() -> hotend_printer::PrinterProfile {
        crate::profiles::printer_layer_profile(crate::profiles::DEFAULT_PRINTER_ID)
            .expect("the default printer")
    }

    fn tray(id: u8, material: &str, colour: [u8; 4]) -> Tray {
        Tray {
            id,
            material: (!material.is_empty()).then(|| material.to_owned()),
            colour: Some(Rgba(colour)),
            ..Tray::default()
        }
    }

    /// Invented reports: the materials map to a family only when they are that family's
    /// own name; the units Hotend cannot name as positions are left out and named.
    #[test]
    fn positions_families_and_what_is_left_out() {
        let profile = x2d();
        let main = profile
            .nozzles()
            .iter()
            .find(|nozzle| nozzle.role == "main")
            .expect("a main nozzle");
        let auxiliary = profile
            .nozzles()
            .iter()
            .find(|nozzle| nozzle.role == "auxiliary")
            .expect("an auxiliary nozzle");
        let ht = profile.family().ams.ht_unit_id_base;
        let ams = vec![
            AmsUnit {
                id: 0,
                nozzle: Some(main.device_extruder),
                trays: vec![
                    tray(0, "PLA", [0x11, 0x22, 0x33, 0xFF]),
                    tray(1, "PLA-CF", [0x44, 0x44, 0x44, 0xFF]),
                    tray(2, "", [0, 0, 0, 0]),
                    tray(3, "petg", [0xAA, 0xBB, 0xCC, 0xFF]),
                ],
                ..AmsUnit::default()
            },
            AmsUnit {
                id: 1,
                nozzle: Some(auxiliary.device_extruder),
                trays: vec![tray(0, "PLA", [0x10, 0x10, 0x10, 0xFF])],
                ..AmsUnit::default()
            },
            AmsUnit {
                id: ht,
                high_temperature: true,
                nozzle: Some(main.device_extruder),
                trays: vec![tray(0, "TPU", [0x20, 0x20, 0x20, 0xFF])],
                ..AmsUnit::default()
            },
        ];
        let external = vec![tray(
            main.external_tray.expect("a main holder").id,
            "TPU-AMS",
            [0xF0, 0xF0, 0xF0, 0xFF],
        )];
        let status = PrinterStatus {
            ams,
            external,
            ams_carried: true,
            ..PrinterStatus::default()
        };
        let (spools, left_out, whole) = reported_spools(&status, &profile);
        assert!(whole);
        let spool =
            |slot: &str, material: Option<&str>, family: Option<&str>, colour: Option<&str>| {
                ReportedSpool {
                    slot: slot.to_owned(),
                    material: material.map(str::to_owned),
                    family: family.map(str::to_owned),
                    colour: colour.map(str::to_owned),
                    // The X2D outside holders are not confirmed yet; the AMS slots are.
                    confirmed: !slot.starts_with("external"),
                }
            };
        assert_eq!(
            spools,
            [
                spool("1", Some("PLA"), Some("PLA"), Some("#112233")),
                spool("2", Some("PLA-CF"), None, Some("#444444")),
                spool("3", None, None, None),
                spool("4", Some("petg"), Some("PETG"), Some("#aabbcc")),
                spool("external_main", Some("TPU-AMS"), None, Some("#f0f0f0")),
            ]
        );
        assert_eq!(left_out, ["AMS 2, not on the main nozzle", "AMS HT 1"]);
    }

    /// Invented partial reports: only what was carried is a position, and the report is whole
    /// only when the AMS list, the trays of the units on the main nozzle and the main holder
    /// were all carried. An empty holder that was reported is empty; one not yet reported is
    /// left out.
    #[test]
    fn not_yet_reported_is_left_out_and_never_empty() {
        let profile = x2d();
        let main = profile
            .nozzles()
            .iter()
            .find(|nozzle| nozzle.role == "main")
            .expect("a main nozzle");
        let holder = main.external_tray.expect("a main holder").id;
        let unit = |trays: Vec<Tray>| AmsUnit {
            id: 0,
            nozzle: Some(main.device_extruder),
            trays,
            ..AmsUnit::default()
        };
        let four = || {
            vec![
                tray(0, "PLA", [0x11, 0x22, 0x33, 0xFF]),
                tray(1, "", [0, 0, 0, 0]),
                tray(2, "", [0, 0, 0, 0]),
                tray(3, "", [0, 0, 0, 0]),
            ]
        };
        let slots = |status: &PrinterStatus| {
            let (spools, _, whole) = reported_spools(status, &profile);
            let named: Vec<String> = spools.into_iter().map(|spool| spool.slot).collect();
            (named, whole)
        };

        // Nothing carried yet.
        assert_eq!(
            slots(&PrinterStatus::default()),
            (Vec::<String>::new(), false)
        );
        // Only the holders: an empty main holder that was reported is named, the AMS is not.
        let holders = PrinterStatus {
            external: vec![tray(holder, "", [0, 0, 0, 0])],
            ..PrinterStatus::default()
        };
        assert_eq!(slots(&holders), (vec!["external_main".to_owned()], false));
        // Only the AMS.
        let ams = PrinterStatus {
            ams: vec![unit(four())],
            ams_carried: true,
            ..PrinterStatus::default()
        };
        assert_eq!(
            slots(&ams),
            (vec!["1".into(), "2".into(), "3".into(), "4".into()], false)
        );
        // Both.
        let both = PrinterStatus {
            ams: vec![unit(four())],
            ams_carried: true,
            external: vec![tray(holder, "TPU", [0x80, 0x80, 0x80, 0xFF])],
            ..PrinterStatus::default()
        };
        assert_eq!(
            slots(&both),
            (
                vec![
                    "1".into(),
                    "2".into(),
                    "3".into(),
                    "4".into(),
                    "external_main".into()
                ],
                true
            )
        );
        // A printer whose list holds no unit, with its holder: whole.
        let no_unit = PrinterStatus {
            ams_carried: true,
            external: vec![tray(holder, "TPU", [0x80, 0x80, 0x80, 0xFF])],
            ..PrinterStatus::default()
        };
        assert_eq!(slots(&no_unit), (vec!["external_main".to_owned()], true));
        // A unit on the main nozzle whose trays are not yet reported, or a unit whose nozzle is
        // not yet reported: not named, and not whole.
        let mut trays_missing = both.clone();
        trays_missing.ams = vec![unit(Vec::new())];
        assert_eq!(
            slots(&trays_missing),
            (vec!["external_main".to_owned()], false)
        );
        let mut nozzle_missing = both.clone();
        nozzle_missing.ams[0].nozzle = None;
        let (spools, left_out, whole) = reported_spools(&nozzle_missing, &profile);
        assert_eq!(spools.len(), 1);
        assert!(left_out.is_empty(), "{left_out:?}");
        assert!(!whole);
    }

    #[test]
    fn a_family_is_its_own_name_only() {
        for (material, family) in [
            ("TPU", Some("TPU")),
            ("tpu", Some("TPU")),
            ("P-L-A", Some("PLA")),
            ("PLA-S", None),
            ("Support for PLA", None),
            ("PETG-CF", None),
            ("PA", None),
        ] {
            assert_eq!(reported_family(material), family, "{material}");
        }
    }
}
