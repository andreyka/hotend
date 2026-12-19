//! The exported files of a version, read back (the engine's `readback` op).
//!
//! Guarantees: the row is worked out from the version's own stored geometry, in the sandbox,
//! without a model request and without the network. A complete result is written once, as `readback-v2.json`
//! beside the version, and changes nothing the build stored. Only a row of exactly this op
//! (id [`CHECK_ID`], passed or failed, of bounded size) is kept or shown.

use std::path::Path;

use serde_json::{Value, json};

use super::{Modeler, ModelingError};
use crate::engine::{CheckResult, CheckSeverity, CheckStatus, EngineRequest, ReadBackRequest};
use crate::jobs::{JobError, JobScope};

/// The check id of the row.
pub(crate) const CHECK_ID: &str = "exported_files";
/// The file of a version that keeps the row.
const FILE: &str = "readback-v2.json";
/// Latest incomplete diagnostic. Never satisfies a full check. A completed comparison wins.
const INCOMPLETE: &str = "readback-v2-incomplete.json";
/// The largest row that is kept or read.
const MAX_BYTES: u64 = 256 * 1024;

/// Send only data from the version being checked. The original JSON string keeps
/// precision below the display rounding in measurement rows.
fn interface_targets(dir: &Path) -> std::io::Result<Vec<Value>> {
    #[derive(serde::Deserialize)]
    struct Stored {
        #[serde(default)]
        checks: Vec<CheckResult>,
    }

    if !dir.join("result.json").try_exists()? {
        return Ok(Vec::new());
    }
    let bytes = crate::import::read_capped(dir, "result.json", crate::jobs::MAX_RESULT_BYTES)
        .map_err(std::io::Error::other)?;
    let result: Stored = crate::stored::from_slice("a version's result.json", &bytes)?;
    let mut targets = Vec::new();
    for check in result.checks {
        let data = check.data;
        let declared = check.id == "contract" && data["requirement_kind"] == "interface";
        let inferred = check.id == "fit_pairs"
            && data["kind"] == "functional_probe"
            && data["review_replay"] == true
            && data["met"] == true
            && data["replay"].is_object();
        let source = if declared {
            &data
        } else if inferred {
            &data["replay"]
        } else {
            continue;
        };
        let target = json!({
            "requirement": source["requirement"],
            "parts": data["parts"],
            "target_sha256": source["target_sha256"],
            "interface_target": source["interface_target"],
            "met": data["met"],
        });
        if targets.len() >= 6
            || target.to_string().len() > 16 * 1024
            || (declared && data["kind"] != "requirement")
            || check.part.is_some()
            || !source["interface_target"].is_string()
            || data.get("met").is_none()
        {
            return Err(std::io::Error::other("invalid saved interface requirement"));
        }
        targets.push(target);
    }
    Ok(targets)
}

/// A positive STEP verdict, including one with a 3MF error, must correspond
/// one-to-one with the declared targets. Older workers may omit this evidence.
fn covers(row: &CheckResult, targets: &[Value]) -> bool {
    let Some(reports) = row.data.get("step_interfaces") else {
        return targets.is_empty() || !row.step_verified();
    };
    let Some(reports) = reports.as_array() else {
        return false;
    };
    reports.len() == targets.len()
        && reports.iter().zip(targets).all(|(report, target)| {
            let Some(raw) = target["interface_target"].as_str() else {
                return false;
            };
            report["requirement"] == target["requirement"]
                && report["parts"] == target["parts"]
                && report["target_sha256"] == target["target_sha256"]
                && report["declaration_sha256"] == crate::util::sha256_hex(raw.as_bytes())
                && report["build_met"] == target["met"]
                && (!row.step_verified()
                    || (report["comparison"] == "same"
                        && report["met"].is_boolean()
                        && report["met"] == target["met"]))
        })
}

/// Whether `row` is one this op may report.
fn acceptable(row: &CheckResult) -> bool {
    row.id == CHECK_ID
        && row.part.is_none()
        && row.severity == CheckSeverity::Error
        && matches!(row.status, CheckStatus::Pass | CheckStatus::Fail)
}

/// The row kept with the version in `dir`, when there is a plain file that holds one.
pub(super) fn stored(dir: &Path) -> Option<CheckResult> {
    read_row(dir, FILE).filter(|row| row.data["could_not_run"] != true)
}

