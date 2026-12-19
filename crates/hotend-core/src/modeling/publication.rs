//! The only path from a completed, policy-checked build to a saved design version.
//! Preview jobs never enter this module. Keep the project lock through publication.

use super::{
    BuildReport, BuiltFor, EngineResult, EngineStatus, FinishedJob, JobError, JobScope,
    MAX_GEOMETRY_BYTES, MAX_INDEX_BYTES, Modeler, ModelingError, Printability, TEST_PIECES_BREP,
    TEST_PIECES_INDEX, VERDICT_FILE, expect_path, sha256_hex, summary_text, turn, verdict_text,
};
use crate::engine::{Artifacts, CheckResult, CheckSeverity, CheckStatus};
use crate::store::{NewAudit, NewVersion, VersionStatus};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

/// An advisory for ordinary edits. An identical native solid can mean a
/// disconnected slider, rounding or a parameter used only for a fit check.
pub(super) struct DimensionChange {
    prior: std::path::PathBuf,
    name: String,
    before: f64,
    after: f64,
}

impl DimensionChange {
    fn of(modeler: &Modeler, project: &str, parent: u32, result: &EngineResult) -> Option<Self> {
        let previous = modeler.store.version(project, parent).ok()?;
        let mut changed = result.params.iter().filter_map(|(name, &value)| {
            let old = *previous.params.get(name)?;
            (value != old).then_some((name, old, value))
        });
        let (name, before, after) = changed.next()?;
        if changed.next().is_some() || result.param_specs.get(name)?.unit != "mm" {
            return None;
        }
        Some(Self {
            prior: modeler.data.version_dir(project, parent).ok()?,
            name: name.clone(),
            before,
            after,
        })
    }

    fn same_file(&self, path: &str, max: u64, digest: &str) -> bool {
        crate::import::resolve_inside(&self.prior, path, max)
            .ok()
            .and_then(|p| crate::import::sha256_file(&p).ok())
            .is_some_and(|old| old == digest)
    }

    fn warning(self) -> CheckResult {
        CheckResult {
            id: "parameter_effect".into(),
            status: CheckStatus::Warn,
            severity: CheckSeverity::Warning,
            message: format!(
                "Changing {} from {} to {} mm left the saved geometry unchanged. Check whether this size is rounded or only used for a check.",
                self.name, self.before, self.after
            ),
            part: None,
            data: json!({"parameter": self.name, "before_mm": self.before, "after_mm": self.after,
                "geometry_unchanged": true}),
        }
    }
}

pub(super) struct Publication<'a> {
    pub scope: &'a JobScope,
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub code: &'a str,
    pub note: &'a str,
    pub origin: &'a str,
    pub parent: Option<u32>,
    pub edit: Option<turn::Edit<'a>>,
    pub corrections: Option<turn::Corrections>,
    pub built_for: BuiltFor,
    pub requested_views: Vec<String>,
    pub job: FinishedJob,
    pub printability: Printability,
}

