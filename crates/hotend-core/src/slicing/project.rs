//! Prepare an editable slicer project only for a checked slice of the same plan.

use serde_json::Value;

use super::{MAX_SLICE_BYTES, STAND_IN_WARNING, SliceFailure, SlicersInUse, Slicing, printable};
use crate::import;
use crate::modeling::ModelingError;
use crate::slicer::{PlacedPiece, ProjectExportSummary, SliceError, SliceRequest};
use crate::store::SliceRecord;

/// The folder below a version's folder that holds its editable slicer projects.
pub const PROJECT_DIR: &str = "slicer-project";

/// What the editable project of one plate is made from ([`Slicing::project_plan`]).
#[derive(Debug, Clone)]
pub(crate) struct ProjectPlan {
    /// The backend's request; its `output_dir` is the project's folder.
    pub request: SliceRequest,
    /// The slice of the same plan and layout, by a real slicer.
    pub slice: SliceRecord,
    /// The plate's print plan, by its hash.
    pub plan_sha256: String,
}

impl Slicing {
    /// What the editable Bambu Studio project of one plate of version `number` (the caller's
    /// chat's current version) is made from: the backend's request, for the current layout and the plate's current print
    /// plan, and the slice of that plan by a real slicer. Refused with the stand-in slicer
    /// or no slicer (`stand_in_slicer`, `slicer_not_installed`), for a blocked plan (the
    /// plan's code), and while there is no slice of the same plan of the same layout made
    /// by a real slicer (`no_slice`): the caller checks that slice's file with the G-code
    /// check before anything is made, so a plan whose file the check refuses never becomes
    /// a project. The request's folder is `versions/<n>/slicer-project/<plate>-<first 16
    /// hex digits of the plan's hash>/`.
    pub(crate) async fn project_plan(
        &self,
        project_id: &str,
        number: u32,
        plate: Option<u32>,
    ) -> Result<ProjectPlan, SliceFailure> {
        let backend = self.slice_backend()?;
        let version = self
            .modeler
            .store()
            .version(project_id, number)
            .map_err(ModelingError::from)?;
        printable(&version)?;
        let settings = self.modeler.settings().map_err(ModelingError::from)?;
        let plate = plate.unwrap_or(1);
        let failed = |code: &str, message: String| {
            SliceFailure::Slice(SliceError::Failed {
                code: code.to_owned(),
                message,
            })
        };
        match self.slicers_in_use(&backend, &settings).await {
            SlicersInUse::Real => {}
            SlicersInUse::StandIn => {
                return Err(failed(
                    "stand_in_slicer",
                    "an editable Bambu Studio project is made by the real Bambu Studio only, \
                     and the slicer in use is Hotend's stand-in, whose files cannot be printed. \
                     Install Bambu Studio (or choose its program in the settings), slice the \
                     plate with it and make the project again"
                        .to_owned(),
                ));
            }
            SlicersInUse::None => {
                return Err(failed(
                    "slicer_not_installed",
                    "an editable Bambu Studio project is made by the real Bambu Studio, and no \
                     slicer Hotend can run was found. Install Bambu Studio or choose its \
                     program in the settings"
                        .to_owned(),
                ));
            }
        }
        let no_slice = || {
            failed(
                "no_slice",
                format!(
                    "plate {plate} of version {} has not been sliced by the real slicer with \
                     its current print plan and layout. Slice it first and let the G-code \
                     check pass; the editable project is made only from a plan whose sliced \
                     file passed the check",
                    version.number
                ),
            )
        };
        let preparation = self
            .modeler
            .preparation(project_id, version.number)?
            .ok_or_else(no_slice)?;
        let no_plate = || SliceFailure::NoPlate {
            plate,
            plates: preparation.plates.len(),
            why: "pick a plate of the preparation".to_owned(),
        };
        let layout = preparation
            .plates
            .iter()
            .find(|candidate| candidate.index == plate)
            .ok_or_else(no_plate)?;
        let plate_file = preparation.plate_file(plate).ok_or_else(no_plate)?;
        let plate_plan = self.modeler.plate_plan(&preparation, plate)?;
        if let Some(notice) = plate_plan.blocked() {
            return Err(failed(
                &notice.code,
                format!(
                    "Hotend has no print settings for plate {plate} yet, so there is no \
                     editable project to make: {}",
                    notice.sentence
                ),
            ));
        }
        let print_settings = plate_plan.computed.plan.settings.clone().ok_or_else(|| {
            failed(
                "print_settings_missing",
                format!("the print plan of plate {plate} holds no print settings"),
            )
        })?;
        let plan_sha256 = plate_plan.computed.sha256.clone();
        let slice = self
            .modeler
            .store()
            .slices_of(project_id, version.number)
            .map_err(ModelingError::from)?
            .into_iter()
            .filter(|record| crate::modeling::test_pieces::sliced_piece(&record.job).is_none())
            .find(|record| {
                let stand_in = record
                    .summary
                    .get("warnings")
                    .and_then(Value::as_array)
                    .is_some_and(|warnings| {
                        warnings
                            .iter()
                            .any(|warning| warning["code"].as_str() == Some(STAND_IN_WARNING))
                    });
                record.job["plate"].as_u64() == Some(u64::from(plate))
                    && record.job["plan_sha256"].as_str() == Some(plan_sha256.as_str())
                    && record.job["prepared_at_ms"].as_i64() == Some(preparation.created_at_ms)
                    && !stand_in
            })
            .ok_or_else(no_slice)?;
        let version_dir = self
            .modeler
            .data()
            .version_dir(project_id, version.number)
            .map_err(ModelingError::from)?;
        let output_dir = version_dir
            .join(PROJECT_DIR)
            .join(format!("{plate}-{}", &plan_sha256[..16]));
        std::fs::create_dir_all(&output_dir).map_err(|source| ModelingError::Io {
            path: output_dir.clone(),
            source,
        })?;
        let pieces = layout
            .items
            .iter()
            .map(|item| PlacedPiece {
                name: item.name.clone(),
                nozzle_id: item.nozzle_id,
                min: item.bbox.min,
                max: item.bbox.max,
            })
            .collect();
        let request = SliceRequest {
            project_id: project_id.to_owned(),
            version: version.number,
            plate_file,
            pieces,
            output_dir,
            profile: slice.profile.clone(),
            plate,
            printer_id: settings.printer_id,
            material: settings.material,
            plate_type: settings.plate_type,
            slicer_executables: settings.slicer_executables,
            print_settings: Some(print_settings),
            nozzle_diameter_mm: plate_plan.basis.nozzle_diameter_mm,
            // An editable project is sliced again by Bambu Studio, which draws its own.
            plate_previews: None,
        };
        Ok(ProjectPlan {
            request,
            slice,
            plan_sha256,
        })
    }