/// Display and CAD review can use per-format evidence from an incomplete comparison.
pub(super) fn displayed(dir: &Path) -> Option<CheckResult> {
    stored(dir).or_else(|| {
        read_row(dir, INCOMPLETE)
            .filter(|row| row.status == CheckStatus::Fail && row.data["could_not_run"] == true)
    })
}

fn read_row(dir: &Path, name: &str) -> Option<CheckResult> {
    let path = dir.join(name);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let row: CheckResult = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (acceptable(&row) && covers(&row, &interface_targets(dir).ok()?)).then_some(row)
}

/// Publish atomically without replacing completed evidence or recreating deleted folders.
fn keep(dir: &Path, row: &CheckResult) -> std::io::Result<()> {
    use std::io::Write as _;

    let bytes = serde_json::to_vec(row)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(std::io::Error::other("the row is too large"));
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&bytes)?;
    if row.data["could_not_run"] == true {
        // An explicit retry may have recovered STEP or lost that evidence.
        // Keep display, reviewer input and the replay hash on the same result.
        return file
            .persist(dir.join(INCOMPLETE))
            .map(|_| ())
            .map_err(|e| e.error);
    }
    let mut permissions = file.as_file().metadata()?.permissions();
    permissions.set_readonly(true);
    file.as_file().set_permissions(permissions)?;
    match file.persist_noclobber(dir.join(FILE)) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

impl Modeler {
    /// Review can proceed when only the viewing file was unavailable.
    pub(crate) fn review_files_of(&self, project_id: &str, number: u32) -> Option<CheckResult> {
        displayed(&self.data.version_dir(project_id, number).ok()?)
            .filter(CheckResult::step_verified)
    }

    /// What the STEP and 3MF files of version `number` hold against its design: the row kept
    /// with it, or, the first time, the engine's answer, which is then kept. An error says
    /// nothing about the files: nothing is kept and the next call tries again.
    pub async fn read_back(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
    ) -> Result<CheckResult, ModelingError> {
        let dir = self.data.version_dir(project_id, number)?;
        if let Some(row) = stored(&dir) {
            return Ok(row);
        }
        self.verify_files(scope, &dir, false).await
    }

