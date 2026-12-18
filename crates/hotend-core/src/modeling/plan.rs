//! Hotend's print settings for a prepared plate: the plan of `hotend-settings`, computed
//! from the plate's measured facts and the person's settings (docs/PRINT_SETTINGS.md,
//! "What the core does with it").
//!
//! Guarantees:
//! - A plan is a pure function of what [`PlanBasis`] holds: the plate facts the engine
//!   measured, the material, the plate type, the one spool, the fitted nozzle size, the
//!   printer data and the proven baseline of this printer, plate and material when the
//!   person recorded one. Nothing else (no clock, no model output) goes into it.
//! - The stored plan (`versions/<n>/prepare/plan/<plate>.json`) is a record. It is never
//!   read back as settings: the core computes the plan again from the basis and compares
//!   the SHA-256; a record that the current settings no longer give is replaced.
//! - Facts are read strictly by `PlateFacts::from_value`; facts that are missing, out of
//!   bounds or do not match the plate's pieces give the blocked plan `facts_invalid`.
//! - A blocked plan carries no settings. It is shown with its code and sentence, and a real
//!   slice of that plate is refused with the same code.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hotend_settings::facts::PlateFacts;
use hotend_settings::inputs::{
    Capabilities, History, PlanInputs, PrinterFacts, PrinterReading, PrinterSpool, Setup, SlotFeed,
    Spool,
};
use hotend_settings::model::{
    Clock, Colour, Family, Field, MaterialId, PlateType, SpoolSlot, Value as Setting,
};
use hotend_settings::{Changes, PrintPlan, RuleBook};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::baseline::{BaselineStore, ProvenBaseline};
use super::fit_evidence::FitEvidence;
use super::{Modeler, ModelingError, Preparation, PrepareOptions};
use crate::engine::Keepout;
use crate::jobs::JobScope;
use crate::settings::Settings;

/// The margin to the edge of the reach for a plate that is printed.
pub const PRINT_MARGIN_MM: f64 = 5.0;
/// The folder below `prepare/` that holds the plan records.
pub(crate) const PLAN_DIR: &str = "plan";
/// The layout version of a [`PlanRecord`].
pub const PLAN_RECORD_SCHEMA: u32 = 1;
const MAX_PLAN_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// The bed limit used for a printer whose profile states none (a printer Hotend slices
/// for but does not drive). A judgment: below every machine limit seen.
const UNKNOWN_BED_LIMIT_C: f64 = 110.0;
/// The largest layer height of a nozzle, as a share of its diameter. Measured for the
/// 0.4 mm nozzle (0.28 mm); the same share for the other sizes is a judgment.
const MAX_LAYER_SHARE: f64 = 0.7;

/// Why a basis gives no inputs.
enum BasisProblem {
    /// The facts are refused: the plan is `facts_invalid`.
    Facts,
    /// A value of the settings or the printer data is not usable.
    Input(String),
}

/// One slot the printer data know, and the nozzle it feeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedRecord {
    pub slot: String,
    pub nozzle_id: u8,
    pub main: bool,
}

/// How old a printer's report may be for a plan to read it: two minutes. A judgment: the
/// printer reports every few seconds while a session runs, so an older report means the
/// session stalled.
pub const READING_MAX_AGE_MS: i64 = 120_000;

/// One spool position the printer reported, as stored with a plan: positions, families and
/// colours only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadSpoolRecord {
    /// `1` to `16`, `external_main` or `external_auxiliary`.
    pub slot: String,
    /// A family token, when the reported material is that family's own.
    pub family: Option<String>,
    /// `#rrggbb`, when reported.
    pub colour: Option<String>,
}

/// What the linked printer reported loaded, as a plan read it (FEED-2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadingRecord {
    /// When the report was taken in, milliseconds since the epoch.
    pub read_at_ms: i64,
    /// The same on the computer's clock, `HH:MM`, as the plan's sentences say it.
    pub at: String,
    pub spools: Vec<ReadSpoolRecord>,
}

impl ReadingRecord {
    /// The reading of `status` for a plan on `printer_id` made at `now_ms`: only from a
    /// session that is connected, follows that printer and reported at most
    /// [`READING_MAX_AGE_MS`] before; `None` otherwise. The time is said in `zone`.
    pub(crate) fn of(
        status: &crate::printing::LanPrinterStatus,
        printer_id: &str,
        now_ms: i64,
        zone: &jiff::tz::TimeZone,
    ) -> Option<Self> {
        if !usable(status, printer_id, now_ms) {
            return None;
        }
        let read_at_ms = status.received_at_ms?;
        let at = jiff::Timestamp::from_millisecond(read_at_ms).ok()?;
        let at = zone.to_datetime(at).strftime("%H:%M").to_string();
        Some(Self {
            read_at_ms,
            at,
            spools: status
                .spools
                .iter()
                .map(|spool| ReadSpoolRecord {
                    slot: spool.slot.clone(),
                    family: spool.family.clone(),
                    colour: spool.colour.clone(),
                })
                .collect(),
        })
    }

    /// The reading for a plan under `settings`: [`Self::of`], unless the person chose the
    /// stored position while the printer reported there what it reports now
    /// (`spool.seen_when_chosen`): their choice is then newer than the last change of the
    /// report for that position and wins, and the plan reads nothing.
    pub(crate) fn for_settings(
        settings: &Settings,
        status: &crate::printing::LanPrinterStatus,
        now_ms: i64,
        zone: &jiff::tz::TimeZone,
    ) -> Option<Self> {
        let record = Self::of(status, &settings.printer_id, now_ms, zone)?;
        let chosen_stands = settings.spool.seen_when_chosen.as_ref()
            == Some(&seen_at(status, &settings.spool.slot));
        (!chosen_stands).then_some(record)
    }

    /// The rules' input. A position, family or colour the rules do not take is left out.
    fn to_input(&self) -> Option<PrinterReading> {
        let at = Clock::parse(&self.at)?;
        let spools = self
            .spools
            .iter()
            .filter_map(|spool| {
                Some(PrinterSpool {
                    slot: SpoolSlot::parse(&spool.slot)?,
                    family: spool.family.as_deref().and_then(Family::from_token),
                    colour: spool.colour.as_deref().and_then(Colour::parse),
                })
            })
            .collect();
        PrinterReading::new(at, spools).ok()
    }
}

/// The printer's reading a slice was made with: its record's `reading`, `None` for none or
/// for one this build cannot read.
pub fn slice_reading(job: &Value) -> Option<ReadingRecord> {
    job.get("reading")
        .filter(|reading| !reading.is_null())
        .and_then(|reading| serde_json::from_value(reading.clone()).ok())
}

/// Whether a plan may read `status` for `printer_id` at `now_ms`: a connected session that has
/// not ended, of that printer, whose report was taken in at most [`READING_MAX_AGE_MS`]
/// before.
pub(crate) fn usable(
    status: &crate::printing::LanPrinterStatus,
    printer_id: &str,
    now_ms: i64,
) -> bool {
    status.connected
        && status.ended.is_none()
        && status.spools_whole
        && status.printer_id == printer_id
        && status
            .received_at_ms
            .and_then(|at| now_ms.checked_sub(at))
            .is_some_and(|age| (0..=READING_MAX_AGE_MS).contains(&age))
}

/// What `status` reports at the spool position `slot`; empty for a position it does not name.
pub(crate) fn seen_at(
    status: &crate::printing::LanPrinterStatus,
    slot: &str,
) -> crate::settings::SeenSpool {
    status
        .spools
        .iter()
        .find(|spool| spool.slot == slot)
        .map(|spool| crate::settings::SeenSpool {
            material: spool.material.clone(),
            colour: spool.colour.clone(),
        })
        .unwrap_or_default()
}

/// What the settings keep of the printer's report when they are saved: what it reported at
/// the new position when the person changed it (from a report a plan could read, else
/// nothing). A choice stays fresh only for the same printer, material and position.
pub(crate) fn seen_when_chosen(
    current: &Settings,
    next: &Settings,
    status: Option<&crate::printing::LanPrinterStatus>,
    now_ms: i64,
) -> Option<crate::settings::SeenSpool> {
    if next.spool.slot == current.spool.slot {
        if next.printer_id != current.printer_id
            || next.material.id != current.material.id
            || next.material.family != current.material.family
        {
            return None;
        }
        return current.spool.seen_when_chosen.clone();
    }
    status
        .filter(|status| usable(status, &next.printer_id, now_ms))
        .map(|status| seen_at(status, &next.spool.slot))
}

/// The reading a slice made with `sliced` is checked with (FEED-2). The slice record decides:
/// a slice made without a reading (its `reading` `null` or absent: made while no report could
/// be read, or by a build before readings) is checked without one, whatever the printer
/// reports now. A slice made with one is checked with what a plan made now reads (none while
/// the person's choice wins), at the time of the slice's reading; with no report a plan could
/// read now, with the slice's own reading.
pub(crate) fn checked_reading(
    settings: &Settings,
    status: Option<&crate::printing::LanPrinterStatus>,
    sliced: Option<&ReadingRecord>,
    now_ms: i64,
    zone: &jiff::tz::TimeZone,
) -> Option<ReadingRecord> {
    let sliced = sliced?;
    let Some(status) = status.filter(|status| usable(status, &settings.printer_id, now_ms)) else {
        return Some(sliced.clone());
    };
    let mut now = ReadingRecord::for_settings(settings, status, now_ms, zone)?;
    now.read_at_ms = sliced.read_at_ms;
    now.at = sliced.at.clone();
    Some(now)
}

/// Everything a plan is computed from, as stored with it. Gauge dimensions are advisory
/// evidence in the view. Only a signature of the actual settings used to print the gauge
/// could change the first layer, and the gauge export does not record one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanBasis {
    /// The plate facts as the engine sent them (`plates[].facts`).
    pub facts: Value,
    /// How many pieces the plate holds; the facts must name exactly as many.
    pub pieces: usize,
    pub material_id: String,
    /// Hotend's id of the plate on the bed; `None` until the person says.
    pub plate_type: Option<String>,
    pub spool_slot: String,
    pub spool_colour: String,
    /// Whether the person set the colour (otherwise it is assumed).
    pub spool_colour_set: bool,
    pub spool_silk: bool,
    pub nozzle_diameter_mm: f64,
    /// Whether the person set the nozzle size (otherwise 0.4 mm is assumed).
    pub nozzle_size_set: bool,
    pub printer_id: String,
    pub max_layer_height_mm: f64,
    pub bed_limit_c: i64,
    /// The highest first-layer bed temperature at which the plate's start routine was
    /// measured (printer data, `z_trim_first_layer_bed_max_c`); `None` when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_layer_bed_measured_max_c: Option<i64>,
    /// The highest height at which the printer's start routine was measured without the
    /// commands for tall parts that Hotend does not pass (`[printer.start_routine]
    /// clear_up_to_mm`); a taller plate is blocked. Absent when the printer data have none,
    /// and then left out of the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tall_clear_up_to_mm: Option<f64>,
    /// The same per first layer height, `[first layer, clear]` in mm, every measurement of
    /// the printer data (`[printer.start_routine]` and its `other_first_layer`): the plan
    /// takes the one for its first layer, and for a first layer never measured the lowest.
    /// Left out of the record when empty (records made before it hold the single height).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tall_clear_by_first_layer: Vec<[f64; 2]>,
    pub feeds: Vec<FeedRecord>,
    /// The proven baseline of this printer, plate and material; absent when none is
    /// recorded (and then left out of the record, as before baselines existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<ProvenBaseline>,
    /// The floor of the sticking level that the person's reports of prints on this printer,
    /// plate and material give (`crate::outcomes::history_of`); absent without one (and then
    /// left out of the record, as before history was an input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryRecord>,
    /// The plate's layout kept less room than the preparation asked for: a supported piece
    /// laid out alone with its brim's room only. The plan then says so in its own note
    /// (`supports_room_short`); left out of the record when false, as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_room_short: bool,
    /// What the linked printer reported loaded, when the plan read it (FEED-2); left out of
    /// the record without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<ReadingRecord>,
}

