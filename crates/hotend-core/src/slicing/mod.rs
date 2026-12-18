//! Slicing, proposal and print-plan checks shared by the facade and the agent.
//!
//! The modeler owns one backend registration for both the dry run and the slice.
//! This service records checked files and pending proposals. Confirmation and
//! delivery remain in `printing`.

mod compare;
pub mod orientation;
mod plan;
mod project;
pub mod summary;
pub mod support;

pub use plan::ReviewSentence;
pub use project::PROJECT_DIR;
pub(crate) use project::ProjectPlan;

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::import;
use crate::jobs::JobScope;
use crate::modeling::{Modeler, ModelingError, Preparation};
use crate::settings::PreviewsMode;
use crate::slicer::{
    HOTEND_MADE_PREVIEWS, PlacedPiece, PlateRenders, SliceBackend, SliceError, SliceRequest,
    SliceSummary, SlicerInstallation,
};
use crate::store::{NewAudit, PendingPrintJob, SliceRecord, Step, StepKind, VersionStatus};
use crate::util::{json_hash, now_ms, truncate};

/// Largest sliced file the core will hash and record.
pub(crate) const MAX_SLICE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

pub(crate) struct Slicing {
    modeler: Arc<Modeler>,
}

impl Slicing {
    pub(crate) fn new(modeler: Arc<Modeler>) -> Self {
        Self { modeler }
    }

    pub(crate) fn modeler(&self) -> &Arc<Modeler> {
        &self.modeler
    }

    fn slice_backend(&self) -> Result<Arc<dyn SliceBackend>, SliceError> {
        self.modeler
            .slice_backend()
            .ok_or(SliceError::NotConfigured)
    }

    /// Slices one plate of version `number` (the caller's chat's current version) with the
    /// injected backend and records the result. The version is laid out on plates first (print preparation) unless it already
    /// is for the printer and material in the settings; the slicer reads the plate's 3MF.
    /// The sliced file is hashed here; a backend that reports a different hash or a file
    /// outside its output folder is refused.
    ///
    /// The plate's print plan is computed (or its stored record checked) first. A plan that
    /// is not blocked gives the slicer Hotend's print settings and its hash goes into the
    /// slice's folder name and record. A blocked plan is refused with its code and sentence,
    /// except by the stand-in slicer, which slices with its own profiles and whose file can
    /// never become a print.
    ///
    /// With `test_piece` the version's test piece of that name is laid out on its own
    /// (`prepare-test/<name>/`) and sliced into a folder of its own; its record names the
    /// piece (`job.test_piece`). The layout and the slices of the whole version stay.
    pub async fn slice_current(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        profile: &str,
        plate: Option<u32>,
        test_piece: Option<&str>,
    ) -> Result<SliceOutcome, SliceFailure> {
        let started = std::time::Instant::now();
        let mut known = SliceAuditFacts::default();
        // On the heap: the slice's state is large, and a caller's stack need not hold it.
        let result = Box::pin(self.slice_plate(
            scope, project_id, number, profile, plate, test_piece, false, &mut known,
        ))
        .await;
        self.audit_slice(project_id, plate.unwrap_or(1), &known, &result);
        let store = self.modeler.store();
        let version = match &result {
            Ok(done) => Some(done.record.version),
            Err(_) => known.version,
        };
        // The slicer's proof is a step of its own, recorded only for a slice that was used.
        if let Ok(done) = &result
            && let Some(proof_ms) = done.summary.proof_ms
        {
            store.timeline_record(
                Step::new(
                    project_id,
                    StepKind::Proof,
                    "proof",
                    std::time::Duration::from_millis(proof_ms),
                )
                .run(scope.run_id.as_deref())
                .version(version),
            );
        }
        store.timeline_record(
            Step::new(project_id, StepKind::Slice, "slice", started.elapsed())
                .run(scope.run_id.as_deref())
                .version(version)
                .ok(result.is_ok()),
        );
        result
    }

