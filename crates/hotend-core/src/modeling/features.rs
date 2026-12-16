//! Targeted authoring. Parse only in the worker, keep the script as the single source
//! of truth and send candidates through the regular verified build/commit path.
use std::collections::VecDeque;

use super::{
    BuildReport, DesignTurn, EngineLimits, EngineRequest, EngineResult, JobFile, JobScope, Modeler,
    ModelingError, Mutex, Version, sha256_hex, turn,
};
use crate::engine::{CheckSeverity, CheckStatus, FeatureChange, FeatureIndex, FeaturesRequest};
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy)]
pub(crate) struct Base<'a> {
    pub number: u32,
    pub preserve: &'a [String],
    pub targeted: bool,
}

impl Base<'_> {
    pub fn slider(number: u32) -> Self {
        Self {
            number,
            preserve: &[],
            targeted: false,
        }
    }

    /// Both candidate previews and final builds compare with the same sealed inputs.
    pub fn stage_inputs(
        self,
        modeler: &Modeler,
        project_id: &str,
        files: &mut super::JobFiles,
    ) -> Result<(), ModelingError> {
        if !self.preserve.is_empty() {
            let dir = modeler.data.version_dir(project_id, self.number)?;
            files.push(("prior.brep", JobFile::Copy(dir.join("model.brep"))));
            files.push((
                "prior.parts.json",
                JobFile::Copy(dir.join("model.parts.json")),
            ));
        }
        Ok(())
    }

    pub fn verify(self, current: Option<u32>) -> Result<(), ModelingError> {
        if current != Some(self.number) {
            return Err(ModelingError::DesignConflict(format!(
                "Version {} is no longer current. Refresh with list_features before editing. No change saved.",
                self.number
            )));
        }
        Ok(())
    }
}

fn measured_match(row: &crate::engine::CheckResult) -> bool {
    const TOLERANCE: f64 = 1e-5;
    row.status == CheckStatus::Pass
        && row.severity == CheckSeverity::Error
        && row.data["tolerance_mm3"].as_f64() == Some(TOLERANCE)
        && ["added_mm3", "removed_mm3"].iter().all(|field| {
            row.data[field]
                .as_f64()
                .is_some_and(|v| (0.0..=TOLERANCE).contains(&v))
        })
}