impl PlanBasis {
    /// The basis of a plate's facts under the current settings.
    pub fn new(settings: &Settings, facts: Value, pieces: usize) -> Self {
        let nozzle_diameter_mm = crate::profiles::fitted_nozzle_diameter(settings);
        let (bed_limit_c, feeds) = printer_data(settings);
        let first_layer_bed_measured_max_c = first_layer_bed_measured_max_c(settings);
        let tall_clear_up_to_mm = tall_clear_up_to_mm(settings);
        let tall_clear_by_first_layer = tall_clear_by_first_layer(settings);
        Self {
            facts,
            pieces,
            material_id: settings.material.id.clone(),
            plate_type: settings.plate_type.clone(),
            spool_slot: settings.spool.slot.clone(),
            spool_colour: settings.spool.colour_or_assumed().to_owned(),
            spool_colour_set: settings.spool.colour.is_some(),
            spool_silk: settings.spool.silk,
            nozzle_diameter_mm,
            nozzle_size_set: settings.nozzle_diameter_mm.is_some(),
            printer_id: settings.printer_id.clone(),
            max_layer_height_mm: ((nozzle_diameter_mm * MAX_LAYER_SHARE) * 100.0).round() / 100.0,
            bed_limit_c,
            first_layer_bed_measured_max_c,
            tall_clear_up_to_mm,
            tall_clear_by_first_layer,
            feeds,
            baseline: None,
            history: None,
            supports_room_short: false,
            reading: None,
        }
    }

    /// The same basis with the proven baseline and the print history of its printer, plate
    /// and material.
    pub fn with_proven(self, proven: Proven) -> Self {
        let mut basis = self.with_baseline(proven.baseline);
        basis.history = proven.history;
        basis.reading = proven.reading;
        basis
    }

    /// See [`Self::supports_room_short`].
    pub fn with_supports_room_short(mut self, short: bool) -> Self {
        self.supports_room_short = short;
        self
    }

    /// The same basis with the proven baseline of its printer, plate and material.
    pub fn with_baseline(mut self, baseline: Option<ProvenBaseline>) -> Self {
        self.baseline = baseline;
        self
    }

    /// The inputs of the rules. The facts are read strictly here.
    fn inputs(&self, plate_type: Option<PlateType>) -> Result<PlanInputs, BasisProblem> {
        let facts = PlateFacts::from_value(self.facts.clone()).map_err(|_| BasisProblem::Facts)?;
        if facts.pieces().len() != self.pieces {
            return Err(BasisProblem::Facts);
        }
        let input = |what: &str| BasisProblem::Input(format!("the {what} cannot be planned with"));
        let material = MaterialId::parse(&self.material_id).ok_or_else(|| input("material id"))?;
        let slot = SpoolSlot::parse(&self.spool_slot).ok_or_else(|| input("spool slot"))?;
        let colour = Colour::parse(&self.spool_colour).ok_or_else(|| input("spool colour"))?;
        let spool = Spool {
            slot,
            material_id: material.clone(),
            family: facts.family(),
            colour,
            silk: self.spool_silk,
        };
        let setup = Setup::new(plate_type, vec![spool])
            .map_err(|error| BasisProblem::Input(error.to_string()))?;
        let mut feeds = Vec::new();
        for feed in &self.feeds {
            feeds.push(SlotFeed {
                slot: SpoolSlot::parse(&feed.slot).ok_or_else(|| input("printer's slot list"))?,
                nozzle_id: feed.nozzle_id,
                main: feed.main,
            });
        }
        let mut printer = PrinterFacts::new(
            self.nozzle_diameter_mm,
            self.max_layer_height_mm,
            self.bed_limit_c,
            feeds,
        )
        .map_err(|error| BasisProblem::Input(error.to_string()))?;
        if let Some(bed) = self.first_layer_bed_measured_max_c {
            printer = printer
                .with_first_layer_bed_measured_max_c(bed)
                .map_err(|error| BasisProblem::Input(error.to_string()))?;
        }
        if self.tall_clear_by_first_layer.is_empty() {
            if let Some(height) = self.tall_clear_up_to_mm {
                printer = printer
                    .with_tall_clear_up_to_mm(height)
                    .map_err(|error| BasisProblem::Input(error.to_string()))?;
            }
        } else {
            for [first_layer, height] in &self.tall_clear_by_first_layer {
                printer = printer
                    .with_tall_clear_for_first_layer(*first_layer, *height)
                    .map_err(|error| BasisProblem::Input(error.to_string()))?;
            }
        }
        let baseline = match &self.baseline {
            Some(entry) => Some(
                entry
                    .to_input()
                    .map_err(|error| BasisProblem::Input(error.to_string()))?,
            ),
            None => None,
        };
        Ok(PlanInputs {
            facts,
            material,
            setup,
            spool_choice: None,
            reading: self.reading.as_ref().and_then(ReadingRecord::to_input),
            printer,
            history: match &self.history {
                Some(record) => History::new(record.min_level, None)
                    .map_err(|error| BasisProblem::Input(error.to_string()))?,
                None => History::default(),
            },
            // Dimensional measurements and a verified slicer signature are distinct.
            calibration: None,
            gauge: false,
            intent: None,
            level: None,
            changes: Changes::none(),
            // The core knows no slicer: no optional token is offered as verified. The rules
            // then keep the verified defaults (outer brim, grid, aligned seam, tree support).
            capabilities: Capabilities::none(),
            baseline,
        })
    }

    /// The plate type of the settings, when it is one of the plan's tokens. Another id is
    /// treated as not chosen: the plan then asks which plate is on the bed.
    fn plate_type(&self) -> Option<PlateType> {
        self.plate_type.as_deref().and_then(PlateType::from_token)
    }

    /// Computes the plan and its hash.
    pub fn plan(&self) -> Result<ComputedPlan, ModelingError> {
        self.plan_with(self.plate_type())
    }

    fn plan_with(&self, plate_type: Option<PlateType>) -> Result<ComputedPlan, ModelingError> {
        let book = RuleBook::builtin().map_err(defect)?;
        let mut plan = match self.inputs(plate_type) {
            Ok(inputs) => book.plan(&inputs).map_err(defect)?,
            Err(BasisProblem::Facts) => book.refused_facts().map_err(defect)?,
            Err(BasisProblem::Input(message)) => return Err(ModelingError::Invalid(message)),
        };
        if self.supports_room_short {
            book.mark_supports_room_short(&mut plan).map_err(defect)?;
        }
        let sha256 = plan.sha256().map_err(defect)?;
        Ok(ComputedPlan { plan, sha256 })
    }

    /// The room every piece needs round it for its brim: the widest brim the rules give the
    /// pieces of these facts, plus 1 mm; 0 without a brim. While the plan is blocked by a
    /// question the brim rules (which read only the geometry and the material) are run with
    /// each plate type in turn; `None` when none gives a plan.
    pub fn clearance_mm(&self) -> Result<Option<f64>, ModelingError> {
        Ok(self.room_mm()?.map(Room::total))
    }

    /// [`Self::clearance_mm`] in its two parts: the brim's room and the supports' room.
    pub fn room_mm(&self) -> Result<Option<Room>, ModelingError> {
        Ok(match self.first_unblocked()? {
            FirstPlan::Planned { computed, .. } => Some(required_room(&computed.plan)),
            FirstPlan::FactsInvalid | FirstPlan::AllBlocked => None,
        })
    }

    /// The plan of the settings' plate type, or, while that is blocked, of the first plate
    /// type of [`PLATE_TYPES_TRIED`] that gives a plan. The one place that order is walked:
    /// the room of a layout and the build's verdict both come from here.
    pub(crate) fn first_unblocked(&self) -> Result<FirstPlan, ModelingError> {
        let chosen = self.plate_type();
        for plate_type in std::iter::once(chosen).chain(PLATE_TYPES_TRIED.map(Some)) {
            let computed = self.plan_with(plate_type)?;
            match computed.plan.blocked.as_ref().map(|blocked| blocked.code) {
                None => {
                    return Ok(FirstPlan::Planned {
                        plate_type,
                        computed: Box::new(computed),
                    });
                }
                Some("facts_invalid") => return Ok(FirstPlan::FactsInvalid),
                Some(_) => {}
            }
        }
        Ok(FirstPlan::AllBlocked)
    }

    /// The plan on one plate type, whatever the settings say.
    pub(crate) fn plan_on(
        &self,
        plate_type: Option<PlateType>,
    ) -> Result<ComputedPlan, ModelingError> {
        self.plan_with(plate_type)
    }

    /// The plate type of the settings, as the plan reads it.
    pub(crate) fn chosen_plate_type(&self) -> Option<PlateType> {
        self.plate_type()
    }
}

/// The plate types tried, in order, while the settings' own gives no plan.
pub(crate) const PLATE_TYPES_TRIED: [PlateType; 4] = [
    PlateType::TexturedPei,
    PlateType::HighTemp,
    PlateType::Cool,
    PlateType::Engineering,
];

/// What [`PlanBasis::first_unblocked`] found.
#[derive(Debug)]
pub(crate) enum FirstPlan {
    /// A plan on `plate_type`.
    Planned {
        plate_type: Option<PlateType>,
        computed: Box<ComputedPlan>,
    },
    /// The facts are refused, whatever the plate.
    FactsInvalid,
    /// Every plate type tried gives a blocked plan.
    AllBlocked,
}

fn defect(error: impl std::fmt::Display) -> ModelingError {
    ModelingError::Invalid(format!(
        "Hotend's print settings could not be worked out ({error}); this is a fault of \
         Hotend, not of the model"
    ))
}

/// The room a plan needs round every piece, in mm: for its brim, and for its supports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// The brim's width plus 1 mm; 0 without a brim.
    pub brim_mm: f64,
    /// `[supports] reach_mm` with supports on; 0 with supports off.
    pub supports_mm: f64,
}

impl Room {
    /// The clearance the layout keeps round every piece: both together.
    pub fn total(self) -> f64 {
        self.brim_mm + self.supports_mm
    }
}

/// The room a plan needs round every piece, in mm: its brim's width plus 1 mm (0 without a
/// brim), plus the room supports need when they are on.
pub fn required_clearance(plan: &PrintPlan) -> f64 {
    required_room(plan).total()
}

/// [`required_clearance`] in its two parts.
pub fn required_room(plan: &PrintPlan) -> Room {
    let kind = plan.value(Field::BrimKind).and_then(|value| value.token());
    let width = plan
        .value(Field::BrimWidth)
        .and_then(|value| value.whole())
        .unwrap_or(0);
    let brim = if kind.is_none_or(|kind| kind == "none") || width <= 0 {
        0.0
    } else {
        width as f64 + 1.0
    };
    // With supports on, the room supports need is added (`[supports] reach_mm` of the rule
    // data). The layout grows every piece's footprint by the clearance on every side, so
    // one number keeps it from the reach edge and every keep-out zone (reach_mm) and from
    // every other piece (twice it).
    let supports = plan.value(Field::SupportsEnabled) == Some(hotend_settings::Value::Flag(true));
    Room {
        brim_mm: brim,
        supports_mm: if supports {
            support_room_from(
                hotend_settings::RuleBook::builtin().map(|book| book.data().supports.reach_mm),
            )
        } else {
            0.0
        },
    }
}

/// The room supports need beside a piece, from `[supports] reach_mm` as read from the rule
/// data. When it cannot be read, the largest room the data may give: never less room than
/// the data would ask for, never 0.
fn support_room_from<E>(read: Result<f64, E>) -> f64 {
    read.unwrap_or(hotend_settings::ruledata::SUPPORT_REACH_MAX_MM)
}

/// The printer data the plan needs: the bed limit (the lowest of the plate's, the
/// machine's and the filament family's) and the slots with the nozzle each feeds. The AMS
/// slots feed the main nozzle in version 1 (rule NOZ-1); the outside holders feed the
/// nozzle the printer data name for them.
/// The highest first-layer bed temperature at which the printer data measured the start
/// routine of the settings' plate (`z_trim_first_layer_bed_max_c`), when they have one.
/// The highest height at which the printer's start routine was measured without the
/// commands for tall parts that Hotend does not pass (`[printer.start_routine]
/// clear_up_to_mm`), when the data have it.
pub(crate) fn tall_clear_up_to_mm(settings: &Settings) -> Option<f64> {
    crate::profiles::printer_layer_profile(&settings.printer_id)?
        .start_routine()
        .map(|routine| routine.clear_up_to_mm)
}