impl Modeler {
    pub(super) async fn publish_build(
        &self,
        input: Publication<'_>,
    ) -> Result<BuildReport, ModelingError> {
        let Publication {
            scope,
            project_id,
            chat_id,
            code,
            note,
            origin,
            parent,
            edit,
            corrections,
            built_for,
            requested_views,
            job,
            printability,
        } = input;
        let versions = self.data.versions_dir(project_id)?;
        let code_owned = code.to_owned();
        let mut design_record = turn::record(&job.result, parent, scope.run_id.as_deref(), edit);
        if let Some(changes) = corrections.filter(|c| !c.is_empty()) {
            design_record["maker_corrections"] = json!(changes);
        }
        let change = parent
            .filter(|_| origin == "set_parameter")
            .and_then(|n| DimensionChange::of(self, project_id, n, &job.result));
        let kept_verdict = printability.clone();
        let staged = stage_checked(scope, &versions, move |dir| {
            stage_version(
                &job,
                dir,
                &code_owned,
                &built_for,
                Some(&kept_verdict),
                &requested_views,
                &design_record,
                change,
            )
        })
        .await;
        let (staging, staged) = match staged {
            Ok(staged) => staged,
            Err(error) => {
                // The job itself was audited as finished; record that its files were refused.
                let _ = self.store.audit(NewAudit {
                    project_id: Some(project_id.to_owned()),
                    run_id: scope.run_id.clone(),
                    kind: "version",
                    name: origin.to_owned(),
                    args_sha256: Some(sha256_hex(code.as_bytes())),
                    outcome: error.code().to_owned(),
                    detail: json!({"error": crate::util::truncate(&error.to_string(), 2000)}),
                });
                return Err(error);
            }
        };

        let new = NewVersion {
            parent,
            origin: origin.to_owned(),
            note: note.to_owned(),
            status: if staged.status == EngineStatus::Ok {
                VersionStatus::Ok
            } else {
                VersionStatus::CheckError
            },
            code_sha256: sha256_hex(code.as_bytes()),
            params: staged.params.clone(),
        };
        let version =
            self.store
                .publish(&self.data, project_id, chat_id, staging.path(), new, true)?;
        if let Some(edit) = edit {
            edit.design.remember(version.number, &staged);
        }
        let _ = self.store.audit(NewAudit {
            project_id: Some(project_id.to_owned()),
            run_id: scope.run_id.clone(),
            kind: "version",
            name: origin.to_owned(),
            args_sha256: Some(version.code_sha256.clone()),
            outcome: "ok".to_owned(),
            detail: json!({"version": version.number, "status": staged.status.as_str()}),
        });
        let verdict_rows = verdict_text::with_guesses(
            verdict_text::rows(&printability).unwrap_or_default(),
            &self.guesses_of(project_id, version.number, &staged).0,
        );
        // A new version is not sliced yet: the verdict's rows, then the row that says so.
        let print_rows = summary_text::PrintRows::compose(
            Vec::new(),
            &verdict_rows,
            summary_text::no_slice_row(),
        );
        Ok(BuildReport {
            version: Some(version),
            result: staged,
            verdict_rows,
            print_rows,
            printability: Some(printability),
        })
    }
}

/// Keep ownership inside the blocking task until it finishes. If the awaiting
/// future goes away, dropping its result also removes the unpublished files.
pub(super) async fn stage_checked<T: Send + 'static>(
    scope: &JobScope,
    versions: &Path,
    write: impl FnOnce(&Path) -> Result<T, ModelingError> + Send + 'static,
) -> Result<(tempfile::TempDir, T), ModelingError> {
    let cancelled = || scope.cancel.as_ref().is_some_and(|rx| *rx.borrow());
    if cancelled() {
        return Err(JobError::Cancelled.into());
    }
    let root = versions.to_owned();
    let staged = tokio::task::spawn_blocking(move || {
        let io = |source| ModelingError::Io {
            path: root.clone(),
            source,
        };
        std::fs::create_dir_all(&root).map_err(io)?;
        let dir = tempfile::Builder::new()
            .prefix(".staging-")
            .tempdir_in(&root)
            .map_err(io)?;
        let data = write(dir.path())?;
        Ok::<_, ModelingError>((dir, data))
    })
    .await
    .map_err(|e| ModelingError::Io {
        path: versions.to_owned(),
        source: std::io::Error::other(e),
    })??;
    if cancelled() {
        return Err(JobError::Cancelled.into());
    }
    Ok(staged)
}

