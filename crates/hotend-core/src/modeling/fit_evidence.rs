//! Dimension readings from hotend_fit.calibration. The engine uses them when it designs a
//! fit. They are advisory at print time: the gauge did not record the slicer settings,
//! so these readings cannot supply a FitSignature or a second geometry correction.

use std::collections::BTreeSet;

use hotend_settings::facts::{FitSide, PlateFacts};
use serde::Deserialize;
use serde_json::Value;

use crate::profiles::{PrinterProfile, fitted_nozzle_diameter};
use crate::settings::Settings;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    protocol: u8,
    printer_id: String,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    material: String,
    nozzle_id: i64,
    nozzle_diameter: f64,
    hole_offset: Quantity,
    peg_offset: Quantity,
    xy_shrink: Quantity,
    z_shrink: Quantity,
    min_clearance: Quantity,
}

impl Entry {
    fn valid(&self) -> bool {
        (1..=64).contains(&self.material.chars().count())
            && self.nozzle_diameter > 0.0
            && self.nozzle_diameter <= 2.0
            && self.hole_offset.valid((-1.0, 1.0))
            && self.peg_offset.valid((-1.0, 1.0))
            && self.xy_shrink.valid((-0.05, 0.05))
            && self.z_shrink.valid((-0.05, 0.05))
            && self.min_clearance.valid((0.0, 1.0))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Quantity {
    value: f64,
    sigma: f64,
    provenance: String,
    measured_at: Option<String>,
}

impl Quantity {
    fn measured(&self) -> bool {
        matches!(self.provenance.as_str(), "measured" | "calibrated")
    }

    fn valid(&self, (low, high): (f64, f64)) -> bool {
        (low..=high).contains(&self.value)
            && (0.0..=high - low).contains(&self.sigma)
            && (self.measured()
                || matches!(self.provenance.as_str(), "standard" | "guessed" | "style"))
            && self
                .measured_at
                .as_deref()
                .map_or(!self.measured(), |date| {
                    date.get(..10)
                        .is_some_and(|day| day.parse::<jiff::civil::Date>().is_ok())
                        && (date.parse::<jiff::Timestamp>().is_ok()
                            || date.parse::<jiff::civil::DateTime>().is_ok())
                })
    }
}

/// Only the dated readings of the matching material and nozzle. Never stored in the
/// print settings. The five slots use the order of hotend_fit.calibration.QUANTITIES.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FitEvidence([Option<Quantity>; 5]);

impl FitEvidence {
    pub(crate) fn matching(
        settings: &Settings,
        profile: &PrinterProfile,
        table: &Value,
    ) -> Option<Self> {
        let table = Table::deserialize(table).ok()?;
        if table.protocol != 0
            || table.printer_id != settings.printer_id
            || profile.id != table.printer_id
        {
            return None;
        }
        let main = profile.main_nozzle()?.id;
        let mut unique = BTreeSet::new();
        let mut matched = None;
        for entry in table.entries {
            if !entry.valid() || !unique.insert((entry.material.clone(), entry.nozzle_id)) {
                return None;
            }
            if entry.material == settings.material.id
                && entry.nozzle_id == main
                && (entry.nozzle_diameter - fitted_nozzle_diameter(settings)).abs() <= 1e-6
            {
                let values = [
                    entry.hole_offset,
                    entry.peg_offset,
                    entry.xy_shrink,
                    entry.z_shrink,
                    entry.min_clearance,
                ];
                if values.iter().any(Quantity::measured) {
                    matched = Some(Self(values.map(|q| q.measured().then_some(q))));
                }
            }
        }
        matched
    }

    pub(crate) fn summary(&self) -> (usize, Option<&str>) {
        let days = self
            .0
            .iter()
            .flatten()
            .filter_map(|q| q.measured_at.as_deref()?.get(..10));
        (days.clone().count(), days.max())
    }

    /// Only relate a gauge to an actual mating face of the same kind. A plate may have
    /// both. These are observations on the gauge, not a prediction for the entire part.
    pub(crate) fn bed_warning(&self, facts: &PlateFacts) -> Option<String> {
        let contacts = [
            (FitSide::Inside, "hole", -2.0_f64),
            (FitSide::Outside, "peg", 2.0),
        ];
        let effects = self
            .0
            .iter()
            .zip(contacts)
            .filter_map(|(q, (side, name, factor))| {
                let q = q.as_ref()?;
                let contact = facts
                    .pieces()
                    .iter()
                    .any(|piece| piece.fit_at_bed.iter().any(|fit| fit.side == side));
                contact.then(|| format!("{name} diameter {:+.3} mm", q.value * factor))
            })
            .collect::<Vec<_>>();
        if effects.is_empty() {
            return None;
        }
        Some(format!(
            "A mating surface touches the build plate. The matching gauge differed from its drawing by {}. First-layer spread can change the fit. For a tight fit, try a small test piece first.",
            effects.join(", ")
        ))
    }

    /// Changes are measured minus drawn. Offsets in the table are *per side*, positive
    /// for an undersized hole or an oversized peg. Convert both mean and spread.
    pub(crate) fn note(&self) -> String {
        let fields = [
            ("hole diameter change", -2.0_f64, "mm"),
            ("peg diameter change", 2.0, "mm"),
            ("XY shrinkage", 100.0, "%"),
            ("Z shrinkage", 100.0, "%"),
            ("minimum clearance", 1.0, "mm"),
        ];
        let values = self
            .0
            .iter()
            .zip(fields)
            .filter_map(|(q, (label, factor, unit))| {
                let q = q.as_ref()?;
                Some(format!(
                    "{label} {:.3} ± {:.3} {unit}",
                    q.value * factor,
                    q.sigma * factor.abs()
                ))
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Gauge readings for this printer, material and nozzle show {values}. The spread is estimated. The gauge did not record the plate or slicer settings."
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::modeling::{Preparation, PrepareOptions};
    use serde_json::json;

    #[test]
    fn measured_offsets_reach_plan_and_review_without_changing_the_slice() {
        let (dir, modeler, project) = crate::testutil::offline_version(&json!({}));
        let settings = Settings {
            plate_type: Some("textured-pei".into()),
            ..Settings::default()
        };
        let facts: Value = serde_json::from_str(include_str!(
            "../../../../python/tests/engine/data/ring-gauge-facts.json"
        ))
        .unwrap();
        modeler
            .store
            .set_setting(
                crate::settings::SETTINGS_KEY,
                &crate::settings::for_storage(&settings),
            )
            .unwrap();
        let mut preparation: Preparation = serde_json::from_value(json!({
            "project_id": project, "version": 1, "printer_id": settings.printer_id,
            "material_id": settings.material.id, "material_family": "PLA", "options": PrepareOptions::default(),
            "status": "ok", "orientations": [], "unplaced": [], "checks": [], "warnings": [],
            "created_at_ms": 1, "dir": dir.path(), "plates": [{
                "index": 1, "size":[256,256], "facts": facts, "items": [{
                    "name":"ring","part":"ring","copy":1,"nozzle_id":1,"quarter_turn":false,
                    "transform":[1,0,0,0,0,1,0,0,0,0,1,0], "bbox":{"min":[0,0,0],"max":[69,69,5]}
                }]
            }]
        })).unwrap();
        let view = |prep: &Preparation| {
            modeler
                .current_plate_plan(prep, 1)
                .unwrap()
                .view(prep, None)
        };
        let before = view(&preparation);
        assert!(before.blocked.is_none());
        assert!(
            before
                .assumptions
                .iter()
                .any(|n| n.code == "no_calibration")
        );
        let guessed = json!({"value":0.003, "sigma":0.002, "provenance":"guessed"});
        let table = json!({"protocol":0,"printer_id":settings.printer_id,"entries":[{
            "material":settings.material.id,"nozzle_id":1,"nozzle_diameter":0.4,
            "hole_offset":{"value":0.08,"sigma":0.04,"provenance":"measured","measured_at":"2026-12-02T15:40:00Z"},
            "peg_offset":guessed, "xy_shrink":guessed,"z_shrink":guessed,"min_clearance":guessed
        }]});
        let path = dir.path().join("calibration/bambu-x2d.json");
        std::fs::write(&path, table.to_string()).unwrap();
        let after = view(&preparation);
        assert_eq!(after.sha256, before.sha256);
        assert_eq!(after.decisions, before.decisions);
        assert!(after.assumptions.iter().all(|n| n.code != "no_calibration"));
        let note = &after
            .notes
            .iter()
            .find(|n| n.code == "gauge_measurements")
            .unwrap()
            .sentence;
        assert!(
            note.contains("hole diameter change -0.160 ± 0.080 mm"),
            "{note}"
        );
        assert!(!note.contains("peg"), "{note}");
        assert!(
            after
                .warnings
                .iter()
                .any(|n| n.code == "fit_on_first_layer" && n.sentence.contains("-0.160 mm"))
        );
        let replay = modeler.sliced_plate_plan(&preparation, 1, None).unwrap();
        assert_eq!(replay.computed.sha256, before.sha256);
        assert_eq!(replay.fit_warning().unwrap().0, "fit_on_first_layer");
        // An external face alone cannot use an internal measurement.
        let facts = preparation.plates[0].facts.as_mut().unwrap();
        facts["pieces"][0]["fit_at_bed"][0]["side"] = json!("outside");
        assert!(
            view(&preparation)
                .warnings
                .iter()
                .all(|n| n.code != "fit_on_first_layer")
        );
        // A swapped nozzle, unrelated material, malformed value or duplicate entry never
        // becomes measured evidence in either the design brief or the plan.
        for (pointer, value) in [
            ("/protocol", json!(2)),
            ("/printer_id", json!("other")),
            ("/entries/0/nozzle_id", json!(0)),
            ("/entries/0/nozzle_diameter", json!(0.6)),
            ("/entries/0/material", json!("pla-basic")),
            ("/entries/0/hole_offset/sigma", json!(-0.1)),
            ("/entries/0/hole_offset/value", json!("0.04")),
            ("/entries/0/hole_offset/measured_at", json!("2026-99-01")),
            ("/entries/0/hole_offset/provenance", json!("guessed")),
            (
                "/entries",
                json!([table["entries"][0], table["entries"][0]]),
            ),
        ] {
            let mut other = table.clone();
            *other.pointer_mut(pointer).unwrap() = value;
            std::fs::write(&path, other.to_string()).unwrap();
            let now = view(&preparation);
            assert!(
                now.assumptions.iter().any(|n| n.code == "no_calibration"),
                "{pointer}"
            );
            assert!(
                crate::brief::brief(&settings, Some(&other), &[]).contains("fits = guessed"),
                "{pointer}"
            );
        }
        assert!(
            crate::brief::brief(&settings, Some(&table), &[])
                .contains("1 of 5 values, last on 2026-12-02")
        );
    }
}
