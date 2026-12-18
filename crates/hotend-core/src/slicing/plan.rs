//! Re-evaluate the reviewed plan before print confirmation or project delivery.

use serde_json::Value;

use super::Slicing;
use crate::modeling::ModelingError;

/// A sentence of the plan the print review shows: its code and its text.
pub type ReviewSentence = (&'static str, String);

impl Slicing {
    /// Whether `plan_sha256` is, now, the plan of plate `plate` of the stored layout of a
    /// version under the current settings and proven baseline, and the plan is not blocked.
    /// The review and the confirmation of a print job, and of an editable project, are
    /// refused when it is not.
    /// The plate's current plan as a job is held to it: its hash, and its sentence on
    /// supports when it switches them on (why, and that they add filament and time and are
    /// removed after printing). `None` without a preparation or for a blocked plan.
    /// `test_piece` names the test piece the job was sliced from, whose own layout it is
    /// held to.
    pub fn plan_state(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        test_piece: Option<&str>,
        reading: Option<&crate::modeling::ReadingRecord>,
    ) -> Result<Option<(String, Vec<ReviewSentence>)>, ModelingError> {
        let Some(preparation) = self
            .modeler
            .preparation_of(project_id, version, test_piece)?
        else {
            return Ok(None);
        };
        let current = self
            .modeler
            .sliced_plate_plan(&preparation, plate, reading)?;
        if current.blocked().is_some() {
            return Ok(None);
        }
        // What the print review shows of the plan, in this order: that supports are on, and
        // the note on a flexible material whose hardness is not stated, the measured fit
        // at the first layer and any discrepancy with the current AMS report.
        let plan = &current.computed.plan;
        let supports = plan
            .decision(hotend_settings::model::Field::SupportsEnabled)
            .filter(|decision| decision.value == hotend_settings::model::Value::Flag(true))
            .map(|decision| ("supports_on", decision.sentence.clone()));
        let hardness = plan
            .notes
            .iter()
            .find(|note| note.code == "flexible_hardness_unstated")
            .map(|note| (note.code, note.sentence.clone()));
        let spool = self
            .modeler
            .printer_status()
            .as_ref()
            .and_then(|status| current.spool_warning(status, crate::util::now_ms()));
        let shown = supports
            .into_iter()
            .chain(hardness)
            .chain(current.fit_warning())
            .chain(spool)
            .collect();
        Ok(Some((current.computed.sha256.clone(), shown)))
    }

    /// The sticking settings (the fields a proven baseline holds, by name) of plate `plate`'s
    /// plan of the stored layout of a version, or of its test piece `test_piece`, when that
    /// plan is, now, the plan `plan_sha256` and is not blocked; `None` otherwise.
    pub fn sticking_of(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        test_piece: Option<&str>,
        plan_sha256: &str,
        reading: Option<&crate::modeling::ReadingRecord>,
    ) -> Result<Option<std::collections::BTreeMap<String, Value>>, ModelingError> {
        let Some(preparation) = self
            .modeler
            .preparation_of(project_id, version, test_piece)?
        else {
            return Ok(None);
        };
        let current = self
            .modeler
            .sliced_plate_plan(&preparation, plate, reading)?;
        if current.blocked().is_some() || current.computed.sha256 != plan_sha256 {
            return Ok(None);
        }
        let plan = &current.computed.plan;
        Ok(Some(
            hotend_settings::inputs::Baseline::FIELDS
                .iter()
                .map(|field| {
                    let value = plan
                        .value(*field)
                        .and_then(|value| serde_json::to_value(value).ok())
                        .unwrap_or(Value::Null);
                    (field.as_str().to_owned(), value)
                })
                .collect(),
        ))
    }

    pub fn plan_is_current(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        plan_sha256: &str,
    ) -> Result<bool, ModelingError> {
        // With the proven baseline, as every other plan of the plate is computed, and
        // without a printer's reading.
        Ok(self
            .plan_state(project_id, version, plate, None, None)?
            .is_some_and(|(sha256, _)| sha256 == plan_sha256))
    }
}
