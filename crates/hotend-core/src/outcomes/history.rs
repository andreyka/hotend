//! The sticking history of a printer, plate and material: what the person's reports of
//! prints that did not stick or lifted say about the sticking level the print settings rules
//! start from (their `history` input).
//!
//! Guarantees:
//! - Only the newest report of each print counts, of a print that went to a real printer
//!   (never the simulated one) and was sliced for a chosen plate, whose job keeps a decision
//!   from its confirmation with a sticking level (`adhesion.level`). A report without one
//!   never counts. Whole parts and test pieces count alike; the level counted is the one in
//!   that job's decision. Reports of every project count.
//! - Only reports made after the newest marker of the printer, plate and material count (a
//!   person restarts the history with `hotend print history reset`); nothing else lowers
//!   the floor.
//! - A report that a print did not stick (`did_not_stick`) or lifted (`lifted`), at level L,
//!   raises the floor to L + 1, at most 3; the floor is the highest such. No other defect
//!   counts. The highest level of a print reported fine is kept as the proven level.
//! - The floor is named in fixed words: how many reports and the newest day
//!   ([`PrintHistory::reason`]); never the person's words.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{Decision, proofs::day_of};
use crate::store::{Store, StoreError};

/// The highest floor history gives: level 3 is "ask".
pub const MAX_HISTORY_LEVEL: u8 = 3;
/// The defects that say a print did not stay on the plate.
pub const ADHESION_DEFECTS: [&str; 2] = ["did_not_stick", "lifted"];

/// The sticking history of a printer, plate and material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintHistory {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    /// The floor of the sticking level (0: none).
    pub min_level: u8,
    /// The highest level of a print reported fine; `None` without one.
    #[serde(default)]
    pub proven_level: Option<u8>,
    /// How many reports of prints that did not stick or lifted raise the floor.
    pub reports: u32,
    /// The day of the newest of them, `YYYY-MM-DD`; `None` without one.
    #[serde(default)]
    pub newest_day: Option<String>,
    /// When the history was last restarted (milliseconds), and its day.
    #[serde(default)]
    pub reset_at_ms: Option<i64>,
    #[serde(default)]
    pub reset_day: Option<String>,
}

impl PrintHistory {
    /// The floor's reason in fixed words: "2 reports that a print did not stick or lifted on
    /// this printer, plate and material, the newest on 2026-12-01"; `None` without a floor.
    pub fn reason(&self) -> Option<String> {
        reason(self.reports, self.newest_day.as_deref()?, self.min_level)
    }
}

/// The fixed words of a floor from `reports` reports, the newest on `day`.
pub fn reason(reports: u32, day: &str, min_level: u8) -> Option<String> {
    if min_level == 0 || reports == 0 {
        return None;
    }
    Some(if reports == 1 {
        format!(
            "1 report that a print did not stick or lifted on this printer, plate and material, \
             on {day}"
        )
    } else {
        format!(
            "{reports} reports that a print did not stick or lifted on this printer, plate and \
             material, the newest on {day}"
        )
    })
}

/// The sticking level a job's decision names, when it has one.
fn decided_level(store: &Store, job_id: &str) -> Option<u8> {
    let stored = store.print_decision(job_id).ok()??;
    let decision: Decision = serde_json::from_str(&stored).ok()?;
    let level = decision.sticking?.get("adhesion.level")?.as_u64()?;
    u8::try_from(level)
        .ok()
        .filter(|level| *level <= MAX_HISTORY_LEVEL)
}

