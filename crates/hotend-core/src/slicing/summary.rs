//! The print summary of a version: what its sliced files hold, from the slices of it that
//! are still current, read back within the bounds a slice writes.
//!
//! A slice of a plate is current while (1) the version is laid out as it was sliced
//! (`prepared_at_ms`), (2) the settings give what it was made for (`made_for`, the verdict's
//! one function [`crate::modeling::Modeler::made_for`]), and (3) the plate's plan is the one
//! it was sliced with (`plan_sha256`). Only the newest slice of each plate counts. A record
//! outside the bounds is no slice; one without `made_for`, or made for other settings, gives
//! the one row `slice_other_settings` (the settings are what moved on, the plan with them);
//! a moved layout or plan under the same settings gives `no_slice`.
//!
//! What the core shows of a version ([`PrintRows`]) is composed here: the summary while a
//! slice is current, otherwise the verdict's rows and that one row.

use serde_json::Value;

use super::{STAND_IN_WARNING, SliceSummary, Slicing};
use crate::modeling::summary_text::{self, Planned, PrintRows, Proof, SlicedPlate, SlotUse};
use crate::modeling::{MadeFor, Preparation, VerdictRow};
use crate::store::SliceRecord;

/// The most slices of a version looked at.
const MAX_SLICES_READ: u32 = 256;
/// The most plates of a layout.
const MAX_PLATES: u64 = 64;
/// The most filament slots of one slice.
const MAX_SLOTS: usize = 16;
/// The longest print time read back: thirty days.
const MAX_TIME_S: f64 = 30.0 * 24.0 * 3600.0;
/// The most layers read back.
const MAX_LAYERS: u32 = 100_000;
/// The most metres or grams of one slot read back.
const MAX_AMOUNT: f64 = 100_000.0;

/// The print summary of a version, before merging the model verdict.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrintSummary {
    /// The rows people read while a slice of the version is current; empty otherwise.
    pub rows: Vec<VerdictRow>,
    /// While no slice is current: the one row about the slice that goes under the verdict's
    /// rows (`no_slice` or `slice_other_settings`).
    pub slice_row: Option<VerdictRow>,
    /// The assistant's block while a slice is current.
    pub block: Option<String>,
}

/// Where a version's slices stand.
enum SliceState {
    Current {
        plates: Vec<SlicedPlate>,
        count: u32,
    },
    OtherSettings,
    NoSlice,
}

impl Slicing {
    /// What the core shows of `version`, given its verdict's rows as `version_get` gives them
    /// ([`PrintRows::compose`]).
    pub fn print_rows(
        &self,
        project_id: &str,
        version: u32,
        verdict_rows: &[VerdictRow],
    ) -> Option<PrintRows> {
        let summary = self.print_summary(project_id, version);
        PrintRows::compose(summary.rows, verdict_rows, summary.slice_row)
    }

    /// The summary alone and what the core shows, for a slice's outcome of `version`; the
    /// verdict's rows are the stored version's.
    pub(super) fn outcome_rows(
        &self,
        project_id: &str,
        version: u32,
    ) -> (Vec<VerdictRow>, Option<PrintRows>) {
        let summary = self.print_summary(project_id, version);
        let verdict_rows = self
            .modeler
            .version_detail(project_id, version)
            .map(|detail| detail.verdict_rows)
            .unwrap_or_default();
        let shown = PrintRows::compose(summary.rows.clone(), &verdict_rows, summary.slice_row);
        (summary.rows, shown)
    }

    /// The print summary of `version`. A fault reading the store counts as no slice.
    pub fn print_summary(&self, project_id: &str, version: u32) -> PrintSummary {
        match self.slice_state(project_id, version) {
            SliceState::Current { plates, count } => {
                let Ok(detail) = self.printable_version(project_id, version) else {
                    return PrintSummary {
                        slice_row: summary_text::no_slice_row(),
                        ..PrintSummary::default()
                    };
                };
                let open = self
                    .modeler
                    .guesses_of(project_id, version, &detail.result)
                    .0;
                PrintSummary {
                    rows: crate::modeling::verdict_text::with_guesses(
                        summary_text::rows(&plates, count).unwrap_or_default(),
                        &open,
                    ),
                    slice_row: None,
                    block: summary_text::block(&plates, count),
                }
            }
            SliceState::OtherSettings => PrintSummary {
                slice_row: summary_text::slice_other_settings_row(),
                ..PrintSummary::default()
            },
            SliceState::NoSlice => PrintSummary {
                slice_row: summary_text::no_slice_row(),
                ..PrintSummary::default()
            },
        }
    }