    /// Writes the one `slice` audit entry of a slice: identifiers, hashes and the slicer,
    /// never a path, a file's contents or the slicer's words.
    fn audit_slice(
        &self,
        project_id: &str,
        plate: u32,
        known: &SliceAuditFacts,
        result: &Result<SliceOutcome, SliceFailure>,
    ) {
        let mut detail = json!({
            "project_id": project_id,
            "version": known.version,
            "plate": plate,
            "slice_id": known.slice_id,
            "profile_hash": known.slice_id,
            "plan_sha256": known.plan_sha256,
            "slicer": null,
            "slicer_version": null,
            "previews_added_by_hotend": null,
            "sha256": null,
        });
        let (outcome, args_sha256) = match result {
            Ok(done) => {
                detail["version"] = json!(done.record.version);
                detail["slice_id"] = json!(done.record.profile_hash);
                detail["profile_hash"] = json!(done.record.profile_hash);
                detail["slicer"] = json!(truncate(&done.summary.slicer.name, 64));
                detail["slicer_version"] = json!(truncate(&done.summary.slicer.version, 64));
                detail["previews_added_by_hotend"] = json!(
                    done.summary
                        .warnings
                        .iter()
                        .any(|warning| warning.code == HOTEND_MADE_PREVIEWS)
                );
                detail["sha256"] = json!(done.summary.sha256.to_ascii_lowercase());
                ("ok", Some(done.summary.sha256.to_ascii_lowercase()))
            }
            Err(error) => {
                detail["error"] = json!(truncate(error.code(), 64));
                ("failed", None)
            }
        };
        let _ = self.modeler.store().audit(NewAudit {
            project_id: Some(project_id.to_owned()),
            run_id: None,
            kind: "slice",
            name: "slice".to_owned(),
            args_sha256,
            outcome: outcome.to_owned(),
            detail,
        });
    }

