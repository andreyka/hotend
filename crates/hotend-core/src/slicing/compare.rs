//! Bound automatic orientation comparison to one additional slice. Run it in
//! isolation. Only a checked winner can replace the layout used for handoff.
use super::{MAX_SLICE_BYTES, SliceFailure, Slicing, orientation::evidence, support};
use crate::{
    engine::EngineStatus,
    import,
    jobs::JobScope,
    modeling::{ModelingError, PlatePlan, Preparation},
    settings::Settings,
    slicer::{SliceBackend, SliceRequest, SliceSummary, SliceWarning},
    util::json_hash,
};
use serde_json::json;
use std::path::PathBuf;

pub(super) struct Selected {
    pub layout: Preparation,
    pub plan: PlatePlan,
    pub summary: SliceSummary,
    pub profile_hash: String,
    pub output_dir: PathBuf,
}

fn eligible<'a>(prep: &'a Preparation, first: &SliceSummary) -> Option<(&'a str, [f64; 3])> {
    let [o] = prep.orientations.as_slice() else {
        return None;
    };
    let [p] = prep.plates.as_slice() else {
        return None;
    };
    let [piece] = p.items.as_slice() else {
        return None;
    };
    // Do not trade away strength or fit on declared functional faces.
    let source = &o.as_modelled;
    let automatic = prep.status == EngineStatus::Ok
        && prep.unplaced.is_empty()
        && p.index == 1
        && prep.options.test_piece.is_none()
        && prep.options.orientations.is_empty()
        && prep.options.copies.is_empty()
        && o.copies == 1
        && o.part == piece.part
        && matches!(o.source.as_str(), "face" | "as_modelled")
        && o.preferred_by.is_none()
        && o.overridden.is_none();
    if !automatic {
        return None;
    }
    let source_ok = source.get("contact")?.as_f64()? >= 1.
        && source.get("weak_snaps")?.as_array()?.is_empty()
        && source.get("fit_overhang")?.as_f64()? <= 1e-6
        && source.get("height")?.as_f64()? > 0.;
    let up = support::trial(o.up, &o.candidates, source_ok, first)?;
    Some((&o.part, up))
}

fn io(path: &std::path::Path, source: std::io::Error) -> ModelingError {
    ModelingError::Io {
        path: path.to_owned(),
        source,
    }
}