/// Every clear height of the printer data with the first layer height it was measured with,
/// `[first layer, clear]`; empty when the data have none.
pub(crate) fn tall_clear_by_first_layer(settings: &Settings) -> Vec<[f64; 2]> {
    crate::profiles::printer_layer_profile(&settings.printer_id)
        .and_then(|layer| layer.start_routine().cloned())
        .map(|routine| {
            routine
                .clear_heights()
                .into_iter()
                .map(|(first, clear)| [first, clear])
                .collect()
        })
        .unwrap_or_default()
}

fn first_layer_bed_measured_max_c(settings: &Settings) -> Option<i64> {
    let layer = crate::profiles::printer_layer_profile(&settings.printer_id)?;
    let plate = layer.plate_by_id(settings.plate_type.as_deref()?)?;
    plate
        .z_trim_first_layer_bed_max_c
        .filter(|bed| bed.is_finite())
        .map(|bed| bed.floor() as i64)
}

fn printer_data(settings: &Settings) -> (i64, Vec<FeedRecord>) {
    let mut feeds = Vec::new();
    let Some(layer) = crate::profiles::printer_layer_profile(&settings.printer_id) else {
        if let Some(profile) = crate::profiles::printer_profile(&settings.printer_id)
            && let Some(main) = profile.main_nozzle()
            && let Ok(id) = u8::try_from(main.id)
        {
            feeds.push(FeedRecord {
                slot: SpoolSlot::ExternalMain.to_string(),
                nozzle_id: id,
                main: true,
            });
        }
        return (UNKNOWN_BED_LIMIT_C as i64, feeds);
    };
    let mut limit = layer.limits().bed_max_c;
    if let Some(plate) = settings
        .plate_type
        .as_deref()
        .and_then(|id| layer.plate_by_id(id))
    {
        limit = limit.min(plate.bed_max_c);
    }
    if let Some(filament) = layer.filament_limits(&settings.material.family) {
        limit = limit.min(filament.bed_max_c);
    }
    let main = layer
        .nozzles()
        .iter()
        .find(|nozzle| nozzle.role == "main")
        .or(layer.nozzles().first());
    if let Some(main) = main {
        for number in 1..=SpoolSlot::MAX_AMS {
            feeds.push(FeedRecord {
                slot: number.to_string(),
                nozzle_id: main.device_extruder,
                main: true,
            });
        }
    }
    for nozzle in layer.nozzles() {
        if nozzle.external_tray.is_none() {
            continue;
        }
        let slot = match nozzle.role.as_str() {
            "main" => SpoolSlot::ExternalMain,
            "auxiliary" => SpoolSlot::ExternalAuxiliary,
            _ => continue,
        };
        feeds.push(FeedRecord {
            slot: slot.to_string(),
            nozzle_id: nozzle.device_extruder,
            main: nozzle.role == "main",
        });
    }
    (limit.floor() as i64, feeds)
}

/// The keep-out zones of the printer in the settings, as the engine takes them.
pub fn keepouts(printer_id: &str) -> Vec<Keepout> {
    crate::profiles::printer_layer_profile(printer_id)
        .map(|profile| {
            profile
                .keepouts()
                .iter()
                .map(|zone| Keepout {
                    id: zone.id.clone(),
                    min: [zone.x[0], zone.y[0]],
                    max: [zone.x[1], zone.y[1]],
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The floor of the sticking level the print history gives, as a plan basis holds it: only
/// what the rules read, so a report that leaves the floor where it was changes no plan. How
/// many reports raise it and the newest day are read from the history when a view is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRecord {
    /// The floor, 1 to 3.
    pub min_level: u8,
}

impl HistoryRecord {
    /// The record of a floor above 0; `None` for none.
    pub fn of(min_level: u8) -> Option<Self> {
        (min_level > 0).then_some(Self { min_level })
    }
}

/// What a plan takes besides the settings: from earlier prints on its printer, plate and
/// material the proven baseline and the floor of the print history, and what the linked
/// printer reported loaded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proven {
    /// Current dimensional readings for display only, outside the settings hash.
    fit: Option<FitEvidence>,
    pub baseline: Option<ProvenBaseline>,
    pub history: Option<HistoryRecord>,
    pub reading: Option<ReadingRecord>,
}

/// A plan with its hash.
#[derive(Debug, Clone)]
pub struct ComputedPlan {
    pub plan: PrintPlan,
    pub sha256: String,
}

/// The stored plan of one plate: `versions/<n>/prepare/plan/<plate>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRecord {
    pub schema: u32,
    pub project_id: String,
    pub version: u32,
    pub plate: u32,
    /// SHA-256 of the plan's canonical JSON.
    pub sha256: String,
    pub basis: PlanBasis,
    /// The plan as `hotend-settings` serializes it: settings values, decisions with their
    /// sentences, the checklist and the data revisions. A record only.
    pub plan: Value,
    pub created_at_ms: i64,
}

impl PlanRecord {
    fn new(
        project_id: &str,
        version: u32,
        plate: u32,
        basis: PlanBasis,
        computed: &ComputedPlan,
    ) -> Self {
        Self {
            schema: PLAN_RECORD_SCHEMA,
            project_id: project_id.to_owned(),
            version,
            plate,
            sha256: computed.sha256.clone(),
            basis,
            plan: serde_json::to_value(&computed.plan).unwrap_or(Value::Null),
            created_at_ms: crate::util::now_ms(),
        }
    }
}

/// The path of a plate's plan record inside a preparation folder.
pub(crate) fn record_path(prepare_dir: &Path, plate: u32) -> PathBuf {
    prepare_dir.join(PLAN_DIR).join(format!("{plate}.json"))
}

/// Writes a record next to its final place and renames it there.
pub(crate) fn write_record(path: &Path, record: &PlanRecord) -> Result<(), ModelingError> {
    let io = |source: std::io::Error| ModelingError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| io(std::io::Error::other(e)))?;
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, bytes).map_err(io)?;
    std::fs::rename(&temporary, path).map_err(io)
}

/// The stored record, when it is a plain file of a sane size that parses.
fn read_record(path: &Path) -> Option<PlanRecord> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_PLAN_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The plan of one plate of a preparation under the current settings, with what it was
/// computed from.
#[derive(Debug, Clone)]
pub struct PlatePlan {
    fit: Option<FitEvidence>,
    pub plate: u32,
    pub computed: ComputedPlan,
    pub basis: PlanBasis,
}

impl PlatePlan {
    /// The plan of `plate` of `preparation` under `settings`, with the proven baseline of
    /// the settings' printer, plate and material (see [`Modeler::baseline_for`]). The facts
    /// are the ones the engine stated for that plate; a preparation without them (made
    /// before the print settings) gives `facts_invalid`.
    pub fn of(
        preparation: &Preparation,
        plate: u32,
        settings: &Settings,
        mut proven: Proven,
    ) -> Result<Self, ModelingError> {
        let layout = preparation
            .plates
            .iter()
            .find(|candidate| candidate.index == plate);
        let (facts, pieces) = layout.map_or((Value::Null, 0), |layout| {
            (
                layout.facts.clone().unwrap_or(Value::Null),
                layout.items.len(),
            )
        });
        // A plate laid out with less room than the preparation asked for holds a supported
        // piece laid out alone with its brim's room only (the engine's layout record).
        let short = layout
            .and_then(|layout| layout.layout.as_ref())
            .zip(preparation.clearance_mm)
            .is_some_and(|(layout, asked)| layout.clearance + 1e-9 < asked);
        let fit = proven.fit.take();
        let basis = PlanBasis::new(settings, facts, pieces)
            .with_proven(proven)
            .with_supports_room_short(short);
        let computed = basis.plan()?;
        Ok(Self {
            fit,
            plate,
            computed,
            basis,
        })
    }

    /// Surface a dimensioned fit at risk only when both the facts and the relevant
    /// measurement are available. These warnings never change the stored settings.
    pub(crate) fn fit_warning(&self) -> Option<(&'static str, String)> {
        let facts = self.computed.plan.facts.as_ref()?;
        Some(("fit_on_first_layer", self.fit.as_ref()?.bed_warning(facts)?))
    }

    /// Compare the *planned* AMS position to a fresh, complete report. Even a slice
    /// made offline can now warn before hand-off. The plan and its identity stay fixed,
    /// and this never silently remaps a spool. Outside holders have their own review.
    pub(crate) fn spool_warning(
        &self,
        status: &crate::printing::LanPrinterStatus,
        now_ms: i64,
    ) -> Option<(&'static str, String)> {
        if !usable(status, &self.basis.printer_id, now_ms) {
            return None;
        }
        let filament = self.computed.plan.settings.as_ref()?.filaments().first()?;
        let SpoolSlot::Ams(number) = filament.spool else {
            return None;
        };
        let slot = filament.spool.to_string();
        let reported = status.spools.iter().find(|spool| spool.slot == slot);
        let observation = match reported {
            Some(spool) if !spool.confirmed => return None,
            Some(spool) => match spool.family.as_deref().and_then(Family::from_token) {
                Some(family) if family == filament.family => return None,
                Some(family) => format!("reports {family} there"),
                None if spool.material.is_none() => "reports that slot empty".to_owned(),
                None => "reports a material Hotend cannot identify there".to_owned(),
            },
            None => "did not report that slot".to_owned(),
        };
        Some((
            "check_ams_material",
            format!(
                "This slice uses {} in AMS slot {number}. The printer {observation}. Check the loaded material and slot before printing.",
                filament.family
            ),
        ))
    }

    /// The plan's code and sentence when it is blocked. Facts that are refused name the
    /// material as the settings state it and the command that takes its family from the
    /// slicer's table, since a family that is not the material's is one way to get there.
    pub fn blocked(&self) -> Option<PlanNotice> {
        self.computed
            .plan
            .blocked
            .as_ref()
            .map(|notice| PlanNotice {
                code: notice.code.to_owned(),
                sentence: if notice.code == "facts_invalid" {
                    format!(
                        "{} The settings name the material `{}` as {}; if that is not its \
                         family, choose the material again in Settings (`hotend settings set \
                         --material {}`): its family then comes from the slicer's table, and the \
                         version is prepared again.",
                        notice.sentence,
                        self.basis.material_id,
                        self.basis
                            .facts
                            .get("family")
                            .and_then(Value::as_str)
                            .unwrap_or("no family"),
                        self.basis.material_id
                    )
                } else {
                    notice.sentence.clone()
                },
            })
    }

    /// Makes sure the stored record is the plan of the current settings: a record that
    /// another basis gave, or that its own basis no longer reproduces (other rule data), is
    /// replaced. Returns whether the record was written.
    pub fn store(&self, preparation: &Preparation) -> Result<bool, ModelingError> {
        let path = record_path(&preparation.dir, self.plate);
        if let Some(record) = read_record(&path)
            && record.sha256 == self.computed.sha256
            && record.basis == self.basis
            && record.project_id == preparation.project_id
            && record.version == preparation.version
            && record.plate == self.plate
        {
            return Ok(false);
        }
        let record = PlanRecord::new(
            &preparation.project_id,
            preparation.version,
            self.plate,
            self.basis.clone(),
            &self.computed,
        );
        write_record(&path, &record)?;
        Ok(true)
    }

    /// The plan as the window and the command line show it. `history_reason` is the floor's
    /// reason in fixed words, read from the print history now
    /// ([`Modeler::history_reason`]); without it a floor is named in its short form.
    pub fn view(&self, preparation: &Preparation, history_reason: Option<&str>) -> PrintPlanView {
        PrintPlanView::new(preparation, self, history_reason)
    }
}

/// Recomputes a stored record from its own basis and says whether it gives the hash it
/// states: `Some(true)` when it does, `Some(false)` when not (the rule data changed, or the
/// file was altered), `None` when there is no readable record.
pub fn verify_record(prepare_dir: &Path, plate: u32) -> Result<Option<bool>, ModelingError> {
    let Some(record) = read_record(&record_path(prepare_dir, plate)) else {
        return Ok(None);
    };
    Ok(Some(record.basis.plan()?.sha256 == record.sha256))
}

