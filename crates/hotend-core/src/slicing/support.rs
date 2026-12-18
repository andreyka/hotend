//! At most one alternate orientation. Geometric projection chooses a trial,
//! only independently verified deposited paths can select it.
use super::orientation::{Performance, evidence};
use crate::slicer::{SUPPORTS_AT_EDGE, SliceSummary, ToolpathAssessment};
use serde_json::Value;

pub const SOURCE: [f64; 3] = [0., 0., 1.];

pub fn same_up(a: [f64; 3], b: [f64; 3]) -> bool {
    a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

fn direction(c: &Value) -> Option<[f64; 3]> {
    let u: [f64; 3] = serde_json::from_value(c.get("up")?.clone()).ok()?;
    ((u.iter().map(|x| x * x).sum::<f64>() - 1.).abs() < 1e-6).then_some(u)
}

/// Exclude weak flexures, mating faces, manual directions and unreachable beds.
/// A broad face that substantially shortens the projected distance to the bed
/// may be worth a real slice even when both faces have the same overhang area.
fn candidate(up: [f64; 3], list: &[Value], support: f64) -> Option<[f64; 3]> {
    if !support.is_finite() || support < 30. {
        return None;
    }
    let current = list
        .iter()
        .find(|c| direction(c).is_some_and(|dir| same_up(dir, up)))?;
    let contact = current.get("contact")?.as_f64()?;
    let projection = current.get("support_projection_mm3")?.as_f64()?;
    if projection <= 0. || contact < 1. || current.get("recommended")? != true {
        return None;
    }
    list.iter()
        .filter_map(|c| {
            let dir = direction(c)?;
            let area = c.get("contact")?.as_f64()?;
            let height = c.get("height")?.as_f64()?;
            let volume = c.get("support_projection_mm3")?.as_f64()?;
            (!same_up(dir, up)
                && c.get("source")? == "face"
                && c.get("fits_reach")? == true
                && c.get("above_preferred_height").is_none()
                && c.get("weak_snaps")?.as_u64()? == 0
                && c.get("fit_overhang")?.as_f64()? == 0.
                && area >= 20.
                && area + 1e-6 >= contact
                && height > 0.
                && height <= 2. * area.sqrt()
                && volume >= 0.
                && volume <= 0.8 * projection)
                .then_some((volume, dir))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, dir)| dir)
}

/// Keep the original-pose comparison when applicable. An automatic face that
/// won a prior comparison must not start another search on reslice.
pub fn trial(
    up: [f64; 3],
    list: &[Value],
    source_ok: bool,
    first: &SliceSummary,
) -> Option<[f64; 3]> {
    evidence(first)?;
    if list.iter().any(|c| {
        c.get("recommended").is_some_and(|v| v == true)
            && direction(c).is_none_or(|dir| !same_up(dir, up))
    }) {
        return None;
    }
    if !same_up(up, SOURCE) && source_ok {
        return Some(SOURCE);
    }
    candidate(up, list, first.toolpath.as_ref()?.support_filament_mm?)
}

fn no_new_risk(a: &SliceSummary, b: &SliceSummary) -> bool {
    !b.warnings.iter().any(|w| {
        (matches!(w.code.as_str(), SUPPORTS_AT_EDGE | "printed_outside_parts")
            || w.code.starts_with("toolpath_"))
            && !a.warnings.iter().any(|old| old.code == w.code)
    })
}

fn saves_support(
    a: Performance,
    b: Performance,
    before: &ToolpathAssessment,
    after: &ToolpathAssessment,
) -> Option<&'static str> {
    let old = before.support_filament_mm?;
    let new = after.support_filament_mm?;
    let size = after.max_size_delta_mm?;
    let previous = before.max_size_delta_mm?;
    // Allow differences inside half a standard nozzle in XY and half
    // a 0.2 mm layer in Z. Larger existing errors may never grow.
    // The contact raster uses 6 samples/mm. Symmetric ends can differ by one
    // boundary pixel after rotation and rounding, even for the same diameter.
    const PIXEL_MM2: f64 = 1. / 36.;
    let stable = size
        .into_iter()
        .zip(previous)
        .zip([0.2, 0.2, 0.1])
        .all(|((d, prev), tol)| d <= prev.max(tol) + 1e-6);
    (old.is_finite()
        && new.is_finite()
        && new >= 0.
        && old - new >= 20.
        && new <= 0.9 * old
        && b.grams + 0.03 <= a.grams
        && b.seconds <= 1.02 * a.seconds
        && b.contact_mm2 + PIXEL_MM2 + 1e-9 >= a.contact_mm2
        && b.contact_mm2 >= 20.
        && after.first_layer_islands? <= before.first_layer_islands?
        && after.smallest_island_mm2? >= before.smallest_island_mm2?.min(20.)
        && b.unsupported <= a.unsupported
        && b.uncovered <= a.uncovered
        && !b.dimensions_flagged
        && stable
        && after.max_position_delta_mm? <= before.max_position_delta_mm?.max(0.1))
    .then_some("less support and lower total filament use")
}

