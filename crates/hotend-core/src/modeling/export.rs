//! Validate the files of this export and publish the complete group together.
//! A stored whole-model readback does not cover a new selection or new files.

use super::{
    EngineResult, EngineStatus, ExportFormat, ExportedFile, JobError, is_model_name, readback,
};
use crate::engine::{CheckSeverity, CheckStatus};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::{TempDir, TempPath};

fn malformed(reason: &str) -> JobError {
    JobError::MalformedResult {
        reason: reason.to_owned(),
    }
}

pub(super) fn validate(
    result: &EngineResult,
    formats: &[ExportFormat],
    selected: Option<&[String]>,
) -> Result<(), JobError> {
    let files = &result.artifacts;
    if result.status != EngineStatus::Ok {
        let message = result
            .checks
            .iter()
            .find(|row| row.id == readback::CHECK_ID)
            .map_or_else(
                || "the export did not finish".to_owned(),
                |row| row.message.clone(),
            );
        return Err(JobError::BadRequest { message });
    }
    if formats.contains(&ExportFormat::Step) != files.step.is_some()
        || formats.contains(&ExportFormat::ThreeMf) != files.threemf.is_some()
        || formats.contains(&ExportFormat::Stl) == files.stl.is_empty()
    {
        return Err(malformed("the export did not return the requested formats"));
    }
    if !files.stl.is_empty()
        && (files.stl.keys().any(|name| !is_model_name(name))
            || selected.is_some_and(|names| {
                names.len() != files.stl.len()
                    || names.iter().any(|name| !files.stl.contains_key(name))
            }))
    {
        return Err(malformed(
            "the exported STL files did not match the selected parts",
        ));
    }
    Ok(())
}

pub(super) fn verify_copy(
    result: &EngineResult,
    format: ExportFormat,
    bytes: u64,
    sha256: &str,
) -> Result<(), JobError> {
    if bytes == 0 {
        return Err(malformed("an exported file was empty"));
    }
    let key = match format {
        ExportFormat::Step => "step",
        ExportFormat::ThreeMf => "threemf",
        ExportFormat::Stl => return Ok(()),
    };
    if !matches!(result.checks.as_slice(), [row] if row.id == readback::CHECK_ID
        && row.status == CheckStatus::Pass && row.severity == CheckSeverity::Error
        && row.part.is_none() && row.data["could_not_run"] != true
        && row.data["sha256"][key].as_str() == Some(sha256))
    {
        return Err(malformed(
            "the exported file does not match a completed geometry check",
        ));
    }
    Ok(())
}

pub(super) enum Existing {
    Keep,
    Replace,
}

/// Try the actual publication each time, so a file or link appearing between
/// name selection and publication is never overwritten. Only Hotend-generated
/// ASCII basenames are numbered. The destination folder can have any name.
fn install_new(staged: &Path, requested: &Path) -> std::io::Result<PathBuf> {
    let (stem, extension) = requested
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.rsplit_once('.'))
        .ok_or_else(|| std::io::Error::other("missing export file extension"))?;
    let mut source = TempPath::try_from_path(staged)?;
    for number in 1..=1000 {
        let target = if number == 1 {
            requested.to_owned()
        } else {
            requested.with_file_name(format!("{stem}-{number}.{extension}"))
        };
        match source.persist_noclobber(&target) {
            Ok(()) => return Ok(target),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                source = error.path;
            }
            Err(error) => return Err(error.error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "No free export name. Choose another folder.",
    ))
}