    /// Has the backend make the editable project of `plan` and checks what it answers: not
    /// a stand-in's, proven, for the chosen plate, and both files (the project and its test
    /// slice) regular files inside the request's folder with the hashes the backend
    /// reported.
    pub(crate) async fn export_project(
        &self,
        plan: &ProjectPlan,
    ) -> Result<ProjectExportSummary, SliceFailure> {
        let backend = self.slice_backend()?;
        let output_dir = plan.request.output_dir.clone();
        let summary = backend.export_project(plan.request.clone()).await?;
        let failed = |code: &str, message: &str| {
            SliceFailure::Slice(SliceError::Failed {
                code: code.to_owned(),
                message: message.to_owned(),
            })
        };
        if summary.stand_in
            || summary
                .slice
                .warnings
                .iter()
                .any(|warning| warning.code == STAND_IN_WARNING)
        {
            return Err(failed(
                "stand_in_slicer",
                "the slicer's answer is a stand-in's project, which is never handed over; an \
                 editable project is made by the real Bambu Studio only",
            ));
        }
        if summary.proof != "passed" {
            return Err(failed(
                "proof_failed",
                "the project, sliced on its own, did not pass the proof of Hotend's print \
                 settings; it is not used",
            ));
        }
        if summary.slice.bed.as_ref().map(|bed| bed.id.as_str())
            != plan.request.plate_type.as_deref()
        {
            return Err(failed(
                "bed_type_not_applied",
                "the project's test slice is not for the build plate chosen in the settings; \
                 it is not used",
            ));
        }
        let (project, test_slice) = (summary.project.clone(), summary.slice.output.clone());
        let (project_hash, slice_hash) = tokio::task::spawn_blocking(move || {
            let name = project.to_ascii_lowercase();
            if !name.ends_with(".3mf") || name.ends_with(".gcode.3mf") {
                return Err("the project is not a .3mf project file".to_owned());
            }
            let hash = |relative: &str| {
                let path = import::resolve_inside(&output_dir, relative, MAX_SLICE_BYTES)
                    .map_err(|e| e.to_string())?;
                import::sha256_file(&path).map_err(|e| e.to_string())
            };
            Ok((hash(&project)?, hash(&test_slice)?))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|hashed| hashed)
        .map_err(|message| failed("unusable_output", &message))?;
        if !project_hash.eq_ignore_ascii_case(&summary.sha256)
            || !slice_hash.eq_ignore_ascii_case(&summary.slice.sha256)
        {
            return Err(failed(
                "hash_mismatch",
                "a file of the editable project does not have the hash the slicer reported",
            ));
        }
        Ok(summary)
    }
}