impl Modeler {
    /// The preparation of a version that a plan and a slice can be made from: the stored
    /// one when it was made for the printer, the material and the keep-out zones in the
    /// settings, in two passes; otherwise the version is laid out again with the options
    /// of the earlier preparation.
    ///
    /// With `test_piece` the same, for the preparation of that test piece of the version.
    pub async fn prepared_for_print(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        test_piece: Option<&str>,
    ) -> Result<Preparation, ModelingError> {
        let settings = self.settings()?;
        match self.preparation_of(project_id, number, test_piece)? {
            // A layout without the thumbnails the previews need now (or drawn in another
            // colour) is laid out again too: it is the layout job that draws them.
            Some(found)
                // Reconsider an empty layout, including ones saved by a planner that
                // could only turn a part 90 degrees. Keep the original user options.
                if !found.plates.is_empty() && found.is_current_for(&settings) && found.has_thumbnails_for(&settings) =>
            {
                Ok(found)
            }
            stale => {
                let options = stale.map_or_else(
                    || PrepareOptions {
                        test_piece: test_piece.map(str::to_owned),
                        ..PrepareOptions::default()
                    },
                    |found| found.options,
                );
                self.prepare(scope, project_id, Some(number), options).await
            }
        }
    }

    /// The proven baselines of this data folder.
    pub fn baselines(&self) -> BaselineStore {
        BaselineStore::new(self.data.root())
    }

    /// The proven baseline of the printer, plate and material in `settings`; `None` while no
    /// plate is chosen or none is recorded. A baseline file that cannot be checked is an
    /// error: a plan is not made less careful because the file broke.
    pub fn baseline_for(
        &self,
        settings: &Settings,
    ) -> Result<Option<ProvenBaseline>, ModelingError> {
        let Some(plate) = settings.plate_type.as_deref() else {
            return Ok(None);
        };
        self.baselines()
            .find(&settings.printer_id, plate, &settings.material.id)
    }

    /// The reason of the print history's floor for the printer, plate and material in the
    /// settings, in fixed words ([`crate::outcomes::PrintHistory::reason`]); `None` without a
    /// floor, without a chosen plate, or when the history cannot be read.
    pub fn history_reason(&self) -> Option<String> {
        let settings = self.settings().ok()?;
        let plate = settings.plate_type.as_deref()?;
        crate::outcomes::history_of(
            &self.store,
            &settings.printer_id,
            plate,
            &settings.material.id,
        )
        .ok()?
        .reason()
    }

    /// The proven baseline and the print history of the printer, plate and material in
    /// `settings` ([`Self::baseline_for`], [`crate::outcomes::history_of`]); neither while no
    /// plate is chosen.
    pub fn proven_for(&self, settings: &Settings) -> Result<Proven, ModelingError> {
        let baseline = self.baseline_for(settings)?;
        let history = match settings.plate_type.as_deref() {
            Some(plate) => HistoryRecord::of(crate::outcomes::floor_of(
                &self.store,
                &settings.printer_id,
                plate,
                &settings.material.id,
            )?),
            None => None,
        };
        let fit = self.calibration_for(settings).ok().and_then(|record| {
            let table = record.table.as_ref()?;
            FitEvidence::matching(
                settings,
                &crate::profiles::printer_profile(&settings.printer_id)?,
                table,
            )
        });
        Ok(Proven {
            fit,
            baseline,
            history,
            reading: self.reading_for(settings),
        })
    }

    /// What the linked printer reported loaded, for a plan under `settings` made now
    /// ([`ReadingRecord::for_settings`]).
    pub(crate) fn reading_for(&self, settings: &Settings) -> Option<ReadingRecord> {
        let status = self.printer_status()?;
        let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
        ReadingRecord::for_settings(settings, &status, crate::util::now_ms(), &zone)
    }

    /// The plan of one plate of a preparation under the current settings and proven
    /// baseline, without touching the stored record.
    pub fn current_plate_plan(
        &self,
        preparation: &Preparation,
        plate: u32,
    ) -> Result<PlatePlan, ModelingError> {
        let settings = self.settings()?;
        let proven = self.proven_for(&settings)?;
        PlatePlan::of(preparation, plate, &settings, proven)
    }

    /// The plan of one plate as a slice of it is checked against: [`Self::current_plate_plan`]
    /// with the spools the printer reports now, said with the time of the reading the slice
    /// was made with (`sliced`, the slice record's `reading`; none for `null`). Only the time
    /// of a newer report does not make the slice another plan; a spool that moved, a choice
    /// that now wins over the report, the settings, the baseline and the rule data do. With
    /// no report a plan could read now, the slice's own reading stands. The reading is the
    /// slice's own: the plate's plan record may be written again in between (another slice,
    /// the editable project, a new layout).
    pub fn sliced_plate_plan(
        &self,
        preparation: &Preparation,
        plate: u32,
        sliced: Option<&ReadingRecord>,
    ) -> Result<PlatePlan, ModelingError> {
        let settings = self.settings()?;
        let mut proven = self.proven_for(&settings)?;
        proven.reading = self.checked_reading(&settings, sliced);
        PlatePlan::of(preparation, plate, &settings, proven)
    }

    /// The reading a slice is checked with: [`checked_reading`] with the printer's latest
    /// status.
    fn checked_reading(
        &self,
        settings: &Settings,
        sliced: Option<&ReadingRecord>,
    ) -> Option<ReadingRecord> {
        let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
        checked_reading(
            settings,
            self.printer_status().as_ref(),
            sliced,
            crate::util::now_ms(),
            &zone,
        )
    }

    /// [`Self::plate_plan`], recorded in the timeline as a `plan` step of `run_id`.
    pub fn plate_plan_timed(
        &self,
        run_id: Option<&str>,
        preparation: &Preparation,
        plate: u32,
    ) -> Result<PlatePlan, ModelingError> {
        let started = std::time::Instant::now();
        let plate_plan = self.plate_plan(preparation, plate);
        self.store.timeline_record(
            crate::store::Step::new(
                &preparation.project_id,
                crate::store::StepKind::Plan,
                "plan",
                started.elapsed(),
            )
            .run(run_id)
            .version(Some(preparation.version))
            .ok(plate_plan.is_ok()),
        );
        plate_plan
    }

    /// The plan of one plate of a preparation under the current settings. The stored
    /// record is replaced when the settings, the proven baseline or the rule data give
    /// another plan.
    pub fn plate_plan(
        &self,
        preparation: &Preparation,
        plate: u32,
    ) -> Result<PlatePlan, ModelingError> {
        let plate_plan = self.current_plate_plan(preparation, plate)?;
        plate_plan.store(preparation)?;
        Ok(plate_plan)
    }

    /// The plan of a plate of a version (the active chat's current one when `version` is
    /// `None`; plate 1 when `plate` is `None`), preparing the version first when needed. A
    /// plan whose brim needs more room than the layout kept lays the version out again, once.
    pub async fn print_plan(
        &self,
        scope: &JobScope,
        project_id: &str,
        version: Option<u32>,
        plate: Option<u32>,
    ) -> Result<(Preparation, PlatePlan), ModelingError> {
        let number = self.version_or_active(project_id, version)?;
        let plate = plate.unwrap_or(1);
        let mut preparation = self
            .prepared_for_print(scope, project_id, number, None)
            .await?;
        let mut laid_out_again = false;
        loop {
            if !preparation
                .plates
                .iter()
                .any(|layout| layout.index == plate)
            {
                return Err(ModelingError::Invalid(format!(
                    "there is no plate {plate}: version {number} is laid out on {} plate(s)",
                    preparation.plates.len()
                )));
            }
            let plate_plan = self.plate_plan_timed(scope.run_id.as_deref(), &preparation, plate)?;
            let room = preparation.clearance_mm.unwrap_or(0.0);
            if laid_out_again || required_clearance(&plate_plan.computed.plan) <= room + 1e-9 {
                return Ok((preparation, plate_plan));
            }
            let options = preparation.options.clone();
            preparation = self
                .prepare(scope, project_id, Some(number), options)
                .await?;
            laid_out_again = true;
        }
    }

    /// The plan of a plate of chat `chat_id`'s current version as it stands, for the agent's
    /// read-only `print_plan`: computed in memory from the stored preparation. Unlike
    /// [`Self::print_plan`] it writes no plan record and never lays the version out (either
    /// could change the plan a pending print job was made with, so that the job no longer
    /// passes review: `plan_changed`). `Ok(None)` when the version has no preparation made
    /// for the printer, material and keep-out zones of the settings.
    pub fn plan_as_it_stands(
        &self,
        project_id: &str,
        chat_id: &str,
        plate: Option<u32>,
    ) -> Result<Option<PlanAsItStands>, ModelingError> {
        let number = self.current_version(project_id, chat_id)?.number;
        let plate = plate.unwrap_or(1);
        let settings = self.settings()?;
        let preparation = match self.preparation(project_id, number)? {
            Some(found) if found.is_current_for(&settings) => found,
            _ => return Ok(None),
        };
        if !preparation
            .plates
            .iter()
            .any(|layout| layout.index == plate)
        {
            return Err(ModelingError::Invalid(format!(
                "there is no plate {plate}: version {number} is laid out on {} plate(s)",
                preparation.plates.len()
            )));
        }
        let proven = self.proven_for(&settings)?;
        let plate_plan = PlatePlan::of(&preparation, plate, &settings, proven)?;
        let room = preparation.clearance_mm.unwrap_or(0.0);
        let needed = required_clearance(&plate_plan.computed.plan);
        Ok(Some(PlanAsItStands {
            version: number,
            lays_out_again: needed > room + 1e-9,
            preparation,
            plate_plan,
        }))
    }
}

/// A plan computed without storing anything ([`Modeler::plan_as_it_stands`]).
#[derive(Debug)]
pub struct PlanAsItStands {
    pub version: u32,
    pub preparation: Preparation,
    pub plate_plan: PlatePlan,
    /// The plan's brim needs more room between pieces than the layout kept: the next
    /// preparation (a slice) lays the version out again, which can change this plan.
    pub lays_out_again: bool,
}

/// A code with its sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNotice {
    pub code: String,
    pub sentence: String,
}

/// One decided field, for people.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanDecision {
    /// Hotend's field name, such as `adhesion.brim_width_mm`; never a slicer key.
    pub field: String,
    /// The value; `null` means "as the installed profile has it" (nothing is written).
    pub value: Value,
    pub unit: String,
    /// Who decided it: `rule`, `intent`, `agent`, `person`, `history`, `calibration`,
    /// `profile`.
    pub source: String,
    /// The stable rule id, such as `AD-1`.
    pub rule: String,
    /// What the number rests on: `measured`, `sourced`, `judgment`, `stock`.
    pub basis: String,
    pub sentence: String,
    /// The values a change must stay in.
    pub envelope: Value,
    /// What was asked for, when that differs from the value.
    pub asked: Option<Value>,
    /// Where the value came from, in words: "proven on your printer (<day>, <the person's
    /// label>)", "rule <id>", "your settings", "your choice", the assistant's choice, the intent, the print
    /// history, the fit calibration or the installed profile. A baseline value never reads
    /// as a choice of the person.
    #[serde(default)]
    pub origin: String,
}

/// The proven baseline a plan used, as the plan view shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBaseline {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    /// The day of the proven print, `YYYY-MM-DD`.
    pub printed_on: String,
    /// The person's label of the print; shown, never interpreted.
    pub source: String,
    /// The fields whose value the baseline set (where the rules alone were less careful).
    pub fields: Vec<String>,
}

/// One line of the before-you-print list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanChecklistItem {
    pub id: String,
    /// The priority class, 1 (the plate) to 6 (afterwards).
    pub class: u8,
    pub text: String,
    /// When the line applies; `null` means always.
    pub condition: Option<Value>,
}