    /// Verify a completed version directory, including an unpublished print
    /// copy. This takes only core-owned paths and runs no designer code.
    pub(super) async fn verify_files(
        &self,
        scope: &JobScope,
        dir: &Path,
        staged_step: bool,
    ) -> Result<CheckResult, ModelingError> {
        let mut files = super::geometry_inputs(dir);
        if staged_step {
            files.push(("staged.step", super::JobFile::Copy(dir.join("model.step"))));
        }
        let interfaces = interface_targets(dir).map_err(|source| ModelingError::Io {
            path: dir.join("result.json"),
            source,
        })?;
        let request = EngineRequest::ReadBack(ReadBackRequest {
            interfaces: interfaces.clone(),
            ..ReadBackRequest::default()
        });
        let job = self.jobs.run(scope, &request, files).await?;
        let mut row = match job.result.checks.as_slice() {
            [row] if acceptable(row) && covers(row, &interfaces) => row.clone(),
            _ => {
                return Err(JobError::MalformedResult {
                    reason: "file verification omitted its row or matching interface evidence"
                        .to_owned(),
                }
                .into());
            }
        };
        // The row stays for good: a later Hotend that writes its files better does not read
        // them again, so the row says which one wrote these.
        if let Some(data) = row.data.as_object_mut() {
            data.insert("hotend".to_owned(), env!("CARGO_PKG_VERSION").into());
        }
        // A temporary kernel failure is a failed verification for this run, but a
        // later explicit retry must be able to recover without changing the design.
        keep(dir, &row).map_err(|source| ModelingError::Io {
            path: dir.join(FILE),
            source,
        })?;
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn row(id: &str, status: CheckStatus) -> CheckResult {
        CheckResult {
            id: id.to_owned(),
            status,
            severity: CheckSeverity::Error,
            message: "The files match.".to_owned(),
            part: None,
            data: json!({"differences": []}),
        }
    }

    #[test]
    fn an_interface_report_is_bound_to_its_exact_build_target() {
        let dir = tempfile::tempdir().unwrap();
        let raw = r#"{"gap_mm":0.00000123456789}"#;
        let mut build = row("contract", CheckStatus::Pass);
        build.data = json!({
            "kind":"requirement","requirement_kind":"interface","met":true,
            "requirement":"mount","parts":["lug","plate"],"interface_target":raw,
            "target_sha256":"a".repeat(64),"unrelated":"omit"
        });
        let save = |build: &CheckResult| {
            let data = json!({"checks":[build, row("fit_pairs", CheckStatus::Pass)]});
            std::fs::write(dir.path().join("result.json"), data.to_string()).unwrap();
        };
        save(&build);
        let targets = interface_targets(dir.path()).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0]["interface_target"], raw);
        assert!(targets[0].get("unrelated").is_none());
        let request = EngineRequest::ReadBack(ReadBackRequest::default())
            .to_json()
            .unwrap();
        assert!(request.get("interfaces").is_none());
        let mut verified = row(CHECK_ID, CheckStatus::Pass);
        assert!(!covers(&verified, &targets));
        verified.data["step_interfaces"] = json!([{
            "requirement":"mount","parts":["lug","plate"],"build_met":true,"met":true,
            "target_sha256":"a".repeat(64),"comparison":"same",
            "declaration_sha256":crate::util::sha256_hex(raw.as_bytes())
        }]);
        assert!(covers(&verified, &targets));
        keep(dir.path(), &verified).unwrap();
        assert_eq!(stored(dir.path()), Some(verified.clone()));
        verified.data["step_interfaces"][0]["met"] = json!(false);
        assert!(!covers(&verified, &targets));
        for (field, changed) in [
            ("parts", json!(["plate", "lug"])),
            ("requirement", json!("other")),
            ("interface_target", json!("{}")),
            ("target_sha256", json!("b".repeat(64))),
            ("met", json!(false)),
        ] {
            let mut stale = build.clone();
            stale.data[field] = changed;
            save(&stale);
            assert_eq!(stored(dir.path()), None);
        }
    }

    #[test]
    fn a_row_is_kept_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(stored(dir.path()), None);
        let first = row(CHECK_ID, CheckStatus::Pass);
        keep(dir.path(), &first).unwrap();
        keep(dir.path(), &row(CHECK_ID, CheckStatus::Fail)).unwrap();
        assert_eq!(stored(dir.path()), Some(first));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE], "no temporary file is left");
    }

    #[test]
    fn an_incomplete_row_is_visible_but_never_accepted_as_a_completed_comparison() {
        let dir = tempfile::tempdir().unwrap();
        let old = row(CHECK_ID, CheckStatus::Pass);
        std::fs::write(
            dir.path().join("readback.json"),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        assert_eq!(displayed(dir.path()), None);
        let mut failure = row(CHECK_ID, CheckStatus::Fail);
        failure.data["could_not_run"] = json!(true);
        keep(dir.path(), &failure).unwrap();
        assert_eq!(displayed(dir.path()), Some(failure.clone()));
        failure.data["formats"] = json!({"step":"pass","threemf":"unverified"});
        keep(dir.path(), &failure).unwrap();
        assert!(displayed(dir.path()).unwrap().viewer_only_failure());
        assert_eq!(stored(dir.path()), None);
        keep(dir.path(), &old).unwrap();
        assert_eq!(displayed(dir.path()), Some(old));
    }

    #[test]
    fn a_row_of_anything_else_is_not_shown() {
        let mut part = row(CHECK_ID, CheckStatus::Pass);
        part.part = Some("lid".to_owned());
        for bad in [
            row("min_wall", CheckStatus::Pass),
            row(CHECK_ID, CheckStatus::Warn),
            row(CHECK_ID, CheckStatus::Skipped),
            part,
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(FILE), serde_json::to_vec(&bad).unwrap()).unwrap();
            assert_eq!(stored(dir.path()), None, "{bad:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{").unwrap();
        assert_eq!(stored(dir.path()), None);
    }

    #[test]
    fn a_row_too_large_is_neither_kept_nor_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut large = row(CHECK_ID, CheckStatus::Pass);
        large.data = json!("x".repeat(300 * 1024));
        assert!(keep(dir.path(), &large).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        std::fs::write(dir.path().join(FILE), serde_json::to_vec(&large).unwrap()).unwrap();
        assert_eq!(stored(dir.path()), None);
    }

    #[test]
    fn a_deleted_version_is_not_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("0007");
        assert!(keep(&gone, &row(CHECK_ID, CheckStatus::Pass)).is_err());
        assert!(!gone.exists());
    }
}