/// The sticking history of `printer_id`, `plate_type` and `material_id` as the module's
/// guarantees say.
pub fn history_of(
    store: &Store,
    printer_id: &str,
    plate_type: &str,
    material_id: &str,
) -> Result<PrintHistory, StoreError> {
    let reset = store.newest_history_reset(printer_id, plate_type, material_id)?;
    let after = reset.as_ref().map_or(i64::MIN, |reset| reset.created_at_ms);
    let reports = store.print_outcomes_of_key(printer_id, plate_type, material_id, after)?;
    let mut seen = BTreeSet::new();
    let (mut min_level, mut proven_level, mut count, mut newest_day) = (0u8, None, 0u32, None);
    for report in reports {
        // Newest first: the first report of each print is its newest.
        if !seen.insert(report.job_id.clone()) || report.simulated {
            continue;
        }
        let Some(level) = decided_level(store, &report.job_id) else {
            continue;
        };
        let adhesion = report
            .defects
            .iter()
            .any(|defect| ADHESION_DEFECTS.contains(&defect.as_str()));
        if adhesion {
            min_level = min_level.max((level + 1).min(MAX_HISTORY_LEVEL));
            count += 1;
            newest_day.get_or_insert_with(|| day_of(report.created_at_ms));
        } else if report.outcome == "fine" {
            proven_level = Some(proven_level.map_or(level, |best: u8| best.max(level)));
        }
    }
    Ok(PrintHistory {
        printer_id: printer_id.to_owned(),
        plate_type: plate_type.to_owned(),
        material_id: material_id.to_owned(),
        min_level,
        proven_level,
        reports: count,
        newest_day,
        reset_day: reset.as_ref().map(|reset| day_of(reset.created_at_ms)),
        reset_at_ms: reset.map(|reset| reset.created_at_ms),
    })
}

/// The floor of the sticking level alone, for a plan: as [`history_of`], but a job's decision
/// is read only for a report that can raise the floor (a print that did not stick or lifted).
pub fn floor_of(
    store: &Store,
    printer_id: &str,
    plate_type: &str,
    material_id: &str,
) -> Result<u8, StoreError> {
    let reset = store.newest_history_reset(printer_id, plate_type, material_id)?;
    let after = reset.as_ref().map_or(i64::MIN, |reset| reset.created_at_ms);
    let reports = store.print_outcomes_of_key(printer_id, plate_type, material_id, after)?;
    Ok(floor_from(&reports, |job_id| decided_level(store, job_id)))
}

/// The floor `reports` (newest first) give, with `level_of` the sticking level of a job's
/// decision; called only for the newest report of a real print that did not stick or lifted.
fn floor_from(
    reports: &[crate::store::PrintOutcomeRecord],
    mut level_of: impl FnMut(&str) -> Option<u8>,
) -> u8 {
    let mut seen = BTreeSet::new();
    let mut floor = 0;
    for report in reports {
        if !seen.insert(report.job_id.clone()) || report.simulated {
            continue;
        }
        let adhesion = report
            .defects
            .iter()
            .any(|defect| ADHESION_DEFECTS.contains(&defect.as_str()));
        if !adhesion {
            continue;
        }
        if let Some(level) = level_of(&report.job_id) {
            floor = floor.max((level + 1).min(MAX_HISTORY_LEVEL));
        }
    }
    floor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::PrintOutcomeRecord;

    fn report(job: &str, outcome: &str, defects: &[&str]) -> PrintOutcomeRecord {
        PrintOutcomeRecord {
            id: job.to_owned(),
            job_id: job.to_owned(),
            project_id: "p".into(),
            version: 1,
            slice_sha256: "ff".into(),
            test_piece: None,
            printer_id: "bambu-x2d".into(),
            plate_type: Some("textured-pei".into()),
            material_id: "pla-generic".into(),
            nozzle_mm: 0.4,
            calibration_sha256: None,
            delivery: "export_to_folder".into(),
            simulated: false,
            outcome: outcome.into(),
            defects: defects.iter().map(|defect| (*defect).to_owned()).collect(),
            rows: Vec::new(),
            words: String::new(),
            created_at_ms: 1,
        }
    }

    /// For a plan, a job's decision is read only for a report of a print that did not stick
    /// or lifted: a fine print and a stringy one are never read.
    #[test]
    fn the_floor_reads_decisions_only_for_reports_that_can_raise_it() {
        let reports = [
            report("a", "fine", &[]),
            report("b", "defects", &["stringing"]),
            report("c", "defects", &["lifted"]),
            report("d", "failed", &["did_not_stick"]),
        ];
        let mut read = Vec::new();
        let floor = floor_from(&reports, |job| {
            read.push(job.to_owned());
            Some(1)
        });
        assert_eq!(floor, 2);
        assert_eq!(read, ["c", "d"]);
    }
}