/// The plan of one plate as the window and the command line show it (`print_plan_get`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintPlanView {
    pub project_id: String,
    pub version: u32,
    pub plate: u32,
    /// SHA-256 of the plan; a slice made with it records the same hash.
    pub sha256: String,
    /// Which settings a slice of this plate would use, in words: "Hotend's print settings,
    /// plan <first 16 hex digits>", or the installed profiles while the plan is blocked.
    pub settings_source: String,
    /// Why there are no settings, with what to do; `None` for a plan that can be sliced.
    pub blocked: Option<PlanNotice>,
    /// One decision per field, in the order of the fields; empty when blocked.
    pub decisions: Vec<PlanDecision>,
    /// What only the person can answer.
    pub questions: Vec<PlanNotice>,
    pub warnings: Vec<PlanNotice>,
    /// Remarks that are part of the plan: known limits, why supports are on.
    pub notes: Vec<PlanNotice>,
    /// What the plan takes for granted until the person says otherwise.
    pub assumptions: Vec<PlanNotice>,
    /// The before-you-print list, at most as many lines as the plan allows.
    pub checklist: Vec<PlanChecklistItem>,
    /// The plate facts the plan was computed from (`null` when they were refused).
    pub facts: Option<Value>,
    /// The room the preparation kept round every piece for its brim, mm.
    pub clearance_mm: Option<f64>,
    /// The nozzle size planned with, and whether the person set it.
    pub nozzle_diameter_mm: f64,
    pub nozzle_size_set: bool,
    /// The revisions of the rule data files.
    pub revisions: BTreeMap<String, String>,
    /// The proven baseline that is the floor of this plan; `None` when none applies.
    #[serde(default)]
    pub baseline: Option<PlanBaseline>,
}

/// The words for the settings source of a plan hash.
pub fn settings_source(sha256: Option<&str>, blocked: Option<&str>) -> String {
    match (sha256, blocked) {
        (Some(sha), None) => format!(
            "Hotend's print settings, plan {}",
            sha.get(..16).unwrap_or(sha)
        ),
        (_, Some(code)) => {
            format!("the installed profiles as they are: the print plan is blocked ({code})")
        }
        (None, None) => "the installed profiles as they are".to_owned(),
    }
}

