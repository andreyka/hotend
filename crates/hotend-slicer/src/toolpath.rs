//! Compare the model paths of a verified slice with the rigidly placed design.
//! These diagnostics describe the slicer's commands, never a guaranteed physical fit.
use crate::job::{Extent, SliceJob, SliceWarning};
use crate::proof::{ModelEnvelope, SpatialEvidence};
use hotend_core::slicer::ToolpathAssessment;

#[derive(Clone, Copy)]
struct Envelope {
    center: [f64; 2],
    size: [f64; 3],
}

impl Envelope {
    fn from_bounds(bounds: [[f64; 2]; 2], height: f64) -> Self {
        let [[x0, x1], [y0, y1]] = bounds;
        Self {
            center: [(x0 + x1) * 0.5, (y0 + y1) * 0.5],
            size: [x1 - x0, y1 - y0, height],
        }
    }

    fn design(e: &Extent) -> Self {
        Self::from_bounds(
            [[e.min[0], e.max[0]], [e.min[1], e.max[1]]],
            e.max[2] - e.min[2],
        )
    }

    fn offset(&self, other: &Self) -> f64 {
        (self.center[0] - other.center[0])
            .abs()
            .max((self.center[1] - other.center[1]).abs())
    }
}

fn planned(extents: &[Extent]) -> Option<Envelope> {
    if extents.is_empty() || extents.len() > 256 || extents.iter().any(|e| !e.placed) {
        return None;
    }
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for extent in extents {
        for i in 0..3 {
            low[i] = low[i].min(extent.min[i]);
            high[i] = high[i].max(extent.max[i]);
        }
    }
    Some(Envelope::from_bounds(
        [[low[0], high[0]], [low[1], high[1]]],
        high[2] - low[2],
    ))
}

fn compare(report: &mut ToolpathAssessment, plan: Envelope, sliced: Envelope) {
    let worst = report.max_size_delta_mm.get_or_insert([0.; 3]);
    for ((delta, a), b) in worst.iter_mut().zip(plan.size).zip(sliced.size) {
        *delta = delta.max((a - b).abs());
    }
    let offset = report.max_position_delta_mm.get_or_insert(0.);
    *offset = offset.max(plan.offset(&sliced));
    report.pieces_compared += 1;
}

// Numeric object IDs in the file are local to the slicer. Only accept unique,
// reciprocal matches in bed coordinates. Never infer correspondence from list order.
fn compare_pieces(
    report: &mut ToolpathAssessment,
    extents: &[Extent],
    objects: &[ModelEnvelope],
    window: f64,
) {
    if objects.is_empty() || objects.len() > 256 {
        return;
    }
    let plans: Vec<_> = extents.iter().map(Envelope::design).collect();
    let measured: Vec<_> = objects
        .iter()
        .map(|o| Envelope::from_bounds(o.bounds_mm, o.height_mm))
        .collect();
    for p in &plans {
        let mut near = measured.iter().filter(|m| p.offset(m) <= window);
        if let Some(m) = near.next()
            && near.next().is_none()
            && plans.iter().filter(|q| q.offset(m) <= window).count() == 1
        {
            compare(report, *p, *m);
        }
    }
}

fn dimensions(
    extents: &[Extent],
    evidence: &SpatialEvidence,
    xy: f64,
    z: f64,
    report: &mut ToolpathAssessment,
    warnings: &mut Vec<SliceWarning>,
) {
    let Some(plan) = planned(extents) else { return };
    report.planned_size_mm = Some(plan.size);
    report.pieces_expected = extents.len() as u32;
    let (Some(size), Some(bounds)) = (evidence.model_size_mm, evidence.model_bounds_mm) else {
        return;
    };
    let sliced = Envelope::from_bounds(bounds, size[2]);
    if extents.len() == 1 {
        compare(report, plan, sliced);
    } else {
        compare_pieces(report, extents, &evidence.objects, (4. * xy).max(2.));
    }
    let mut worst = report.max_size_delta_mm.unwrap_or_default();
    for ((delta, a), b) in worst.iter_mut().zip(plan.size).zip(sliced.size) {
        *delta = delta.max((a - b).abs());
    }
    let offset = report
        .max_position_delta_mm
        .unwrap_or_default()
        .max(plan.offset(&sliced));
    // Review thresholds allow one nozzle width of XY approximation and a full layer
    // of Z quantization. They are not manufacturing tolerances.
    if worst[0] > xy || worst[1] > xy || worst[2] > z || offset > xy {
        let [dx, dy, dz] = worst;
        warnings.push(SliceWarning::new("toolpath_dimensions",format!(
            "The model paths differ from the prepared layout. Largest size differences in X, Y and Z are {dx:.2}, {dy:.2} and {dz:.2} mm. Largest horizontal centre shift is {offset:.2} mm. Check the slice for missing features or changed placement.")));
    }
    if report.pieces_compared < report.pieces_expected {
        warnings.push(SliceWarning::new("toolpath_partial",format!(
            "Only {} of {} pieces could be matched to model paths. Check each copy in the layer preview before printing.",report.pieces_compared,report.pieces_expected)));
    }
}