/// Shared with the offline adapter. The geometric proxy never enters the decision.
pub fn reason(first: &SliceSummary, second: &SliceSummary, source: bool) -> Option<&'static str> {
    let (a, b) = (evidence(first)?, evidence(second)?);
    // Each pose has its own proven adhesion plan. The same physical build
    // plate can legitimately use different first-layer temperatures.
    let (old, new) = (first.bed.as_ref()?, second.bed.as_ref()?);
    if first.slicer != second.slicer
        || old.id != new.id
        || old.plate_type != new.plate_type
        || !no_new_risk(first, second)
    {
        return None;
    }
    let saved = saves_support(a, b, first.toolpath.as_ref()?, second.toolpath.as_ref()?);
    saved.or_else(|| if source { a.prefer_original(b) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slicer::{FilamentUse, SliceBed, SliceWarning, SlicerInfo};
    use serde_json::json;

    fn measured(support: f64, grams: f64) -> SliceSummary {
        SliceSummary {
            status: "ok".into(),
            output: "file".into(),
            sha256: "a".repeat(64),
            time_s: 900.,
            filament: vec![FilamentUse {
                slot: 1,
                grams,
                metres: grams / 3.,
                nozzle_id: 1,
            }],
            layers: 50,
            bed: Some(SliceBed {
                id: "textured-pei".into(),
                plate_type: "Textured PEI".into(),
                temperature_c: Some(60.),
            }),
            warnings: vec![SliceWarning {
                code: "print_settings_proven".into(),
                message: String::new(),
            }],
            slicer: SlicerInfo {
                name: "Bambu Studio".into(),
                version: "02.09.01.70".into(),
            },
            proof_ms: None,
            toolpath: Some(ToolpathAssessment {
                support_filament_mm: Some(support),
                first_layer_contact_mm2: Some(200.),
                first_layer_islands: Some(1),
                smallest_island_mm2: Some(200.),
                unsupported_islands: Some(0),
                pieces_expected: 1,
                pieces_compared: 1,
                max_size_delta_mm: Some([0.05, 0.05, 0.]),
                max_position_delta_mm: Some(0.01),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn only_try_stable_reachable_faces_with_lower_projected_support() {
        let current =
            json!({"up":SOURCE, "contact":200., "support_projection_mm3":600., "recommended":true});
        let dir = [0., 0., -1.];
        let alt = json!({"up":dir,"source":"face","fits_reach":true,"weak_snaps":0,"fit_overhang":0.,"height":18.,"support_projection_mm3":250.,"contact":200.});
        let good = measured(100., 12.);
        let list = [current.clone(), alt.clone()];
        assert_eq!(trial(SOURCE, &list, true, &good), Some(dir));
        // The promoted pose differs from the automatic geometry recommendation.
        assert_eq!(trial(dir, &list, true, &good), None);
        assert_eq!(trial(SOURCE, &list, true, &measured(10., 12.)), None);
        for (key, value) in [
            ("weak_snaps", json!(1)),
            ("fit_overhang", json!(2.)),
            ("support_projection_mm3", json!(500.)),
            ("support_projection_mm3", Value::Null),
            ("contact", json!(199.)),
            ("height", json!(100.)),
            ("above_preferred_height", json!(true)),
            ("fits_reach", json!(false)),
            ("up", json!([0., 0., 0.])),
            ("source", json!("preferred")),
        ] {
            let mut bad = alt.clone();
            bad[key] = value;
            assert_eq!(
                trial(SOURCE, &[current.clone(), bad], true, &good),
                None,
                "{key}"
            );
        }
    }

    #[test]
    fn compare_proven_plans_for_the_same_plate_even_if_bed_heat_differs() {
        let a = measured(390., 14.);
        let mut b = measured(170., 13.);
        if let Some(plate) = b.bed.as_mut() {
            plate.temperature_c = Some(65.);
        }
        assert!(reason(&a, &b, false).is_some());
        if let Some(plate) = b.bed.as_mut() {
            plate.id = "different".into();
        }
        assert!(reason(&a, &b, false).is_none());
        if let Some(plate) = b.bed.as_mut() {
            plate.id = "textured-pei".into();
            plate.plate_type = "Other surface".into();
        }
        assert!(reason(&a, &b, false).is_none());
    }

    #[test]
    fn require_actual_support_and_total_savings_and_protect_adhesion() {
        let a = measured(380., 14.);
        let b = measured(150., 13.4);
        assert!(reason(&a, &b, false).is_some());
        let mut rounded = b.clone();
        if let Some(paths) = rounded.toolpath.as_mut() {
            paths.first_layer_contact_mm2 = Some(200. - 1. / 36.);
        }
        assert!(reason(&a, &rounded, false).is_some());
        if let Some(paths) = rounded.toolpath.as_mut() {
            paths.first_layer_contact_mm2 = Some(200. - 2. / 36.);
        }
        assert!(reason(&a, &rounded, false).is_none());
        assert!(reason(&a, &measured(150., 14.1), false).is_none());
        assert!(reason(&a, &measured(365., 13.), false).is_none());
        for defect in 0..12 {
            let mut c = b.clone();
            let Some(p) = c.toolpath.as_mut() else {
                unreachable!()
            };
            match defect {
                0 => p.support_filament_mm = None,
                1 => p.first_layer_contact_mm2 = Some(185.),
                2 => p.unsupported_islands = Some(1),
                3 => p.islands_without_brim = Some(1),
                4 => p.max_size_delta_mm = Some([0., 0., 0.19]),
                5 => p.first_layer_islands = Some(2),
                6 => p.smallest_island_mm2 = Some(10.),
                7 => c.warnings.clear(),
                8 => c.warnings.push(SliceWarning {
                    code: SUPPORTS_AT_EDGE.into(),
                    message: String::new(),
                }),
                9 => c.time_s = 1000.,
                10 => p.max_position_delta_mm = Some(0.2),
                _ => c.bed = None,
            }
            assert!(reason(&a, &c, false).is_none(), "defect {defect}");
        }
    }
}