    /// [`Self::slice_current`]; `relaid` after the version was laid out again for a
    /// wider brim. `known` collects what the audit entry names, as it becomes known.
    #[allow(clippy::too_many_arguments)]
    async fn slice_plate(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        profile: &str,
        plate: Option<u32>,
        test_piece: Option<&str>,
        relaid: bool,
        known: &mut SliceAuditFacts,
    ) -> Result<SliceOutcome, SliceFailure> {
        let version = self
            .modeler
            .store()
            .version(project_id, number)
            .map_err(ModelingError::from)?;
        known.version = Some(version.number);
        printable(&version)?;
        let backend = self.slice_backend()?;
        let settings = self.modeler.settings().map_err(ModelingError::from)?;
        let result = self
            .modeler
            .version_detail(project_id, version.number)?
            .result;
        let piece = match test_piece {
            None => None,
            Some(name) => Some(
                crate::modeling::test_pieces::offered_piece(&result, name)
                    .map(crate::modeling::test_pieces::piece_ref)
                    .ok_or_else(|| {
                        ModelingError::Invalid(format!(
                            "version {} offers no test piece `{}`",
                            version.number,
                            truncate(name, 40)
                        ))
                    })?,
            ),
        };
        let mut preparation = self
            .modeler
            .prepared_for_print(scope, project_id, version.number, test_piece)
            .await?;
        let plate = plate.unwrap_or(1);
        let no_plate = || SliceFailure::NoPlate {
            plate,
            plates: preparation.plates.len(),
            why: match preparation.unplaced.first() {
                Some(piece) if preparation.plates.is_empty() => format!(
                    "nothing could be placed: `{}` does not fit ({})",
                    truncate(&piece.name, 80),
                    truncate(&piece.reason, 400)
                ),
                _ => "pick a plate of the preparation".to_owned(),
            },
        };
        let layout = preparation
            .plates
            .iter()
            .find(|candidate| candidate.index == plate)
            .ok_or_else(no_plate)?;
        let plate_file = preparation.plate_file(plate).ok_or_else(no_plate)?;
        // The plate's print settings. A plan whose brim needs more room than the layout
        // kept lays the version out again first, once.
        let mut plate_plan =
            self.modeler
                .plate_plan_timed(scope.run_id.as_deref(), &preparation, plate)?;
        let room = preparation.clearance_mm.unwrap_or(0.0);
        if crate::modeling::required_clearance(&plate_plan.computed.plan) > room + 1e-9 {
            if relaid {
                return Err(SliceError::Failed {
                    code: "brim_does_not_fit".to_owned(),
                    message: format!(
                        "the brim of plate {plate} needs more room round its pieces than the \
                         layout could keep; make the pieces smaller or print fewer per plate"
                    ),
                }
                .into());
            }
            let options = preparation.options.clone();
            self.modeler
                .prepare(scope, project_id, Some(version.number), options)
                .await?;
            return Box::pin(self.slice_plate(
                scope,
                project_id,
                number,
                profile,
                Some(plate),
                test_piece,
                true,
                known,
            ))
            .await;
        }
        let blocked = plate_plan.blocked();
        // A blocked plan goes on only to the stand-in, or to a backend that has no slicer
        // to run at all (it then fails with its own, more basic reason); a real slicer is
        // refused here with the plan's code.
        if let Some(notice) = &blocked
            && self.slicers_in_use(&backend, &settings).await == SlicersInUse::Real
        {
            return Err(SliceError::Failed {
                code: notice.code.clone(),
                message: format!(
                    "Hotend has no print settings for plate {plate} yet: {}",
                    notice.sentence
                ),
            }
            .into());
        }
        let mut plan_sha256 = blocked
            .is_none()
            .then(|| plate_plan.computed.sha256.clone());
        let nozzle_diameter_mm = plate_plan.basis.nozzle_diameter_mm;
        let nozzle_size_set = plate_plan.basis.nozzle_size_set;
        let pieces: Vec<PlacedPiece> = layout
            .items
            .iter()
            .map(|item| PlacedPiece {
                name: item.name.clone(),
                nozzle_id: item.nozzle_id,
                min: item.bbox.min,
                max: item.bbox.max,
            })
            .collect();
        // Hotend-made plate previews, unless the person chose the slicer's own, when the
        // layout drew both renders: its thumbnails when it drew them (a layout made before
        // them has the two views only). Without them the slicer's own previews (if any)
        // are all.
        let plate_previews = match settings.previews_effective() {
            PreviewsMode::Slicer => None,
            PreviewsMode::HotendMade => preparation
                .plate_view(plate, "iso")
                .zip(preparation.plate_view(plate, "top"))
                .map(|(iso, top)| PlateRenders {
                    iso,
                    top,
                    thumbnails: preparation.plate_thumbnails(plate),
                }),
        };
        // A changed plan, or another nozzle, is another slice in a folder of its own; so is
        // a slice with Hotend-made previews (the hash of a slice without them is unchanged).
        let mut identity = json!({
            "profile": profile,
            "plate": plate,
            "plan_sha256": plan_sha256,
            "nozzle_diameter_mm": nozzle_diameter_mm,
        });
        if let Some(renders) = &plate_previews {
            identity["previews"] = json!("hotend_made");
            // Pictures drawn as thumbnails, in a colour, are another slice than the scaled
            // views of an older layout.
            if renders.thumbnails.is_some() {
                identity["thumbnail_colour"] = json!(preparation.thumbnail_colour);
            }
        }
        // A test piece is another slice, in a folder of its own; a slice of the whole version
        // keeps the hash it always had.
        if let Some(piece) = &piece {
            identity["test_piece"] = json!(piece.name);
        }
        let mut profile_hash = json_hash(&identity)[..16].to_owned();
        known.slice_id = Some(profile_hash.clone());
        known.plan_sha256.clone_from(&plan_sha256);
        let version_dir = self
            .modeler
            .data()
            .version_dir(project_id, version.number)
            .map_err(ModelingError::from)?;
        let mut output_dir = version_dir.join("slice").join(&profile_hash);
        std::fs::create_dir_all(&output_dir).map_err(|source| ModelingError::Io {
            path: output_dir.clone(),
            source,
        })?;
        // The nozzle sizes the slice is made for, by nozzle id: the fitted size of the
        // settings (0.4 mm while it is assumed), one size for every nozzle of the printer in
        // this version. A print job is checked against these, not against a later value.
        let nozzles: Vec<Value> = crate::profiles::printer_profile(&settings.printer_id)
            .map(|printer| printer.nozzles)
            .unwrap_or_default()
            .iter()
            .map(|nozzle| json!({"id": nozzle.id, "diameter_mm": nozzle_diameter_mm}))
            .collect();
        let plate_type = settings.plate_type.clone();
        let request = SliceRequest {
            project_id: project_id.to_owned(),
            version: version.number,
            plate_file,
            pieces: pieces.clone(),
            output_dir: output_dir.clone(),
            profile: profile.to_owned(),
            plate,
            printer_id: settings.printer_id.clone(),
            material: settings.material.clone(),
            plate_type: plate_type.clone(),
            slicer_executables: settings.slicer_executables.clone(),
            print_settings: plate_plan.computed.plan.settings.clone(),
            nozzle_diameter_mm,
            plate_previews,
        };
        let mut summary = backend.slice(request.clone()).await?;
        if blocked.is_none()
            && test_piece.is_none()
            && plate == 1
            && let Some(chosen) = Box::pin(self.compare_orientation(
                scope,
                backend.as_ref(),
                &settings,
                &preparation,
                &request,
                &mut summary,
            ))
            .await?
        {
            preparation = chosen.layout;
            summary = chosen.summary;
            output_dir = chosen.output_dir;
            profile_hash = chosen.profile_hash;
            plate_plan = chosen.plan;
            plan_sha256 = Some(plate_plan.computed.sha256.clone());
            known.slice_id = Some(profile_hash.clone());
            known.plan_sha256.clone_from(&plan_sha256);
        }
        let mut job = json!({
            "plate": plate,
            "printer_id": settings.printer_id,
            "material": {"id": settings.material.id, "family": settings.material.family},
            // The build plate the person chose, once the slicer has confirmed it (below);
            // `null` for a slice made without a choice, which cannot become a print.
            "plate_type": null,
            "nozzles": nozzles,
            "pieces": pieces.iter().map(|piece| piece.name.as_str()).collect::<Vec<_>>(),
            // Which layout was sliced: a version laid out again needs a new slice.
            "prepared_at_ms": preparation.created_at_ms,
            // Which print settings: the plan's hash, or `null` when the plan was blocked
            // and the stand-in sliced with its own profiles. A changed plan needs a new
            // slice.
            "plan_sha256": plan_sha256,
            "plan_blocked": blocked.as_ref().map(|notice| notice.code.clone()),
            // Where the plan put the spool (`1` to `16`, `external_main`); `null` without a
            // plan. The review reads it: a job planned on an outside holder is not matched
            // against the AMS.
            "spool": plate_plan
                .computed
                .plan
                .value(hotend_settings::model::Field::Spool)
                .and_then(|slot| serde_json::to_value(slot).ok()),
            // The fitted nozzle size, and whether the person set it or it was assumed.
            "nozzle_diameter_mm": nozzle_diameter_mm,
            "nozzle_size_set": nozzle_size_set,
            // Where the plate previews were asked to come from: a slice made before
            // Hotend-made previews were switched on is told apart from one made after.
            "previews": settings.previews,
            // What the slice was made for, by the verdict's one function: its print
            // summary is shown only while the settings still give the same.
            "made_for": self.modeler.made_for(&settings).ok(),
            // What the printer reported loaded when the plan was made (FEED-2), or `null`:
            // the checks that this slice is still the plate's plan go by it (with `null`,
            // without a reading whatever the printer reports later; with one, the spools
            // reported at the check at this reading's time).
            "reading": plate_plan.basis.reading,
        });
        // Which test piece was sliced, when it is one: the record says so, and so the job
        // proposed from it and its review.
        if let Some(piece) = &piece {
            job["test_piece"] = json!(piece);
        }
        // A blocked plan reaches a slicer only when it is the stand-in. A backend that turns
        // out to be a real slicer has made a file without Hotend's settings: not used.
        if let Some(notice) = &blocked
            && !summary
                .warnings
                .iter()
                .any(|warning| warning.code == STAND_IN_WARNING)
        {
            return Err(SliceError::Failed {
                code: notice.code.clone(),
                message: format!(
                    "Hotend has no print settings for plate {plate} yet, and the slicer is \
                     not the stand-in; the file is not used: {}",
                    notice.sentence
                ),
            }
            .into());
        }
        // The plate. A backend that sliced for another plate than the chosen one did not
        // do what was asked; its file would heat the bed for a plate that is not there.
        if let (Some(chosen), Some(bed)) = (&plate_type, &summary.bed) {
            if bed.id != *chosen {
                return Err(SliceError::Failed {
                    code: "bed_type_not_applied".to_owned(),
                    message: format!(
                        "the settings name the build plate `{}`, but the slicer reports a \
                         file sliced for `{}`; the file is not used",
                        truncate(chosen, 64),
                        truncate(&bed.id, 64)
                    ),
                }
                .into());
            }
            job["plate_type"] = json!(chosen);
        }
        let output = summary.output.clone();
        let (output_path, hashed) = tokio::task::spawn_blocking(move || {
            let path = import::resolve_inside(&output_dir, &output, MAX_SLICE_BYTES)
                .map_err(|e| e.to_string())?;
            let hash = import::sha256_file(&path).map_err(|e| e.to_string())?;
            Ok::<_, String>((path, hash))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result)
        .map_err(|message| SliceError::Failed {
            code: "unusable_output".to_owned(),
            message,
        })?;
        if !hashed.eq_ignore_ascii_case(&summary.sha256) {
            return Err(SliceError::Failed {
                code: "hash_mismatch".to_owned(),
                message: "the sliced file does not have the hash the slicer reported".to_owned(),
            }
            .into());
        }
        let record = SliceRecord {
            project_id: project_id.to_owned(),
            version: version.number,
            profile_hash,
            profile: profile.to_owned(),
            summary: json!(summary),
            job,
            created_at_ms: now_ms(),
        };
        self.modeler
            .store()
            .put_slice(&record)
            .map_err(ModelingError::from)?;
        let (summary_rows, print_rows) = self.outcome_rows(project_id, version.number);
        let test_piece_offer = match test_piece {
            None => offer_of(
                &result,
                &self
                    .modeler
                    .guesses_of(project_id, version.number, &result)
                    .0,
                &preparation,
                plate,
                &summary,
            ),
            Some(_) => None,
        };
        Ok(SliceOutcome {
            record,
            summary,
            preparation,
            output_path,
            summary_rows,
            print_rows,
            test_piece_offer,
        })
    }

    /// Which programs the injected backend would run: the stand-in only, at least one real
    /// slicer, or none it can use. Asked only for a plate whose plan is blocked.
    async fn slicers_in_use(
        &self,
        backend: &Arc<dyn SliceBackend>,
        settings: &crate::settings::Settings,
    ) -> SlicersInUse {
        let (backend, executables) = (Arc::clone(backend), settings.slicer_executables.clone());
        let rows = tokio::task::spawn_blocking(move || backend.installations(&executables))
            .await
            .unwrap_or_default();
        let usable: Vec<&SlicerInstallation> = rows.iter().filter(|row| row.usable).collect();
        if usable.is_empty() {
            SlicersInUse::None
        } else if usable.iter().all(|row| row.stand_in) {
            SlicersInUse::StandIn
        } else {
            SlicersInUse::Real
        }
    }

    /// The newest stored slice of the whole version, with the preparation it was made from;
    /// `None` when the version was not sliced or its files are gone. A test piece's slice is
    /// never this one.
    pub fn stored_slice(
        &self,
        project_id: &str,
        version: u32,
    ) -> Result<Option<SliceOutcome>, ModelingError> {
        let Some((record, preparation)) = self.slice_of_the_layout(project_id, version, None)?
        else {
            return Ok(None);
        };
        let Ok(summary) = serde_json::from_value::<SliceSummary>(record.summary.clone()) else {
            return Ok(None);
        };
        let output_dir = self
            .modeler
            .data()
            .version_dir(project_id, version)?
            .join("slice")
            .join(&record.profile_hash);
        let Ok(output_path) = import::resolve_inside(&output_dir, &summary.output, MAX_SLICE_BYTES)
        else {
            return Ok(None);
        };
        let (summary_rows, print_rows) = self.outcome_rows(project_id, version);
        let plate = record.job["plate"]
            .as_u64()
            .and_then(|plate| u32::try_from(plate).ok())
            .unwrap_or(1);
        let test_piece_offer = self
            .modeler
            .version_detail(project_id, version)
            .ok()
            .and_then(|detail| {
                let open = self
                    .modeler
                    .guesses_of(project_id, version, &detail.result)
                    .0;
                offer_of(&detail.result, &open, &preparation, plate, &summary)
            });
        Ok(Some(SliceOutcome {
            record,
            summary,
            preparation,
            output_path,
            summary_rows,
            print_rows,
            test_piece_offer,
        }))
    }

    /// The newest slice of a version of one kind, together with the layout it was sliced
    /// from: of the whole version when `test_piece` is `None`, else of that test piece. This
    /// is the one rule for which slice is proposed and shown: a slice of the other kind is
    /// never taken, however new (`job.test_piece` of the record says which kind it is), and
    /// a slice is held to the preparation of its own kind. A slice of an earlier layout (the
    /// version or the piece was prepared again since) does not count: what would be printed
    /// is no longer what the preparation shows.
    fn slice_of_the_layout(
        &self,
        project_id: &str,
        version: u32,
        test_piece: Option<&str>,
    ) -> Result<Option<(SliceRecord, Preparation)>, ModelingError> {
        let Some(record) = self
            .modeler
            .store()
            .slices_of(project_id, version)?
            .into_iter()
            .find(|record| crate::modeling::test_pieces::sliced_piece(&record.job) == test_piece)
        else {
            return Ok(None);
        };
        let Some(preparation) = self
            .modeler
            .preparation_of(project_id, version, test_piece)?
        else {
            return Ok(None);
        };
        if record.job["prepared_at_ms"].as_i64() != Some(preparation.created_at_ms) {
            return Ok(None);
        }
        // A slice made with Hotend's print settings counts only while they are still the
        // plate's plan: settings changed since give another plan, and a new slice.
        if let Some(sliced_with) = record.job["plan_sha256"].as_str() {
            let plate = record.job["plate"]
                .as_u64()
                .and_then(|plate| u32::try_from(plate).ok())
                .unwrap_or(1);
            let reading = crate::modeling::slice_reading(&record.job);
            let current = self
                .modeler
                .sliced_plate_plan(&preparation, plate, reading.as_ref())?;
            if current.blocked().is_some() || current.computed.sha256 != sliced_with {
                return Ok(None);
            }
        }
        Ok(Some((record, preparation)))
    }

    /// Creates a pending print job from the newest slice of version `number` (the caller's
    /// chat's current version): of the whole version, or of the test piece `test_piece` ([`Self::slice_of_the_layout`]).
    /// This only writes a record for the user to review.
    pub fn propose_print(
        &self,
        project_id: &str,
        number: u32,
        note: &str,
        test_piece: Option<&str>,
    ) -> Result<PendingPrintJob, SliceFailure> {
        self.slice_backend()?;
        let version = self
            .modeler
            .store()
            .version(project_id, number)
            .map_err(ModelingError::from)?;
        printable(&version)?;
        let store = self.modeler.store();
        let (record, _) = self
            .slice_of_the_layout(project_id, version.number, test_piece)?
            .ok_or(SliceFailure::NoSlice {
                version: version.number,
            })?;
        let sha256 = record
            .summary
            .get("sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let job = store
            .create_pending_print(&record, &sha256, note)
            .map_err(ModelingError::from)?;
        store.timeline_record(
            Step::new(
                project_id,
                StepKind::Proposal,
                "proposal",
                std::time::Duration::ZERO,
            )
            .version(Some(version.number)),
        );
        Ok(job)
    }
}

/// The programs a slice backend would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlicersInUse {
    /// Hotend's stand-in only.
    StandIn,
    /// At least one real slicer.
    Real,
    /// None it can use: a slice fails with the backend's own reason.
    None,
}

/// The warning code by which the stand-in slicer labels every result.
pub const STAND_IN_WARNING: &str = "fake_slicer";

impl SliceOutcome {
    /// Whether the stand-in slicer made this file (estimates only, not printable).
    pub fn is_stand_in(&self) -> bool {
        self.summary
            .warnings
            .iter()
            .any(|warning| warning.code == STAND_IN_WARNING)
    }