pub(super) fn require_preserved(
    parts: &[String],
    result: &EngineResult,
) -> Result<(), ModelingError> {
    for part in parts {
        let mut checks = result
            .checks
            .iter()
            .filter(|c| c.id == "preserved_part" && c.part.as_ref() == Some(part));
        if !checks.next().is_some_and(measured_match)
            || checks.next().is_some()
            || !result.parts.iter().any(|p| p.name == *part)
        {
            return Err(ModelingError::DesignConflict(format!(
                "No independent geometry match for {part}. No change saved."
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(super) struct IndexCache(Mutex<VecDeque<FeatureIndex>>);

/// Only metadata of immutable source. A cache hit conveys no authority over a version.
impl IndexCache {
    fn lookup(&self, hash: &str) -> Option<FeatureIndex> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|i| i.source_sha256 == hash)
            .cloned()
    }

    fn remember(&self, index: &FeatureIndex) {
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        entries.truncate(15);
        entries.push_front(index.clone());
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditRequest {
    pub version: u32,
    edits: Vec<Replacement>,
    #[serde(default)]
    preserve_parts: Vec<String>,
    #[serde(default)]
    restore_from: Option<u32>,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Replacement {
    kind: String,
    name: String,
    replacement: Option<String>,
}

fn invalid(why: &str) -> ModelingError {
    ModelingError::Invalid(why.into())
}

/// Read and verify the immutable script once. Every worker response is still
/// checked against this version's digest and its exact source bytes.
struct Source {
    version: Version,
    code: String,
}

impl Modeler {
    fn feature_source(&self, version: Version) -> Result<Source, ModelingError> {
        let code = self.read_code(&version)?;
        Ok(Source { version, code })
    }

    async fn indexed_source(
        &self,
        scope: &JobScope,
        source: &Source,
        edits: Vec<FeatureChange>,
        restore: Option<String>,
    ) -> Result<FeatureIndex, ModelingError> {
        let code = &source.code;
        let hash = source.version.code_sha256.as_str();
        let editing = !edits.is_empty();
        if !editing && let Some(index) = self.feature_cache.lookup(hash) {
            return Ok(index);
        }
        let mut inputs = vec![("model.py", JobFile::Bytes(code.as_bytes().to_vec()))];
        if let Some(old) = restore {
            inputs.push(("restore.py", JobFile::Bytes(old.into_bytes())));
        }
        let request = EngineRequest::Features(FeaturesRequest {
            edits,
            limits: EngineLimits {
                wall_seconds: 15,
                ..Default::default()
            },
        });
        let mut job = self.jobs.run(scope, &request, inputs).await?;
        let Some(index) = job.result.features.take() else {
            let reason = job
                .result
                .error
                .as_ref()
                .map_or("No feature index available.", |e| &e.message);
            return Err(invalid(reason));
        };
        if index.source_sha256 != hash || index.code.is_some() != editing {
            return Err(invalid("Inconsistent source identity in feature result."));
        }
        for item in &index.items {
            if code
                .get(item.start..item.end)
                .is_none_or(|s| sha256_hex(s.as_bytes()) != item.sha256)
            {
                return Err(invalid("Invalid source span in feature result."));
            }
        }
        if !editing {
            self.feature_cache.remember(&index);
        }
        Ok(*index)
    }

    async fn indexed_version(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        base: Option<Base<'_>>,
    ) -> Result<(Source, FeatureIndex), ModelingError> {
        let version = self.current_version(project_id, chat_id)?;
        if let Some(base) = base {
            base.verify(Some(version.number))?;
        }
        let source = self.feature_source(version)?;
        let index = self.indexed_source(scope, &source, vec![], None).await?;
        Ok((source, index))
    }

    pub(crate) async fn feature_index(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
    ) -> Result<(Version, FeatureIndex), ModelingError> {
        let (source, index) = self
            .indexed_version(scope, project_id, chat_id, None)
            .await?;
        Ok((source.version, index))
    }

    /// Index the checked base once before launching independent patch jobs.
    /// The preview rechecks the base under the project lock.
    pub(crate) async fn preview_feature_pair(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        base: Base<'_>,
        [left, right]: [Vec<Replacement>; 2],
        design: &DesignTurn,
    ) -> Result<[super::preview::Candidate; 2], ModelingError> {
        let (source, index) = self
            .indexed_version(scope, project_id, chat_id, Some(base))
            .await?;
        let patch = |edits| Box::pin(self.feature_candidate(scope, &source, &index, edits, None));
        let ((a, _), (b, _)) = tokio::try_join!(patch(left), patch(right))?;
        self.preview_pair(scope, project_id, chat_id, [&a, &b], Some(base), design)
            .await
    }

    async fn feature_candidate(
        &self,
        scope: &JobScope,
        source: &Source,
        index: &FeatureIndex,
        edits: Vec<Replacement>,
        restore: Option<String>,
    ) -> Result<(String, String), ModelingError> {
        let mut changes = Vec::new();
        let mut names = Vec::new();
        for r in edits {
            let item = index
                .items
                .iter()
                .find(|i| i.name == r.name && i.kind == r.kind)
                .ok_or_else(|| {
                    invalid("Unknown or ambiguous feature. Check list_features. Only existing entries can be replaced. To add a new requirement, use write_model_code with the full source and preserve the existing targets.")
                })?;
            let value = match r.replacement {
                Some(text) if r.kind == "function" => Value::String(text),
                Some(text) => {
                    let value: Value = serde_json::from_str(&text).map_err(|_| {
                        invalid("Give a complete JSON object for a parameter or requirement.")
                    })?;
                    if !value.is_object() {
                        return Err(invalid("Expected a complete JSON object."));
                    }
                    value
                }
                None if restore.is_some() => Value::Null,
                None => return Err(invalid("Supply a replacement or restore_from.")),
            };
            names.push(format!("{} {}", r.kind, r.name));
            changes.push(FeatureChange {
                kind: r.kind,
                name: r.name,
                sha256: item.sha256.clone(),
                value,
            });
        }
        let candidate = self
            .indexed_source(scope, source, changes, restore)
            .await?
            .code
            .ok_or_else(|| invalid("The edit produced no model."))?;
        if source.code == candidate {
            return Err(invalid("The feature edit changes nothing."));
        }
        Ok((candidate, names.join(", ")))
    }

    pub(crate) async fn edit_features(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        edit: EditRequest,
        design: &DesignTurn,
    ) -> Result<BuildReport, ModelingError> {
        let base = Base {
            number: edit.version,
            preserve: &edit.preserve_parts,
            targeted: true,
        };
        let (source, index) = self
            .indexed_version(scope, project_id, chat_id, Some(base))
            .await?;
        let restore = if let Some(n) = edit.restore_from {
            if !edit.edits.iter().any(|item| item.replacement.is_none())
                || n >= edit.version
                || !self.store.chat_line(project_id, chat_id)?.contains(&n)
            {
                return Err(invalid(
                    "Restore an omitted replacement from an earlier version on this chat's line.",
                ));
            }
            Some(
                self.feature_source(self.store.version(project_id, n)?)?
                    .code,
            )
        } else {
            None
        };
        let (candidate, mut note) = self
            .feature_candidate(scope, &source, &index, edit.edits, restore)
            .await?;
        if let Some(n) = edit.restore_from {
            note.push_str(&format!(" (restore from v{n})"));
        }
        if !edit.note.is_empty() {
            note.push_str(" — ");
            note.push_str(&edit.note);
        }
        let note = crate::util::truncate(&note, 450);
        self.build_version_as(
            scope,
            project_id,
            chat_id,
            &candidate,
            Default::default(),
            "edit_features",
            &note,
            true,
            Some(turn::Edit {
                design,
                parameter: None,
            }),
            Some(base),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::CheckResult;
    use serde_json::json;

    #[test]
    fn a_pass_without_both_bounded_volume_measurements_is_insufficient() {
        let mut row = CheckResult {
            id: "preserved_part".into(),
            status: CheckStatus::Pass,
            severity: CheckSeverity::Error,
            message: String::new(),
            part: Some("box".into()),
            data: json!({"tolerance_mm3":1e-5,"added_mm3":0}),
        };
        assert!(!measured_match(&row));
        row.data["removed_mm3"] = json!(1e-5);
        assert!(measured_match(&row));
        row.data["removed_mm3"] = json!(0.02);
        assert!(!measured_match(&row));
        row.data["tolerance_mm3"] = json!(1);
        assert!(!measured_match(&row));
    }
}