pub(crate) fn assess(
    job: &SliceJob,
    evidence: Option<&SpatialEvidence>,
    warnings: &mut Vec<SliceWarning>,
) -> Option<ToolpathAssessment> {
    let Some(e) = evidence else {
        warnings.push(SliceWarning::new("toolpath_unavailable",
            "The path geometry could not be reconstructed. Review first-layer contact, dimensions and supports in the slicer."));
        return None;
    };
    let mut report = ToolpathAssessment {
        first_layer_contact_mm2: e.first_layer_contact_mm2,
        first_layer_islands: e.first_layer_islands,
        smallest_island_mm2: e.smallest_island_mm2,
        islands_without_brim: e.islands_without_brim,
        unsupported_islands: e.unsupported_islands,
        first_unsupported_layer: e.first_unsupported_layer,
        model_size_mm: e.model_size_mm,
        ..Default::default()
    };
    if !job.arrange {
        let xy = job.nozzle_diameter_mm.unwrap_or(0.4);
        let z = job
            .print_settings
            .as_ref()
            .and_then(|s| s.process())
            .map_or(0.25, |p| p.layer_height_hundredths() as f64 / 100.);
        dimensions(&job.extents, e, xy + 0.01, z + 0.01, &mut report, warnings);
    }
    if let Some(count @ 1..) = e.islands_without_brim {
        warnings.push(SliceWarning::new("toolpath_brim_gap",format!(
            "{count} first-layer contact regions have no nearby brim. Check whether the exposed edges need more adhesion or a different orientation.")));
    }
    if let (Some(count @ 1..), Some(layer)) = (e.unsupported_islands, e.first_unsupported_layer) {
        warnings.push(SliceWarning::new("toolpath_support_gap",format!(
            "{count} model regions start without a nearby supporting path, first seen at layer {layer}. Check those layers for bridging or missing support before printing.")));
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(x: f64) -> Extent {
        Extent {
            name: "piece".into(),
            slot: 1,
            min: [x, 3., 0.],
            max: [x + 15., 13., 6.],
            placed: true,
        }
    }
    fn paths() -> SpatialEvidence {
        SpatialEvidence {
            model_size_mm: Some([15.1, 10., 6.1]),
            model_bounds_mm: Some([[5., 20.1], [3., 13.]]),
            ..Default::default()
        }
    }

    #[test]
    fn allows_bead_and_layer_rounding_but_reports_missing_height_or_translation() {
        let mut warnings = vec![];
        for (size, bounds, expect) in [
            (6.1, [5., 20.1], false),
            (4., [5., 20.1], true),
            (6.1, [10., 25.1], true),
        ] {
            let mut e = paths();
            e.model_size_mm.as_mut().unwrap()[2] = size;
            e.model_bounds_mm.as_mut().unwrap()[0] = bounds;
            let mut r = ToolpathAssessment::default();
            dimensions(&[part(5.)], &e, 0.41, 0.21, &mut r, &mut warnings);
            assert_eq!(r.pieces_compared, 1);
            assert_eq!(
                warnings.pop().map(|w| w.code),
                expect.then(|| "toolpath_dimensions".to_string())
            );
        }
    }

    #[test]
    fn catches_one_short_copy_even_when_total_envelope_is_unchanged() {
        let mut warnings = vec![];
        let e = SpatialEvidence {
            model_size_mm: Some([40., 10., 6.]),
            model_bounds_mm: Some([[5., 45.], [3., 13.]]),
            objects: vec![
                ModelEnvelope {
                    object_id: 8,
                    bounds_mm: [[30., 45.], [3., 13.]],
                    height_mm: 4.,
                },
                ModelEnvelope {
                    object_id: 12,
                    bounds_mm: [[5., 20.], [3., 13.]],
                    height_mm: 6.,
                },
            ],
            ..Default::default()
        };
        let mut r = ToolpathAssessment::default();
        dimensions(
            &[part(5.), part(30.)],
            &e,
            0.41,
            0.21,
            &mut r,
            &mut warnings,
        );
        assert_eq!(r.pieces_compared, 2);
        assert_eq!(r.max_size_delta_mm, Some([0., 0., 2.]));
        assert_eq!(warnings[0].code, "toolpath_dimensions");
        let mut r = ToolpathAssessment::default();
        compare_pieces(&mut r, &[part(5.), part(5.)], &e.objects, 2.);
        assert_eq!(r.pieces_compared, 0);
        assert_eq!(r.max_size_delta_mm, None);
    }
}