/// Copies a finished build into a staging folder laid out as a version folder and returns
/// the result as it is stored (artefacts limited to what was copied). The print verdict, when
/// there is one, is kept beside it.
///
/// The reported views must equal the requested views (`requested_views`, the build's
/// `outputs.views`): a sandboxed job never puts a file nobody asked for into a version.
/// No view is copied: a version keeps none, and pictures are rendered on request.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_version(
    job: &FinishedJob,
    staging: &Path,
    code: &str,
    built_for: &BuiltFor,
    printability: Option<&Printability>,
    requested_views: &[String],
    design_record: &Value,
    mut change: Option<DimensionChange>,
) -> Result<EngineResult, ModelingError> {
    let reported_views: BTreeSet<&str> = job
        .result
        .artifacts
        .views
        .keys()
        .map(String::as_str)
        .collect();
    let requested: BTreeSet<&str> = requested_views.iter().map(String::as_str).collect();
    if reported_views != requested {
        return Err(JobError::MalformedResult {
            reason: format!(
                "the build reported the views {reported_views:?}, not the views it was asked \
                 for {requested:?}"
            ),
        }
        .into());
    }
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ModelingError::Io { path, source }
    };
    let reported = &job.result.artifacts;
    let mut stored = Artifacts::default();

    for (path, slot, max, required) in [
        ("model.step", &reported.step, MAX_GEOMETRY_BYTES, true),
        ("model.brep", &reported.brep, MAX_GEOMETRY_BYTES, true),
        (
            "model.parts.json",
            &reported.parts_index,
            MAX_INDEX_BYTES,
            true,
        ),
        ("mesh.json", &reported.mesh, MAX_GEOMETRY_BYTES, false),
        // The regions the script declared to print alone first, when one passed its checks.
        (
            TEST_PIECES_BREP,
            &reported.test_pieces,
            MAX_GEOMETRY_BYTES,
            false,
        ),
        (
            TEST_PIECES_INDEX,
            &reported.test_pieces_index,
            MAX_INDEX_BYTES,
            false,
        ),
    ] {
        if expect_path(slot.as_ref(), path, required)? {
            let (_, digest) = job.copy_artifact(path, &staging.join(path), max)?;
            // Use the digest of the bytes we actually keep. Both the body and
            // the part index must agree. Unreadable inputs prove nothing.
            if matches!(path, "model.brep" | "model.parts.json") {
                change = change.filter(|c| c.same_file(path, max, &digest));
            }
        }
    }
    // Both test piece files or neither.
    if reported.test_pieces.is_some() != reported.test_pieces_index.is_some() {
        return Err(JobError::MalformedResult {
            reason: "the build reported one of the two test piece files".to_owned(),
        }
        .into());
    }
    stored.step = reported.step.clone();
    stored.brep = reported.brep.clone();
    stored.parts_index = reported.parts_index.clone();
    stored.mesh = reported.mesh.clone();
    stored.test_pieces = reported.test_pieces.clone();
    stored.test_pieces_index = reported.test_pieces_index.clone();

    let mut result = job.result.clone();
    result.artifacts = stored;
    if let Some(change) = change {
        result.checks.push(change.warning());
    }
    let write = |name: &str, bytes: Vec<u8>| {
        let path = staging.join(name);
        std::fs::write(&path, bytes).map_err(io(&path))
    };
    // A value that cannot be written is an error, never an empty file.
    let json_error = |error: serde_json::Error| io(staging)(std::io::Error::other(error));
    let to_json = |value: Value| serde_json::to_vec_pretty(&value).map_err(json_error);
    write("model.py", code.as_bytes().to_vec())?;
    write("params.json", to_json(json!(result.params))?)?;
    // Compact: for a design around a device indenting adds about 40 % (97 kB for 70 kB), and
    // the bounds of `EngineResult` count compact text. Readers parse it, old files included.
    let compact = serde_json::to_vec(&result).map_err(json_error)?;
    write("result.json", compact)?;
    write("design.json", to_json(design_record.clone())?)?;
    write(BuiltFor::FILE, to_json(json!(built_for))?)?;
    if let Some(printability) = printability {
        let value = serde_json::to_value(printability).map_err(json_error)?;
        write(VERDICT_FILE, to_json(value)?)?;
    }
    seal(staging);
    Ok(result)
}

/// Marks every file of a version folder read-only. Best effort: immutability is enforced by
/// the store offering no way to change a version, this only guards against accidents.
fn seal(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            seal(&path);
        } else {
            let mut permissions = metadata.permissions();
            permissions.set_readonly(true);
            let _ = std::fs::set_permissions(&path, permissions);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[tokio::test]
    async fn a_stop_during_staging_discards_the_revision_and_skips_later_work() {
        let versions = tempfile::tempdir().unwrap();
        let (stop, cancel) = tokio::sync::watch::channel(false);
        let scope = JobScope {
            cancel: Some(cancel),
            ..Default::default()
        };
        let first = stage_checked(&scope, versions.path(), move |dir| {
            std::fs::write(dir.join("model.py"), "candidate").unwrap();
            stop.send(true).unwrap();
            Ok(())
        })
        .await;
        assert!(matches!(
            first,
            Err(ModelingError::Job(JobError::Cancelled))
        ));
        let next =
            stage_checked::<()>(&scope, versions.path(), |_| panic!("already stopped")).await;
        assert!(matches!(next, Err(ModelingError::Job(JobError::Cancelled))));
        assert_eq!(versions.path().read_dir().unwrap().count(), 0);
    }
}