impl PrintPlanView {
    fn new(preparation: &Preparation, plate: &PlatePlan, history_reason: Option<&str>) -> Self {
        let plan = &plate.computed.plan;
        let notice = |notice: &hotend_settings::model::Notice| PlanNotice {
            code: notice.code.to_owned(),
            sentence: notice.sentence.clone(),
        };
        let baseline = plate.basis.baseline.as_ref().filter(|_| {
            plan.derived
                .as_ref()
                .is_some_and(|derived| derived.proven_on.is_some())
        });
        let decisions = plan
            .decisions
            .iter()
            .map(|decision| PlanDecision {
                origin: origin(decision, baseline, history_reason),
                field: decision.field.as_str().to_owned(),
                value: setting_json(&decision.value),
                unit: decision.unit.as_str().to_owned(),
                source: decision.source.as_str().to_owned(),
                rule: decision.rule.as_str().to_owned(),
                basis: decision.basis.as_str().to_owned(),
                sentence: decision.sentence.clone(),
                envelope: serde_json::to_value(&decision.envelope).unwrap_or(Value::Null),
                asked: decision.asked.as_ref().map(setting_json),
            })
            .collect();
        let checklist = plan
            .checklist
            .items
            .iter()
            .take(plan.checklist.limit)
            .map(|item| PlanChecklistItem {
                id: item.id.to_owned(),
                class: item.class,
                text: item.text.clone(),
                condition: item
                    .condition
                    .as_ref()
                    .and_then(|condition| serde_json::to_value(condition).ok()),
            })
            .collect();
        let blocked = plate.blocked();
        let revisions = serde_json::to_value(&plan.revisions)
            .ok()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        Self {
            project_id: preparation.project_id.clone(),
            version: preparation.version,
            plate: plate.plate,
            sha256: plate.computed.sha256.clone(),
            settings_source: settings_source(
                Some(&plate.computed.sha256),
                blocked.as_ref().map(|notice| notice.code.as_str()),
            ),
            blocked,
            decisions,
            questions: plan.questions.iter().map(notice).collect(),
            warnings: plan
                .warnings
                .iter()
                .map(notice)
                .chain(plate.fit_warning().map(|(code, sentence)| PlanNotice {
                    code: code.to_owned(),
                    sentence,
                }))
                .collect(),
            notes: plan
                .notes
                .iter()
                .map(notice)
                .chain(plate.fit.as_ref().map(|fit| PlanNotice {
                    code: "gauge_measurements".to_owned(),
                    sentence: fit.note(),
                }))
                .collect(),
            assumptions: assumptions(&plate.basis, plan, plate.fit.is_some()),
            checklist,
            facts: plan
                .facts
                .as_ref()
                .and_then(|facts| serde_json::to_value(facts).ok()),
            clearance_mm: preparation.clearance_mm,
            nozzle_diameter_mm: plate.basis.nozzle_diameter_mm,
            nozzle_size_set: plate.basis.nozzle_size_set,
            revisions,
            baseline: baseline.map(|entry| PlanBaseline {
                printer_id: entry.printer_id.clone(),
                plate_type: entry.plate_type.clone(),
                material_id: entry.material_id.clone(),
                printed_on: entry.printed_on.clone(),
                source: entry.source.clone(),
                fields: plan
                    .derived
                    .as_ref()
                    .map(|derived| {
                        derived
                            .proven_fields
                            .iter()
                            .map(|field| field.as_str().to_owned())
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
        }
    }
}

/// Where a decided value came from, in words. A value of the proven baseline names the day
/// and the person's label; the rules name their id; a change names who asked.
fn origin(
    decision: &hotend_settings::model::Decision,
    baseline: Option<&ProvenBaseline>,
    history_reason: Option<&str>,
) -> String {
    use hotend_settings::model::Source;
    match decision.source {
        Source::Proven => match baseline {
            Some(entry) => format!(
                "proven on your printer ({}, {})",
                entry.printed_on, entry.source
            ),
            None => "proven on your printer".to_owned(),
        },
        // The plate and the spool are what the person told Hotend in the settings.
        Source::Person if decision.rule == hotend_settings::model::RuleId::Set1 => {
            "your settings".to_owned()
        }
        Source::Person => "your choice".to_owned(),
        Source::Agent => "the assistant's choice".to_owned(),
        Source::Intent => format!("the intent ({})", decision.rule.as_str()),
        Source::History => match history_reason {
            Some(reason) => format!("print history ({}): {reason}", decision.rule.as_str()),
            None => format!("print history ({})", decision.rule.as_str()),
        },
        Source::Calibration => format!("the fit calibration ({})", decision.rule.as_str()),
        Source::Profile => "the installed profile".to_owned(),
        Source::Printer => "what the printer reported".to_owned(),
        Source::Rule => format!("rule {}", decision.rule.as_str()),
    }
}

/// The JSON of a setting's value.
fn setting_json(value: &Setting) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// What a plan takes for granted, in the core's own fixed words.
fn assumptions(basis: &PlanBasis, plan: &PrintPlan, has_fit: bool) -> Vec<PlanNotice> {
    let mut out = Vec::new();
    let mut add = |code: &str, sentence: String| {
        out.push(PlanNotice {
            code: code.to_owned(),
            sentence,
        });
    };
    if !basis.nozzle_size_set {
        add(
            "nozzle_size_assumed",
            format!(
                "The fitted nozzle is taken to be {} mm because no size was set; set the size \
                 of the nozzle on the printer in the settings.",
                basis.nozzle_diameter_mm
            ),
        );
    }
    if !basis.spool_colour_set
        && plan
            .decision(Field::Colour)
            .is_none_or(|d| d.source != hotend_settings::model::Source::Printer)
    {
        add(
            "spool_colour_assumed",
            format!(
                "The spool's colour is taken to be grey ({}) because none was set; it names \
                 the filament and changes no other setting.",
                basis.spool_colour
            ),
        );
    }
    add(
        "intent_default",
        "The intent is balanced, the default; nothing else was asked for.".to_owned(),
    );
    if let Some(entry) = &basis.baseline {
        add(
            "proven_baseline",
            format!(
                "The sticking settings proven on this printer, plate and material ({}) are the \
                 floor of this plan; the rules may make it more careful, never less.",
                entry.printed_on
            ),
        );
    }
    if let Some(history) = &basis.history {
        add(
            "adhesion_history",
            format!(
                "Earlier reports of lifting or poor adhesion on this printer, plate and material set a minimum adhesion level of {}.",
                history.min_level
            ),
        );
    } else {
        add(
            "no_adhesion_floor",
            "Print history adds no minimum adhesion level for this setup.".to_owned(),
        );
    }
    if !has_fit {
        add(
            "no_calibration",
            "No matching gauge readings are available. Unmeasured fit tolerances are estimates."
                .to_owned(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    /// A ring gauge, as the engine states it.
    fn ring_facts() -> Value {
        serde_json::from_str(include_str!(
            "../../../../python/tests/engine/data/ring-gauge-facts.json"
        ))
        .unwrap()
    }

    fn settings() -> Settings {
        Settings::default()
    }

    fn pieces(facts: &Value) -> usize {
        facts["pieces"].as_array().unwrap().len()
    }

    /// An invented status of the linked X2D, taken in at `at_ms`: PLA in AMS slot 3, PETG in
    /// slot 1, an empty slot 2 and nothing on the outside holders.
    fn reported(at_ms: i64) -> crate::printing::LanPrinterStatus {
        let spool = |slot: &str, family: Option<&str>, colour: Option<&str>| {
            crate::printing::ReportedSpool {
                slot: slot.into(),
                material: family.map(str::to_owned),
                family: family.map(str::to_owned),
                colour: colour.map(str::to_owned),
                confirmed: !slot.starts_with("external"),
            }
        };
        crate::printing::LanPrinterStatus {
            state: crate::printing::PrinterState {
                phase: "idle".into(),
                headline: String::new(),
                progress_percent: None,
                remaining_minutes: None,
                layer: None,
                total_layers: None,
                job_name: None,
                bed_c: None,
                problems: Vec::new(),
                ams: Vec::new(),
            },
            nozzles: Vec::new(),
            bed: crate::printing::TemperatureReading::default(),
            chamber: crate::printing::TemperatureReading::default(),
            reports: 2,
            job_id: None,
            matched_name: None,
            matched_by: None,
            connected: true,
            ended: None,
            outside_holders: Vec::new(),
            received_at_ms: Some(at_ms),
            spools: vec![
                spool("1", Some("PETG"), Some("#ffffff")),
                spool("2", None, None),
                spool("3", Some("PLA"), Some("#c01020")),
                spool("external_main", None, None),
            ],
            left_out: vec!["AMS HT 1".into()],
            printer_id: crate::profiles::DEFAULT_PRINTER_ID.into(),
            spools_whole: true,
        }
    }

    #[test]
    fn an_offline_slice_can_warn_about_its_ams_position_without_remapping_it() {
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let basis = PlanBasis::new(&settings, ring_facts(), 1);
        let plate = PlatePlan {
            fit: None,
            plate: 1,
            computed: basis.plan().unwrap(),
            basis,
        };
        let now = 1_800_000_000_000;
        let mut status = reported(now);
        let check = |status: &crate::printing::LanPrinterStatus| plate.spool_warning(status, now);
        let (code, words) = check(&status).unwrap();
        assert_eq!(code, "check_ams_material");
        assert!(
            words.contains("PLA in AMS slot 1") && words.contains("PETG"),
            "{words}"
        );
        assert!(check(&reported(now - READING_MAX_AGE_MS - 1)).is_none());
        assert!(check(&reported(now + 1)).is_none());
        assert!(check(&reported(i64::MIN)).is_none());
        status.spools_whole = false;
        assert!(check(&status).is_none());
        status.spools_whole = true;
        status.spools[0].family = None;
        status.spools[0].material = Some("PLA-CF".into());
        assert!(check(&status).unwrap().1.contains("cannot identify"));
        status.spools[0].material = None;
        assert!(check(&status).unwrap().1.contains("empty"));
        status.spools[0].family = Some("PLA".into());
        status.spools[0].material = Some("PLA".into());
        assert!(check(&status).is_none());
        assert_eq!(
            plate.computed.plan.value(Field::Spool),
            Some(Setting::Slot(SpoolSlot::Ams(1)))
        );
    }

    /// FEED-2 in the core: a report of the linked printer read at most two minutes before the
    /// plan goes into the basis, and the plan takes the one PLA position and its colour, said
    /// with the time; the record keeps positions, families and colours only and gives the
    /// same plan when read back. A stale report, one from the future, one of another
    /// printer, of a session that is not connected or that ended is not read.
    #[test]
    fn a_fresh_report_of_the_linked_printer_places_the_spool() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let utc = jiff::tz::TimeZone::UTC;
        // 2027-01-15 14:05:00 UTC.
        let at = 1_799_935_500_000;
        let now = at + READING_MAX_AGE_MS;
        let record = ReadingRecord::of(&reported(at), &settings.printer_id, now, &utc).unwrap();
        assert_eq!(record.at, "14:05");
        assert_eq!(record.read_at_ms, at);
        assert_eq!(record.spools.len(), 4);
        let basis = PlanBasis::new(&settings, facts.clone(), pieces(&facts)).with_proven(Proven {
            reading: Some(record.clone()),
            ..Proven::default()
        });
        let computed = basis.plan().unwrap();
        let plan = &computed.plan;
        assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
        assert_eq!(
            plan.value(Field::Spool),
            Some(Setting::Slot(SpoolSlot::Ams(3)))
        );
        let decision = plan.decision(Field::Spool).unwrap();
        assert_eq!(
            decision.sentence,
            "The printer reported the PLA spool in AMS slot 3 at 14:05, so the print uses that spool."
        );
        assert_eq!(origin(decision, None, None), "what the printer reported");
        assert_eq!(
            plan.value(Field::Colour),
            Some(Setting::Colour(Colour::parse("#c01020").unwrap()))
        );
        assert!(
            !assumptions(&basis, plan, false)
                .iter()
                .any(|n| n.code == "spool_colour_assumed")
        );
        // Stored with the plan and read back: the same plan.
        let text = serde_json::to_string(&basis).unwrap();
        assert!(text.contains("\"reading\""), "{text}");
        // Positions, families and colours only: no material words, serial or tag.
        let kept = serde_json::to_value(&basis).unwrap()["reading"].to_string();
        for kept_out in ["material", "serial", "tag", "AMS HT"] {
            assert!(!kept.contains(kept_out), "{kept_out} in {kept}");
        }
        let back: PlanBasis = serde_json::from_str(&text).unwrap();
        assert_eq!(back.plan().unwrap().sha256, computed.sha256);
        // Without a reading the plan keeps the stored position.
        let unread = PlanBasis::new(&settings, facts.clone(), pieces(&facts))
            .plan()
            .unwrap();
        assert_eq!(
            unread.plan.value(Field::Spool),
            Some(Setting::Slot(SpoolSlot::Ams(1)))
        );
        assert!(
            !serde_json::to_string(&PlanBasis::new(&settings, facts.clone(), 1))
                .unwrap()
                .contains("reading")
        );

        let of = |status: crate::printing::LanPrinterStatus, now: i64| {
            ReadingRecord::of(&status, &settings.printer_id, now, &utc)
        };
        assert!(
            of(reported(at), now + 1).is_none(),
            "older than two minutes"
        );
        assert!(of(reported(at), at - 1).is_none(), "taken in after now");
        let mut other = reported(at);
        other.printer_id = "bambu-p1s".into();
        assert!(of(other, now).is_none(), "another printer");
        let mut gone = reported(at);
        gone.connected = false;
        assert!(of(gone, now).is_none(), "not connected");
        let mut ended = reported(at);
        ended.ended = Some("stopped".into());
        assert!(of(ended, now).is_none(), "ended");
        let mut unknown = reported(at);
        unknown.received_at_ms = None;
        assert!(of(unknown, now).is_none(), "no time");
        let mut partial = reported(at);
        partial.spools_whole = false;
        assert!(of(partial, now).is_none(), "not every position carried yet");
    }

    /// FEED-2, a slice's check: a newer report with the same spools gives the slice's reading,
    /// its time included; a spool that moved gives the new spools at the slice's time; with no
    /// report a plan could read, the slice's reading stands; while the choice wins, none.
    #[test]
    fn a_slice_is_checked_with_the_spools_reported_now_at_its_own_time() {
        let utc = jiff::tz::TimeZone::UTC;
        let settings = Settings::default();
        let now = 1_800_000_000_000_i64;
        let sliced =
            ReadingRecord::of(&reported(now - 100_000), &settings.printer_id, now, &utc).unwrap();
        let later = now + 50_000;
        let same = checked_reading(
            &settings,
            Some(&reported(later - 1_000)),
            Some(&sliced),
            later,
            &utc,
        );
        assert_eq!(same.as_ref(), Some(&sliced));
        let mut moved = reported(later - 1_000);
        moved.spools[2].slot = "4".into();
        let checked = checked_reading(&settings, Some(&moved), Some(&sliced), later, &utc).unwrap();
        assert_eq!(
            (checked.read_at_ms, checked.at.as_str()),
            (sliced.read_at_ms, sliced.at.as_str())
        );
        assert_ne!(checked, sliced);
        assert_eq!(
            checked_reading(&settings, None, Some(&sliced), later, &utc).as_ref(),
            Some(&sliced)
        );
        let stale = reported(now - 100_000);
        assert_eq!(
            checked_reading(&settings, Some(&stale), Some(&sliced), later, &utc).as_ref(),
            Some(&sliced)
        );
        assert_eq!(checked_reading(&settings, None, None, later, &utc), None);
        // A slice made without a reading is checked without one, whatever is reported now.
        assert_eq!(
            checked_reading(&settings, Some(&reported(later - 1_000)), None, later, &utc),
            None
        );
        // `null` and an absent key are both a slice without a reading.
        assert_eq!(slice_reading(&serde_json::json!({"reading": null})), None);
        assert_eq!(
            slice_reading(&serde_json::json!({"plan_sha256": "x"})),
            None
        );
        assert_eq!(
            slice_reading(&serde_json::json!({"reading": serde_json::to_value(&sliced).unwrap()})),
            Some(sliced.clone())
        );
        let mut chosen = settings.clone();
        chosen.spool.slot = "3".into();
        chosen.spool.seen_when_chosen = Some(seen_at(&moved, "3"));
        assert_eq!(
            checked_reading(&chosen, Some(&moved), Some(&sliced), later, &utc),
            None
        );
    }

    /// FEED-2, the person's choice: a position chosen while the printer reported there what it
    /// reports now wins, and the plan reads nothing; once the report for that position
    /// changes, the report counts again. The settings keep what was reported at a new position
    /// when it is chosen, and keep the stored value while the position stays.
    #[test]
    fn a_choice_newer_than_the_report_of_its_position_wins() {
        let utc = jiff::tz::TimeZone::UTC;
        let at = 1_799_935_500_000;
        let status = reported(at);
        let mut current = settings();
        current.plate_type = Some("textured-pei".into());
        current.spool.slot = "2".into();
        // The person chooses slot 3, then slot 1 (PETG reported there), while the printer is
        // followed.
        let mut next = current.clone();
        next.spool.slot = "3".into();
        let seen = seen_when_chosen(&current, &next, Some(&status), at + 1_000);
        assert_eq!(
            seen,
            Some(crate::settings::SeenSpool {
                material: Some("PLA".into()),
                colour: Some("#c01020".into()),
            })
        );
        next.spool.slot = "1".into();
        next.spool.seen_when_chosen = seen_when_chosen(&current, &next, Some(&status), at + 1_000);
        assert_eq!(
            next.spool
                .seen_when_chosen
                .as_ref()
                .and_then(|seen| seen.material.as_deref()),
            Some("PETG")
        );
        // A save that keeps the position keeps what is stored, whatever is sent.
        let mut resent = next.clone();
        resent.spool.seen_when_chosen = None;
        assert_eq!(
            seen_when_chosen(&next, &resent, Some(&status), at + 9_000),
            next.spool.seen_when_chosen
        );
        // A different material or printer must not inherit a prior slot override.
        let mut switched = next.clone();
        switched.material.id = "pla-basic".to_owned();
        assert!(seen_when_chosen(&next, &switched, Some(&status), at).is_none());
        switched = next.clone();
        switched.printer_id = "other".to_owned();
        assert!(seen_when_chosen(&next, &switched, Some(&status), at).is_none());

        // Chosen without a report a plan could read: nothing is kept.
        let mut other = current.clone();
        other.spool.slot = "4".into();
        assert_eq!(seen_when_chosen(&current, &other, None, at), None);
        assert_eq!(
            seen_when_chosen(&current, &other, Some(&status), at + READING_MAX_AGE_MS + 1),
            None
        );

        // The choice stands while slot 1 reports the same: the plan reads nothing.
        assert_eq!(
            ReadingRecord::for_settings(&next, &status, at + 5_000, &utc),
            None
        );
        // Without a choice made against the report, the report counts.
        assert!(ReadingRecord::for_settings(&current, &status, at + 5_000, &utc).is_some());
        // The printer now reports something else in slot 1: the report counts again.
        let mut changed = reported(at + 60_000);
        changed.spools[0].material = Some("PLA Silk".into());
        assert!(ReadingRecord::for_settings(&next, &changed, at + 61_000, &utc).is_some());
    }

    /// The floor of the print history reaches the rules: two reports at level 1 give a plan at
    /// level 2 (`LVL-HIST`), a report at level 2 gives level 3 (`LVL-3`), and the origin names
    /// the floor in fixed words. Without history the ring is at level 1.
    #[test]
    fn the_print_history_floor_raises_the_sticking_level() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let plan_with = |min_level: u8, reports: u32| {
            let history = HistoryRecord::of(min_level);
            let reason = crate::outcomes::history::reason(reports, "2026-12-01", min_level);
            let basis =
                PlanBasis::new(&settings, facts.clone(), pieces(&facts)).with_proven(Proven {
                    fit: None,
                    baseline: None,
                    history: history.clone(),
                    reading: None,
                });
            let computed = basis.plan().unwrap();
            let notices = assumptions(&basis, &computed.plan, false);
            assert_eq!(
                notices.iter().any(|n| n.code == "no_adhesion_floor"),
                min_level == 0
            );
            assert_eq!(
                notices.iter().any(|n| n.code == "adhesion_history"
                    && n.sentence.contains(&format!("level of {min_level}."))),
                min_level > 0
            );
            let decision = computed.plan.decision(Field::Level).unwrap().clone();
            let said = origin(&decision, None, reason.as_deref());
            (decision.value.whole(), decision.rule.as_str(), said)
        };
        assert_eq!(plan_with(0, 0).0, Some(1));
        let (level, rule, said) = plan_with(2, 2);
        assert_eq!((level, rule), (Some(2), "LVL-HIST"));
        assert_eq!(
            said,
            "print history (LVL-HIST): 2 reports that a print did not stick or lifted on this printer, plate and material, the newest on 2026-12-01"
        );
        let (level, rule, said) = plan_with(3, 1);
        assert_eq!((level, rule), (Some(3), "LVL-3"));
        // Without the history's words, the short form.
        let decision = PlanBasis::new(&settings, facts.clone(), pieces(&facts))
            .with_proven(Proven {
                fit: None,
                baseline: None,
                history: HistoryRecord::of(2),
                reading: None,
            })
            .plan()
            .unwrap()
            .plan
            .decision(Field::Level)
            .unwrap()
            .clone();
        assert_eq!(origin(&decision, None, None), "print history (LVL-HIST)");
        assert!(said.ends_with("1 report that a print did not stick or lifted on this printer, plate and material, on 2026-12-01"), "{said}");
    }

    /// The block's height is the printer data's highest clear height: a plan whose piece is
    /// that tall is planned through the core's plan, and a tenth taller is blocked.
    #[test]
    fn the_tall_part_block_takes_the_printer_datas_measured_height() {
        let data = hotend_printer::Profiles::builtin()
            .unwrap()
            .printer("bambu-x2d")
            .unwrap()
            .start_routine()
            .unwrap()
            .clear_up_to_mm;
        assert_eq!(data, 143.8);
        let mut settings = settings();
        assert_eq!(tall_clear_up_to_mm(&settings), Some(data));
        settings.plate_type = Some("textured-pei".into());
        let plan_at = |height: f64| {
            let mut facts = ring_facts();
            facts["pieces"][0]["height_mm"] = json!(height);
            let basis = PlanBasis::new(&settings, facts.clone(), pieces(&facts));
            assert_eq!(basis.tall_clear_up_to_mm, Some(data));
            assert_eq!(basis.tall_clear_by_first_layer, [[0.2, data], [0.25, data]]);
            basis.plan().unwrap().plan
        };
        let above = plan_at(data + 0.1).blocked.unwrap();
        assert_eq!(above.code, "tall_part_unmeasured");
        assert_eq!(
            above.sentence,
            "The tallest piece on this plate is 143.9 mm tall as laid out. Hotend does not slice parts this tall on this printer: its start routine adds commands for them that Hotend does not pass. The tallest piece must be 143.8 mm or lower: lay the part down, split it, or make it lower."
        );
        let at = plan_at(data);
        assert!(at.blocked.is_none(), "{:?}", at.blocked);
    }

    #[test]
    fn without_a_plate_type_the_plan_is_blocked_with_its_question() {
        let facts = ring_facts();
        let basis = PlanBasis::new(&settings(), facts.clone(), pieces(&facts));
        let computed = basis.plan().unwrap();
        let blocked = computed.plan.blocked.as_ref().unwrap();
        assert_eq!(blocked.code, "bed_type_not_chosen");
        assert!(computed.plan.settings.is_none());
        assert_eq!(computed.sha256.len(), 64);
        // The brim rules read geometry only: the room for the brim is known all the same.
        assert_eq!(basis.clearance_mm().unwrap(), Some(6.0));
    }

    #[test]
    fn the_ring_gauge_on_textured_pei_gets_its_brim_and_a_stable_hash() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let basis = PlanBasis::new(&settings, facts.clone(), pieces(&facts));
        let first = basis.plan().unwrap();
        assert!(first.plan.blocked.is_none(), "{:?}", first.plan.blocked);
        let value = |field: Field| first.plan.value(field).unwrap();
        assert_eq!(value(Field::BrimKind).token(), Some("outer"));
        assert_eq!(value(Field::BrimWidth).whole(), Some(5));
        assert_eq!(required_clearance(&first.plan), 6.0);
        // Equal inputs, equal hash; a changed input, another hash.
        assert_eq!(basis.plan().unwrap().sha256, first.sha256);
        settings.spool.colour = Some("#ff0000".into());
        let other = PlanBasis::new(&settings, facts.clone(), pieces(&facts))
            .plan()
            .unwrap();
        assert_ne!(other.sha256, first.sha256);
        // The nozzle size reaches the printer facts; 0.4 mm is assumed until set.
        assert!(!basis.nozzle_size_set);
        assert_eq!(basis.nozzle_diameter_mm, 0.4);
        assert_eq!(basis.max_layer_height_mm, 0.28);
        settings.nozzle_diameter_mm = Some(0.6);
        let wide = PlanBasis::new(&settings, facts.clone(), pieces(&facts));
        assert!(wide.nozzle_size_set);
        assert_eq!(wide.max_layer_height_mm, 0.42);
    }

    #[test]
    fn a_plan_blocked_by_refused_facts_names_the_material_and_the_fix() {
        let mut settings = settings();
        settings.material.id = "petg-basic".into();
        settings.material.family = "PLA".into();
        let basis = PlanBasis::new(&settings, json!({"family": "PLA"}), 1);
        let computed = basis.plan().unwrap();
        let plan = PlatePlan {
            fit: None,
            plate: 1,
            computed,
            basis,
        };
        let notice = plan.blocked().unwrap();
        assert_eq!(notice.code, "facts_invalid");
        assert!(
            notice.sentence.contains("the material `petg-basic` as PLA")
                && notice
                    .sentence
                    .contains("`hotend settings set --material petg-basic`"),
            "{}",
            notice.sentence
        );
    }

    #[test]
    fn facts_that_are_refused_or_do_not_match_the_plate_block_the_plan() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let code = |facts: Value, pieces: usize| {
            PlanBasis::new(&settings, facts, pieces)
                .plan()
                .unwrap()
                .plan
                .blocked
                .map(|notice| notice.code)
        };
        assert_eq!(
            code(facts.clone(), pieces(&facts) + 1),
            Some("facts_invalid")
        );
        assert_eq!(code(Value::Null, 0), Some("facts_invalid"));
        let mut negative = facts.clone();
        negative["pieces"][0]["contact_mm2"] = json!(-1.0);
        assert_eq!(code(negative, pieces(&facts)), Some("facts_invalid"));
        let mut unknown = facts.clone();
        unknown["pieces"][0]["colour"] = json!("red");
        assert_eq!(code(unknown, pieces(&facts)), Some("facts_invalid"));
        let mut no_family = facts.clone();
        no_family["family"] = Value::Null;
        assert_eq!(code(no_family, pieces(&facts)), Some("facts_invalid"));
        assert_eq!(
            PlanBasis::new(&settings, Value::Null, 0)
                .clearance_mm()
                .unwrap(),
            None
        );
    }

    /// The High Temp and Engineering plates hold 70 C in the printer data: the bed measured
    /// with PETG on them, not the plates' own limit. A PLA plan on them stays inside it; a
    /// family that needs more is blocked before anything is sliced, with a sentence that
    /// names the limit.
    #[test]
    fn a_plan_on_a_plate_measured_at_70_c_stays_inside_it_or_is_blocked() {
        let facts = ring_facts();
        for plate in ["high-temp", "engineering"] {
            let mut settings = settings();
            assert_eq!(settings.material.family, "PLA");
            settings.plate_type = Some(plate.into());
            let (limit, _) = printer_data(&settings);
            assert!(limit <= 70, "{plate}: {limit}");
            let plan = PlanBasis::new(&settings, facts.clone(), pieces(&facts))
                .plan()
                .unwrap()
                .plan;
            assert!(plan.blocked.is_none(), "{plate}: {:?}", plan.blocked);
            for field in [Field::FirstLayerBed, Field::LayersBed] {
                let decision = plan.decision(field).unwrap();
                assert!(
                    matches!(decision.value, hotend_settings::Value::Whole(bed) if (35..=70).contains(&bed)),
                    "{plate}: {decision:?}"
                );
            }
            assert!(plan.derived.unwrap().bed_window_c[1] <= 70, "{plate}");

            // A family whose bed starts above the measured 70 C is blocked, not sliced hotter.
            settings.material.id = "abs-basic".into();
            settings.material.family = "ABS".into();
            let mut abs = facts.clone();
            abs["family"] = json!("ABS");
            let plan = PlanBasis::new(&settings, abs, pieces(&facts))
                .plan()
                .unwrap()
                .plan;
            let blocked = plan.blocked.unwrap();
            assert_eq!(
                blocked.code, "bed_limit_below_window",
                "{plate}: {blocked:?}"
            );
            assert!(
                blocked.sentence.contains("allows 70 C at most"),
                "{}",
                blocked.sentence
            );
        }
    }

    /// Textured PEI: above a 70 C first layer the start routine sets a Z trim Hotend has not
    /// measured (controlled pairs, 30 November 2026), so a plan whose first layer is hotter
    /// there is blocked before slicing, with what can be done. PETG at adhesion level 1 asks
    /// for 75 C: blocked. PLA at level 1 (65 C) and PETG at level 0 (70 C) are not. On the
    /// High Temp and Engineering plates the bed is held to their measured 70 C: PETG at
    /// level 1 is clamped to 70 C there and not blocked.
    #[test]
    fn a_first_layer_hotter_than_the_measured_trim_condition_is_blocked_before_slicing() {
        let facts = ring_facts();
        let plan_of = |material: &str, family: &str, plate: &str, facts: &Value| {
            let mut settings = settings();
            settings.material.id = material.into();
            settings.material.family = family.into();
            settings.plate_type = Some(plate.into());
            let mut facts = facts.clone();
            facts["family"] = json!(family);
            PlanBasis::new(&settings, facts.clone(), pieces(&facts))
                .plan()
                .unwrap()
                .plan
        };
        let bed = |plan: &hotend_settings::PrintPlan| {
            plan.decision(Field::FirstLayerBed)
                .and_then(|decision| decision.value.whole())
        };
        let level = |plan: &hotend_settings::PrintPlan| {
            plan.decision(Field::Level)
                .and_then(|decision| decision.value.whole())
        };

        // The ring is at level 1 in PLA: 65 C on Textured PEI, inside the measured 70 C.
        let pla = plan_of("pla-generic", "PLA", "textured-pei", &facts);
        assert!(pla.blocked.is_none(), "{:?}", pla.blocked);
        assert_eq!((level(&pla), bed(&pla)), (Some(1), Some(65)));

        // PETG at level 1 asks for 75 C on Textured PEI: blocked, with what to do.
        let petg = plan_of("petg-basic", "PETG", "textured-pei", &facts);
        let blocked = petg
            .blocked
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", bed(&petg)));
        assert_eq!(blocked.code, "first_layer_bed_unmeasured");
        for words in [
            "PETG at adhesion level 1",
            "first-layer bed of 75 C on the Textured PEI",
            "Above 70 C",
            "lower adhesion level",
            "another plate or another material",
        ] {
            assert!(
                blocked.sentence.contains(words),
                "{words:?}: {}",
                blocked.sentence
            );
        }

        // PETG at level 0 (a calm part: the box) stays at 70 C and is not blocked.
        // A calm plate: one 80 x 50 x 5 mm block, its whole underside on the bed, no hole and
        // no fit at the bed. The facts stay consistent with one another (the plate's total
        // contact, the strip width and the slenderness follow from the contact), or the
        // plan would be blocked as `facts_invalid` instead.
        let mut calm = facts.clone();
        calm["total_contact_mm2"] = json!(4000.0);
        let piece = &mut calm["pieces"][0];
        piece["contact_mm2"] = json!(4000.0);
        piece["contact_perimeter_mm"] = json!(260.0);
        piece["strip_width_mm"] = json!(30.769231);
        piece["contact_span_mm"] = json!(80.0);
        piece["height_mm"] = json!(5.0);
        piece["slenderness"] = json!(0.079057);
        piece["inner_loops"] = json!([]);
        piece["fit_at_bed"] = json!([]);
        let petg_calm = plan_of("petg-basic", "PETG", "textured-pei", &calm);
        assert!(petg_calm.blocked.is_none(), "{:?}", petg_calm.blocked);
        assert_eq!((level(&petg_calm), bed(&petg_calm)), (Some(0), Some(70)));

        // On High Temp and Engineering PETG at level 1 is held to the measured 70 C.
        for plate in ["high-temp", "engineering"] {
            let plan = plan_of("petg-basic", "PETG", plate, &facts);
            assert!(plan.blocked.is_none(), "{plate}: {:?}", plan.blocked);
            assert_eq!((level(&plan), bed(&plan)), (Some(1), Some(70)), "{plate}");
        }
    }

    /// A project made while the first TPU was offered still names it in its settings: it opens
    /// and plans, and the plan says that the material is no longer offered and what to choose,
    /// with no settings to slice; nothing maps it to another material in silence.
    #[test]
    fn a_project_naming_a_retired_material_plans_with_what_to_choose_instead() {
        let mut facts = ring_facts();
        facts["family"] = json!("TPU");
        let mut settings = settings();
        settings.material.id = "tpu-95a".into();
        settings.material.family = "TPU".into();
        settings.plate_type = Some("textured-pei".into());
        settings.spool.slot = "external_main".into();
        let basis = PlanBasis::new(&settings, facts.clone(), pieces(&facts));
        assert_eq!(basis.material_id, "tpu-95a");
        let plan = basis.plan().unwrap().plan;
        let blocked = plan.blocked.as_ref().unwrap();
        assert_eq!(blocked.code, "material_retired");
        assert_eq!(
            blocked.sentence,
            "This material is no longer offered; choose Generic TPU."
        );
        assert!(plan.settings.is_none());
    }

    /// The four level-2 rows (first layer 0.25 mm and the gentle motion limits) are measured on
    /// Textured PEI with PLA only, and the keymap scopes them to the plate, not the material.
    /// What keeps PETG from writing them there: PETG at adhesion level 2 on Textured PEI asks
    /// for the raised first-layer bed of 75 C, above the measured 70 C, so the plan the window
    /// uses is blocked before slicing and has no settings to write (level 2 here from the
    /// geometry: a very slender piece).
    #[test]
    fn petg_at_level_2_on_textured_pei_is_stopped_before_slicing_by_the_bed_block() {
        let mut slender = ring_facts();
        // One 30 x 30 x 130 mm block: tipping 130 / 30 = 4.33, "very slender" (level 2).
        slender["family"] = json!("PETG");
        slender["total_contact_mm2"] = json!(900.0);
        let piece = &mut slender["pieces"][0];
        piece["contact_mm2"] = json!(900.0);
        piece["contact_perimeter_mm"] = json!(120.0);
        piece["strip_width_mm"] = json!(15.0);
        piece["contact_span_mm"] = json!(30.0);
        piece["height_mm"] = json!(130.0);
        piece["slenderness"] = json!(130.0 / 30.0);
        piece["inner_loops"] = json!([]);
        piece["fit_at_bed"] = json!([]);
        let plan_of = |material: &str, family: &str, facts: &Value| {
            let mut settings = settings();
            settings.material.id = material.into();
            settings.material.family = family.into();
            settings.plate_type = Some("textured-pei".into());
            let mut facts = facts.clone();
            facts["family"] = json!(family);
            PlanBasis::new(&settings, facts.clone(), pieces(&facts))
                .plan()
                .unwrap()
                .plan
        };
        let level = |plan: &hotend_settings::PrintPlan| {
            plan.decision(Field::Level)
                .and_then(|decision| decision.value.whole())
        };

        // The same piece in PLA is planned at level 2 with the four values.
        let pla = plan_of("pla-generic", "PLA", &slender);
        assert!(pla.blocked.is_none(), "{:?}", pla.blocked);
        assert_eq!(level(&pla), Some(2));
        let settings = pla.settings.as_ref().unwrap();
        assert_eq!(
            [
                settings.get(Field::FirstLayerHeight),
                settings.get(Field::OuterWallSpeedCap),
                settings.get(Field::AccelCap),
                settings.get(Field::OuterWallAccelCap),
            ],
            [
                hotend_settings::model::Value::Decimal(0.25),
                hotend_settings::model::Value::Whole(100),
                hotend_settings::model::Value::Whole(4000),
                hotend_settings::model::Value::Whole(2000),
            ]
        );

        // In PETG: blocked by the first-layer bed, with no settings.
        let petg = plan_of("petg-basic", "PETG", &slender);
        let blocked = petg
            .blocked
            .as_ref()
            .unwrap_or_else(|| panic!("PETG at level 2 is not blocked"));
        assert_eq!(blocked.code, "first_layer_bed_unmeasured");
        assert!(
            blocked.sentence.contains("PETG at adhesion level 2")
                && blocked
                    .sentence
                    .contains("first-layer bed of 75 C on the Textured PEI"),
            "{}",
            blocked.sentence
        );
        assert!(petg.settings.is_none());
    }

    /// With supports on, the room supports need (`[supports] reach_mm`, 14 mm) is added to
    /// the clearance the layout keeps round every piece, on top of the brim's; with supports
    /// off nothing is added. The plan says so in one sentence.
    #[test]
    fn a_plan_with_supports_on_asks_the_layout_for_the_room_supports_need() {
        let reach = hotend_settings::RuleBook::builtin()
            .unwrap()
            .data()
            .supports
            .reach_mm;
        assert_eq!(reach, 14.0);
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let plain = ring_facts();
        // The same ring with 30 mm2 of overhang that is not classified: supports on.
        let mut hanging = plain.clone();
        hanging["pieces"][0]["overhang_mm2"] = json!(30.0);
        hanging["pieces"][0]["overhang_over_part_mm2"] = json!(30.0);
        hanging["pieces"][0]["overhang_regions"] = Value::Null;
        let plan_of = |facts: &Value| {
            PlanBasis::new(&settings, facts.clone(), pieces(facts))
                .plan()
                .unwrap()
                .plan
        };
        let off = plan_of(&plain);
        let on = plan_of(&hanging);
        assert!(
            off.blocked.is_none() && on.blocked.is_none(),
            "{:?} {:?}",
            off.blocked,
            on.blocked
        );
        assert_eq!(
            off.value(Field::SupportsEnabled),
            Some(hotend_settings::Value::Flag(false))
        );
        assert_eq!(
            on.value(Field::SupportsEnabled),
            Some(hotend_settings::Value::Flag(true))
        );
        // The ring's level 1 brim (5 mm) is the same in both plans.
        assert_eq!(required_clearance(&off), 6.0);
        assert_eq!(required_clearance(&on), 6.0 + 14.0);
        assert_eq!(
            required_room(&on),
            Room {
                brim_mm: 6.0,
                supports_mm: 14.0
            }
        );
        assert_eq!(
            required_room(&off),
            Room {
                brim_mm: 6.0,
                supports_mm: 0.0
            }
        );
        // Laid out before the plan is final, the same two parts.
        let basis = PlanBasis::new(&settings, hanging.clone(), pieces(&hanging));
        assert_eq!(
            basis.room_mm().unwrap(),
            Some(Room {
                brim_mm: 6.0,
                supports_mm: 14.0
            })
        );
        assert_eq!(basis.clearance_mm().unwrap(), Some(20.0));
        let room: Vec<&str> = on
            .notes
            .iter()
            .filter(|note| note.code == "supports_room")
            .map(|note| note.sentence.as_str())
            .collect();
        assert_eq!(
            room,
            [
                "Supports need room: each piece is kept 14 mm from the edge of the printable \
              area and from the parts of the bed the printer keeps free, and 28 mm from \
              other pieces, so fewer pieces fit on a plate."
            ]
        );
        assert!(off.notes.iter().all(|note| note.code != "supports_room"));
    }

    /// When the rule data cannot be read, supports get the largest room the data may give
    /// (20 mm), never none.
    #[test]
    fn the_support_room_fails_closed_when_the_rule_data_cannot_be_read() {
        assert_eq!(support_room_from::<&str>(Err("unreadable")), 20.0);
        assert_eq!(
            support_room_from::<&str>(Err("unreadable")),
            hotend_settings::ruledata::SUPPORT_REACH_MAX_MM
        );
        assert_eq!(support_room_from::<&str>(Ok(14.0)), 14.0);
    }

    /// The widest brim a plan can have (the field's 15 mm) and its 1 mm, with the room
    /// supports need, is a clearance the engine takes and the result check accepts.
    #[test]
    fn the_widest_clearance_a_plan_can_ask_for_is_one_the_engine_takes() {
        let book = hotend_settings::RuleBook::builtin().unwrap();
        let widest_brim = 15.0;
        assert!(book.data().brim.limit.max_warp_high_mm as f64 <= widest_brim);
        let widest = widest_brim + 1.0 + book.data().supports.reach_mm;
        assert_eq!(widest, 30.0);
        assert!(widest <= crate::engine::MAX_CLEARANCE_MM);
    }

    #[test]
    fn the_printer_data_give_the_bed_limit_the_slots_and_the_keepout() {
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let (limit, feeds) = printer_data(&settings);
        // PLA's limit binds on the textured plate (machine and plate allow 120 C).
        assert!(limit < 120, "{limit}");
        assert_eq!(
            feeds
                .iter()
                .filter(|feed| feed.slot.parse::<u8>().is_ok())
                .count(),
            16
        );
        let main = feeds
            .iter()
            .find(|feed| feed.slot == "external_main")
            .unwrap();
        assert!(main.main);
        let aux = feeds
            .iter()
            .find(|feed| feed.slot == "external_auxiliary")
            .unwrap();
        assert!(!aux.main);
        let zones = keepouts(&settings.printer_id);
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].id, "start_load_line");
        assert_eq!((zones[0].min, zones[0].max), ([55.0, 0.0], [145.0, 8.0]));
    }

    fn proven(material_id: &str) -> ProvenBaseline {
        ProvenBaseline {
            printer_id: "bambu-x2d".into(),
            plate_type: "textured-pei".into(),
            material_id: material_id.into(),
            printed_on: "2026-11-17".into(),
            source: "a ring that held".into(),
            values: super::super::baseline::BaselineFields {
                level: 1,
                brim_kind: "outer".into(),
                brim_width_mm: 8,
                first_layer_wall_speed_mm_s: 15,
                first_layer_infill_speed_mm_s: 25,
                first_layer_bed_c: 65,
                layers_bed_c: 60,
                part_fan_off_layers: 4,
                aux_fan_first_layers_pct: 0,
                aux_fan_max_pct: 20,
                wall_loops: 4,
            },
            recorded_at_ms: 1,
        }
    }

    #[test]
    fn a_proven_baseline_is_a_floor_of_the_plan_and_part_of_its_basis() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let alone = PlanBasis::new(&settings, facts.clone(), pieces(&facts));
        let basis = alone
            .clone()
            .with_baseline(Some(proven(&settings.material.id)));
        let rules = alone.plan().unwrap();
        let computed = basis.plan().unwrap();
        assert_ne!(rules.sha256, computed.sha256);
        let value = |field: Field| computed.plan.value(field).unwrap();
        assert_eq!(value(Field::BrimWidth).whole(), Some(8));
        assert_eq!(value(Field::FirstLayerWallSpeed).whole(), Some(15));
        assert_eq!(value(Field::FirstLayerBed).whole(), Some(65));
        assert_eq!(value(Field::PartFanOffLayers).whole(), Some(4));
        assert_eq!(value(Field::WallLoops).whole(), Some(4));
        assert_eq!(value(Field::BrimGap), Setting::Decimal(0.0));
        assert_eq!(required_clearance(&computed.plan), 9.0);
        // The basis with its baseline is stored, and an old record without one still reads.
        let text = serde_json::to_value(&basis).unwrap();
        assert_eq!(
            text["baseline"]["values"]["adhesion.brim_width_mm"],
            json!(8)
        );
        let mut old = serde_json::to_value(&alone).unwrap();
        assert!(old.get("baseline").is_none());
        old.as_object_mut().unwrap().remove("baseline");
        let read: PlanBasis = serde_json::from_value(old).unwrap();
        assert_eq!(read.plan().unwrap().sha256, rules.sha256);
        // The label is not part of the plan: another label, the same plan.
        let mut relabelled = proven(&settings.material.id);
        relabelled.source = "the same print, other words".into();
        let other = alone
            .clone()
            .with_baseline(Some(relabelled))
            .plan()
            .unwrap();
        assert_eq!(other.sha256, computed.sha256);
        // A baseline of another material is no floor of this plate.
        let foreign = alone
            .with_baseline(Some(proven("petg-generic")))
            .plan()
            .unwrap();
        assert_eq!(foreign.sha256, rules.sha256);
    }