/// Rename within the same filesystem. When replacing, keep each old entry
/// (including a symlink, never its target) until the last rename succeeds.
/// Preserve backups and name their location if the filesystem refuses a rollback.
pub(super) fn install(
    staging: TempDir,
    files: &mut [ExportedFile],
    existing: Existing,
) -> Result<(), JobError> {
    let mut backups = Vec::new();
    for (index, file) in files.iter_mut().enumerate() {
        let path = file.path.clone();
        let staged = staging.path().join(index.to_string());
        let result = match existing {
            Existing::Keep => install_new(&staged, &path).map(|saved| file.path = saved),
            Existing::Replace => (|| {
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_file() || meta.is_symlink() => {
                        let backup = staging.path().join(format!("old-{index}"));
                        fs::rename(&path, &backup)?;
                        backups.push((backup, path.clone()));
                    }
                    Ok(_) => {
                        return Err(std::io::Error::other(
                            "the export destination is not a file",
                        ));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                fs::rename(staged, &path)
            })(),
        };
        if let Err(source) = result {
            let mut restored = true;
            for (i, old) in files[..index].iter().enumerate().rev() {
                restored &= fs::rename(&old.path, staging.path().join(i.to_string())).is_ok();
            }
            for (saved, original) in backups.into_iter().rev() {
                restored &= fs::rename(saved, original).is_ok();
            }
            if !restored {
                return Err(JobError::Io {
                    path: staging.keep(),
                    source: std::io::Error::other(format!(
                        "export failed ({source}), recovery files kept here"
                    )),
                });
            }
            return Err(JobError::Io { path, source });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn file(target: &std::path::Path, name: &str) -> ExportedFile {
        ExportedFile {
            format: ExportFormat::Step,
            part: None,
            path: target.join(name),
            bytes: 3,
            sha256: String::new(),
        }
    }

    #[test]
    fn imported_exports_keep_originals_and_report_the_actual_names() {
        let dest = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dest.path()).unwrap();
        let mut files = [
            file(dest.path(), "model.step"),
            file(dest.path(), "lid.stl"),
            file(dest.path(), "model.3mf"),
        ];
        files[1].format = ExportFormat::Stl;
        files[2].format = ExportFormat::ThreeMf;
        fs::write(&files[0].path, "original").unwrap();
        fs::write(dest.path().join("model-2.step"), "existing export").unwrap();
        fs::write(&files[1].path, "old lid").unwrap();
        for i in 0..3 {
            fs::write(stage.path().join(i.to_string()), format!("new {i}")).unwrap();
        }
        install(stage, &mut files, Existing::Keep).unwrap();
        assert_eq!(files[0].path, dest.path().join("model-3.step"));
        assert_eq!(files[1].path, dest.path().join("lid-2.stl"));
        assert_eq!(files[2].path, dest.path().join("model.3mf"));
        for (i, file) in files.iter().enumerate() {
            assert_eq!(fs::read_to_string(&file.path).unwrap(), format!("new {i}"));
        }
        assert_eq!(
            fs::read(dest.path().join("model.step")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(dest.path().join("model-2.step")).unwrap(),
            b"existing export"
        );
        assert_eq!(fs::read(dest.path().join("lid.stl")).unwrap(), b"old lid");
    }

    #[cfg(unix)]
    #[test]
    fn imported_export_rollback_keeps_links_and_removes_numbered_siblings() {
        let dest = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dest.path()).unwrap();
        let mut files = [
            file(dest.path(), "model.step"),
            file(dest.path(), "lid.stl"),
        ];
        let other = dest.path().join("original.step");
        fs::write(&other, "original").unwrap();
        std::os::unix::fs::symlink(&other, &files[0].path).unwrap();
        fs::write(stage.path().join("0"), "edited").unwrap();
        // Missing second staged artifact fails after the first publication.
        assert!(install(stage, &mut files, Existing::Keep).is_err());
        assert_eq!(files[0].path, dest.path().join("model-2.step"));
        assert!(!files[0].path.exists());
        assert!(dest.path().join("model.step").is_symlink());
        assert_eq!(fs::read(other).unwrap(), b"original");
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);
    }

    #[test]
    fn failure_on_last_file_restores_prior_files_and_removes_new_entries() {
        let dest = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dest.path()).unwrap();
        let mut files = [
            file(dest.path(), "model.step"),
            file(dest.path(), "lid.stl"),
            file(dest.path(), "model.3mf"),
        ];
        fs::write(&files[0].path, "old step").unwrap();
        fs::write(&files[2].path, "old mesh").unwrap();
        // Force a late I/O failure after the old mesh has already moved.
        fs::write(stage.path().join("0"), "new step").unwrap();
        fs::write(stage.path().join("1"), "new lid").unwrap();
        assert!(install(stage, &mut files, Existing::Replace).is_err());
        assert_eq!(fs::read(&files[0].path).unwrap(), b"old step");
        assert!(!files[1].path.exists());
        assert_eq!(fs::read(&files[2].path).unwrap(), b"old mesh");
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_replaced_without_writing_through_it() {
        let dest = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dest.path()).unwrap();
        let mut files = [file(dest.path(), "model.step")];
        let other = dest.path().join("prior.step");
        fs::write(&other, "old").unwrap();
        std::os::unix::fs::symlink(&other, &files[0].path).unwrap();
        fs::write(stage.path().join("0"), "new").unwrap();
        install(stage, &mut files, Existing::Replace).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"old");
        assert_eq!(fs::read(&files[0].path).unwrap(), b"new");
        assert!(!files[0].path.is_symlink());
    }

    #[test]
    fn a_previous_check_or_changed_bytes_do_not_authorize_handoff() {
        let mut result: EngineResult = serde_json::from_value(serde_json::json!({
            "protocol": 0, "op": "export", "status": "ok", "error": null, "timings": {},
            "checks": [{"id":"exported_files", "severity":"error", "status":"pass",
            "message":"checked", "part":null, "data":{"sha256":{"step":"abc"}}}]
        }))
        .unwrap();
        assert!(validate(&result, &[ExportFormat::Step], None).is_err());
        result.artifacts.step = Some("export/model.step".into());
        assert!(validate(&result, &[ExportFormat::Step], None).is_ok());
        assert!(validate(&result, &[ExportFormat::ThreeMf], None).is_err());
        assert!(verify_copy(&result, ExportFormat::Step, 3, "abc").is_ok());
        assert!(verify_copy(&result, ExportFormat::Step, 3, "other").is_err());
        assert!(verify_copy(&result, ExportFormat::Step, 0, "abc").is_err());
        assert!(verify_copy(&result, ExportFormat::ThreeMf, 3, "abc").is_err());
        result.checks.clear();
        assert!(verify_copy(&result, ExportFormat::Step, 3, "abc").is_err());
    }
}