impl Slicing {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn compare_orientation(
        &self,
        scope: &JobScope,
        backend: &dyn SliceBackend,
        settings: &Settings,
        old: &Preparation,
        request: &SliceRequest,
        first: &mut SliceSummary,
    ) -> Result<Option<Selected>, SliceFailure> {
        let (Some((part, up)), Some(current)) = (eligible(old, first), evidence(first)) else {
            return Ok(None);
        };
        let stopped = || scope.cancel.as_ref().is_some_and(|r| *r.borrow());
        if stopped() {
            return Err(ModelingError::Invalid("Slice comparison cancelled.".into()).into());
        }
        let Some(parent) = old.dir.parent() else {
            return Ok(None);
        };
        let trial = tempfile::Builder::new()
            .prefix(".orientation-")
            .tempdir_in(parent)
            .map_err(|e| io(parent, e))?;
        let mut layout =
            match Box::pin(self.modeler.orientation_trial(scope, old, &trial, part, up)).await {
                Ok(p) => p,
                Err(e) if stopped() => return Err(e.into()),
                Err(_) => return Ok(None),
            };
        let ([plate], [pose]) = (layout.plates.as_slice(), layout.orientations.as_slice()) else {
            return Ok(None);
        };
        let [item] = plate.items.as_slice() else {
            return Ok(None);
        };
        if layout.status != EngineStatus::Ok
            || !layout.unplaced.is_empty()
            || !support::same_up(pose.up, up)
            || pose.measures["fit_overhang"].as_f64() != Some(0.)
            || pose.measures["weak_snaps"]
                .as_array()
                .is_none_or(|weak| !weak.is_empty())
            || (up != support::SOURCE
                && pose
                    .facts
                    .as_ref()
                    .and_then(|f| f["fit_at_bed"].as_array())
                    .is_none_or(|faces| !faces.is_empty()))
            || pose.overridden.is_some()
            || item.name != request.pieces[0].name
            || item.nozzle_id != request.pieces[0].nozzle_id
            || !layout.is_current_for(settings)
            || layout.created_at_ms <= old.created_at_ms
        {
            return Ok(None);
        }
        let plan = self.modeler.plate_plan(&layout, 1)?;
        if plan.blocked().is_some()
            || crate::modeling::required_clearance(&plan.computed.plan)
                > layout.clearance_mm.unwrap_or_default() + 1e-9
            || plan.basis.nozzle_diameter_mm != request.nozzle_diameter_mm
        {
            return Ok(None);
        }
        let mut alt = request.clone();
        let Some(file) = layout.plate_file(1) else {
            return Ok(None);
        };
        alt.plate_file = file;
        alt.pieces[0].min = item.bbox.min;
        alt.pieces[0].max = item.bbox.max;
        alt.print_settings = plan.computed.plan.settings.clone();
        if alt.plate_previews.is_some() {
            let (Some(iso), Some(top)) = (layout.plate_view(1, "iso"), layout.plate_view(1, "top"))
            else {
                return Ok(None);
            };
            alt.plate_previews = Some(crate::slicer::PlateRenders {
                iso,
                top,
                thumbnails: layout.plate_thumbnails(1),
            });
        }
        let output = trial.path().join("slice");
        std::fs::create_dir(&output).map_err(|e| io(&output, e))?;
        alt.output_dir = output.clone();
        let compared = backend.slice(alt).await;
        if stopped() {
            return Err(ModelingError::Invalid("Slice comparison cancelled.".into()).into());
        }
        let Ok(mut other) = compared else {
            return Ok(None);
        };
        let Some(original) = evidence(&other) else {
            return Ok(None);
        };
        if other.slicer != first.slicer
            || first.bed.as_ref().map(|b| &b.id) != settings.plate_type.as_ref()
            || other.bed.as_ref().map(|b| &b.id) != settings.plate_type.as_ref()
        {
            return Ok(None);
        }
        let source = up == support::SOURCE;
        let reason = support::reason(first, &other, source);
        let support_note = |slice: &SliceSummary| {
            slice
                .toolpath
                .as_ref()
                .and_then(|tp| tp.support_filament_mm)
                .map(|n| format!(", {n:.0} mm of support filament"))
                .unwrap_or_default()
        };
        let msg = format!(
            "Compared two verified orientations. Prepared {:.0} min, {:.1} g, {:.0} mm² bed contact{}. Alternative {:.0} min, {:.1} g, {:.0} mm² bed contact{}.",
            current.seconds / 60.,
            current.grams,
            current.contact_mm2,
            support_note(first),
            original.seconds / 60.,
            original.grams,
            original.contact_mm2,
            support_note(&other)
        );
        let Some(why) = reason else {
            let tradeoff = if original.uncovered > current.uncovered {
                "The alternative has more contact regions without a nearby brim."
            } else if original.unsupported > current.unsupported {
                "The alternative has more unsupported wall islands."
            } else if original.dimensions_flagged && !current.dimensions_flagged {
                "The alternative has a dimension warning."
            } else {
                "The alternative did not meet all criteria for changing the orientation."
            };
            first.warnings.push(SliceWarning {
                code: "orientation_compared".into(),
                message: format!("{msg} Kept the prepared orientation. {tradeoff}"),
            });
            return Ok(None);
        };
        let chosen = if source { "original" } else { "alternate" };
        // Verify before promotion and again under the final, recorded path.
        let path = output.clone();
        let name = other.output.clone();
        let expected = other.sha256.clone();
        let verified = tokio::task::spawn_blocking(move || {
            import::resolve_inside(&path, &name, MAX_SLICE_BYTES)
                .ok()
                .and_then(|p| import::sha256_file(&p).ok())
                .is_some_and(|h| h.eq_ignore_ascii_case(&expected))
        })
        .await
        .unwrap_or(false);
        if stopped() {
            return Err(ModelingError::Invalid("Slice comparison cancelled.".into()).into());
        }
        if !verified {
            return Ok(None);
        }
        let profile_hash = json_hash(
            &json!({"plan":plan.computed.sha256,"profile":request.profile,
            "prepared_at_ms":layout.created_at_ms,"verified":other.sha256}),
        )[..16]
            .to_owned();
        let output_dir = parent.join("slice").join(&profile_hash);
        if output_dir.exists() {
            return Ok(None);
        }
        std::fs::rename(&output, &output_dir).map_err(|e| io(&output_dir, e))?;
        if let Err(error) = self
            .modeler
            .promote_trial(old, &mut layout, settings, &plan.computed.sha256)
            .await
        {
            let _ = std::fs::rename(&output_dir, &output);
            return Err(error.into());
        }
        other.warnings.push(SliceWarning {
            code: "orientation_compared".into(),
            message: format!("{msg} Used the {chosen} orientation for {why}."),
        });
        Ok(Some(Selected {
            layout,
            plan,
            summary: other,
            profile_hash,
            output_dir,
        }))
    }
}