    /// Which settings the slice was made with, in words: "Hotend's print settings, plan
    /// <first 16 hex digits of its hash>", or the slicer's own profiles.
    pub fn settings_source(&self) -> String {
        let job = &self.record.job;
        let words = crate::modeling::settings_source(
            job["plan_sha256"].as_str(),
            job["plan_blocked"].as_str(),
        );
        if self.is_stand_in() {
            format!("{words} (sliced by Hotend's stand-in slicer: not printable)")
        } else {
            words
        }
    }
}

/// The test piece offered next to the review of a slice of the whole version: from the
/// slice's own filament and the sliced plate of its layout, for the guesses `open`
/// no report of a print proves.
fn offer_of(
    result: &crate::engine::EngineResult,
    open: &[crate::guesses::Guess],
    preparation: &Preparation,
    plate: u32,
    summary: &SliceSummary,
) -> Option<crate::modeling::TestPieceOffer> {
    let layout = preparation
        .plates
        .iter()
        .find(|layout| layout.index == plate)?;
    let grams = summary.filament.iter().map(|use_| use_.grams).sum();
    crate::modeling::test_pieces::offer(result, open, layout, grams)
}

/// A version goes towards the printer only if every error-severity check passed.
fn printable(version: &crate::store::Version) -> Result<(), SliceFailure> {
    match version.status {
        VersionStatus::Ok => Ok(()),
        VersionStatus::CheckError => Err(SliceFailure::FailedChecks {
            version: version.number,
        }),
    }
}

/// What a slice's audit entry names, collected while the slice runs: a slice that fails
/// part-way records what was known by then.
#[derive(Debug, Default)]
struct SliceAuditFacts {
    version: Option<u32>,
    /// The slice's folder name (`slice/<id>`), the hash of its identity.
    slice_id: Option<String>,
    plan_sha256: Option<String>,
}

/// A finished slice: the stored record, the slicer's summary and the preparation it used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SliceOutcome {
    pub record: SliceRecord,
    pub summary: SliceSummary,
    pub preparation: Preparation,
    /// The sliced file.
    pub output_path: PathBuf,
    /// A test piece offered next to the review of this slice of the whole version
    /// ([`crate::modeling::test_pieces`]); `None` for a test piece's own slice, and when none
    /// is offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_piece_offer: Option<crate::modeling::TestPieceOffer>,
    /// The print summary of the version alone, as people read it (`print_summary`):
    /// its rows while a slice of it is current, otherwise empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summary_rows: Vec<crate::modeling::VerdictRow>,
    /// What the core shows of the version ([`crate::modeling::summary_text::PrintRows`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_rows: Option<crate::modeling::summary_text::PrintRows>,
}