    fn slice_state(&self, project_id: &str, version: u32) -> SliceState {
        let Ok(Some(preparation)) = self.modeler.preparation(project_id, version) else {
            return SliceState::NoSlice;
        };
        let Ok(records) =
            self.modeler
                .store()
                .slices_of_version(project_id, version, MAX_SLICES_READ)
        else {
            return SliceState::NoSlice;
        };
        let current = self
            .modeler
            .settings()
            .ok()
            .and_then(|settings| self.modeler.made_for(&settings).ok());
        let count = u32::try_from(preparation.plates.len()).unwrap_or(u32::MAX);
        let mut seen: Vec<u32> = Vec::new();
        let mut plates: Vec<SlicedPlate> = Vec::new();
        let mut other = false;
        for record in &records {
            // The layout it was sliced from.
            if record.job["prepared_at_ms"].as_i64() != Some(preparation.created_at_ms) {
                continue;
            }
            let Some(index) = plate_index(&record.job, count) else {
                continue;
            };
            // Only the newest slice of each plate counts.
            if seen.contains(&index) {
                continue;
            }
            seen.push(index);
            // Within the bounds a slice writes, or no slice.
            if bounded(record, index, None).is_none() {
                continue;
            }
            let made_for = match record.job.get("made_for") {
                None | Some(Value::Null) => None,
                Some(value) => match serde_json::from_value::<MadeFor>(value.clone()) {
                    Ok(made_for) => Some(made_for),
                    // Not as the one function writes it: no slice.
                    Err(_) => continue,
                },
            };
            // Made for other settings (or not saying what for): that is what moved on, the
            // plan with it.
            if made_for.is_none() || made_for != current {
                other = true;
                continue;
            }
            if let Read::Current(plate) = self.read_plate(record, &preparation, index) {
                plates.push(*plate);
            }
        }
        plates.sort_by_key(|plate| plate.index);
        if !plates.is_empty() {
            SliceState::Current { plates, count }
        } else if other {
            SliceState::OtherSettings
        } else {
            SliceState::NoSlice
        }
    }

    /// One slice record of plate `index`, read within bounds, while its plan is the plate's.
    fn read_plate(&self, record: &SliceRecord, preparation: &Preparation, index: u32) -> Read {
        let reading = crate::modeling::slice_reading(&record.job);
        let Ok(plate_plan) = self
            .modeler
            .sliced_plate_plan(preparation, index, reading.as_ref())
        else {
            return Read::MovedOn;
        };
        let planned = match &record.job["plan_sha256"] {
            Value::String(sliced_with) => {
                if plate_plan.blocked().is_some() || plate_plan.computed.sha256 != *sliced_with {
                    return Read::MovedOn;
                }
                Planned::of(&plate_plan.computed.plan)
            }
            Value::Null => None,
            _ => return Read::OutOfBounds,
        };
        match bounded(record, index, planned) {
            Some(plate) => Read::Current(Box::new(plate)),
            None => Read::OutOfBounds,
        }
    }
}

enum Read {
    Current(Box<SlicedPlate>),
    MovedOn,
    OutOfBounds,
}

/// The plate of a slice's job: a whole number from 1 to the layout's plate count.
fn plate_index(job: &Value, count: u32) -> Option<u32> {
    let index = job["plate"].as_u64()?;
    if index == 0 || index > MAX_PLATES || index > u64::from(count) {
        return None;
    }
    u32::try_from(index).ok()
}

/// A slice record as a sliced plate, when every figure is within what a slice writes:
/// finite numbers in sane ranges, each slot once, a known plate type, a material id and
/// family of their fixed forms.
fn bounded(record: &SliceRecord, index: u32, planned: Option<Planned>) -> Option<SlicedPlate> {
    let summary: SliceSummary = serde_json::from_value(record.summary.clone()).ok()?;
    let time_ok =
        summary.time_s.is_finite() && summary.time_s > 0.0 && summary.time_s <= MAX_TIME_S;
    let layers_ok = (1..=MAX_LAYERS).contains(&summary.layers);
    let amount = |value: f64| value.is_finite() && (0.0..=MAX_AMOUNT).contains(&value);
    let mut slots: Vec<u32> = summary.filament.iter().map(|use_| use_.slot).collect();
    slots.sort_unstable();
    slots.dedup();
    let filament_ok = !summary.filament.is_empty()
        && summary.filament.len() <= MAX_SLOTS
        && slots.len() == summary.filament.len()
        && summary.filament.iter().all(|use_| {
            (1..=MAX_SLOTS as u32).contains(&use_.slot) && amount(use_.metres) && amount(use_.grams)
        });
    if !(time_ok && layers_ok && filament_ok) {
        return None;
    }
    let plate_type = match &record.job["plate_type"] {
        Value::Null => None,
        Value::String(token) => {
            hotend_settings::model::PlateType::from_token(token)?;
            Some(token.clone())
        }
        _ => return None,
    };
    let material_id = record.job["material"]["id"].as_str()?;
    hotend_settings::model::MaterialId::parse(material_id)?;
    let family = record.job["material"]["family"].as_str()?;
    let family_ok = !family.is_empty()
        && family.len() <= 32
        && family
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !family_ok {
        return None;
    }
    let warned = |code: &str| summary.warnings.iter().any(|warning| warning.code == code);
    let proof = if warned(STAND_IN_WARNING) {
        Proof::StandIn
    } else if warned("print_settings_proven") {
        Proof::Passed
    } else {
        Proof::NotChecked
    };
    Some(SlicedPlate {
        index,
        plate_type,
        material_id: material_id.to_owned(),
        family: family.to_owned(),
        time_s: summary.time_s,
        layers: summary.layers,
        filament: summary
            .filament
            .iter()
            .map(|use_| SlotUse {
                slot: use_.slot,
                metres: use_.metres,
                grams: use_.grams,
            })
            .collect(),
        proof,
        planned,
    })
}