    #[test]
    fn the_plan_view_says_where_every_value_came_from() {
        let facts = ring_facts();
        let mut settings = settings();
        settings.plate_type = Some("textured-pei".into());
        let entry = proven(&settings.material.id);
        let basis = PlanBasis::new(&settings, facts.clone(), pieces(&facts))
            .with_baseline(Some(entry.clone()));
        let computed = basis.plan().unwrap();
        let baseline = Some(&entry);
        let origin_of =
            |field: Field| origin(computed.plan.decision(field).unwrap(), baseline, None);
        assert_eq!(
            origin_of(Field::BrimWidth),
            "proven on your printer (2026-11-17, a ring that held)"
        );
        assert_eq!(
            origin_of(Field::FirstLayerWallSpeed),
            origin_of(Field::BrimWidth)
        );
        // The card already gives the ring 65 C at its own level: the rule says so.
        assert_eq!(origin_of(Field::FirstLayerBed), "rule CARD");
        assert_eq!(origin_of(Field::BrimGap), "rule FIT-2");
        assert_eq!(origin_of(Field::PlateType), "your settings");
        assert!(!origin_of(Field::BrimWidth).contains("choice"));
        assert_eq!(origin_of(Field::Process), "the intent (INT-1)");
        assert_eq!(origin_of(Field::SpeedCap), "the installed profile");
        let assumptions = assumptions(&basis, &computed.plan, false);
        assert!(
            assumptions
                .iter()
                .any(|notice| notice.code == "proven_baseline")
        );
    }
}