/// Why a slice or a print proposal failed.
#[derive(Debug, thiserror::Error)]
pub enum SliceFailure {
    #[error(transparent)]
    Slice(#[from] SliceError),
    #[error(transparent)]
    Modeling(#[from] ModelingError),
    /// The current version has not been sliced.
    #[error(
        "version {version} has not been sliced as it is now laid out on the plate; slice it \
         first"
    )]
    NoSlice { version: u32 },
    /// The preparation has no such plate.
    #[error("there is no plate {plate}: the version was laid out on {plates} plate(s); {why}")]
    NoPlate {
        plate: u32,
        plates: usize,
        /// Why not, in words: the first piece that fits no plate, when nothing was placed.
        why: String,
    },
    /// The current version failed a check of severity `error`.
    #[error(
        "version {version} failed its checks and cannot be sliced or printed; run the checks, \
         fix what they report and build a new version first"
    )]
    FailedChecks { version: u32 },
}

impl SliceFailure {
    /// A short stable code.
    pub fn code(&self) -> &str {
        match self {
            Self::Slice(SliceError::NotConfigured) => "not_configured",
            Self::Slice(SliceError::Failed { code, .. }) => code,
            Self::Modeling(error) => error.code(),
            Self::NoSlice { .. } => "no_slice",
            Self::NoPlate { .. } => "no_plate",
            Self::FailedChecks { .. } => "failed_checks",
        }
    }
}
