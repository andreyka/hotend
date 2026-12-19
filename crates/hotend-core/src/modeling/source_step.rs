//! A native source belongs to the project's first immutable version. Every
//! script job gets a fresh copy of that source, never a sandbox-visible path
//! to the project or to the file picked by the maker.
use super::{
    BuildRequest, BuiltFor, CheckOptions, EngineContext, EngineRequest, EngineStatus, JobFile,
    JobFiles, JobScope, Modeler, ModelingError, publication, sha256_hex, turn,
};
use crate::engine::{CheckResult, CheckStatus, EngineResult};
use crate::import::read_capped;
use crate::store::{NewVersion, Project, VersionStatus};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const SOURCE: &str = "source.step";
const SIGNATURE: &str = "# Hotend STEP SHA-256 ";
const SPLIT_SEED: &str = r#"PARAMS = {}

def build(p, ctx):
    return ctx.split_for_print(planning_nozzle=PLAN, planning_version=2)
"#;

const SEED: &str = r#"PARAMS = {}

def build(p, ctx):
    source = ctx.source_step()
    solids = source.solids()
    # Preserve larger assemblies as a compound beyond the 64 named part limit.
    if len(solids) == 1 or len(solids) > 64:
        return {"source": source}
    return {"source_" + str(i + 1): solid for i, solid in enumerate(solids)}
"#;

fn invalid(why: &str) -> ModelingError {
    ModelingError::Invalid(why.into())
}

fn picked(path: &Path) -> Result<Vec<u8>, ModelingError> {
    let bad = || {
        invalid(
            "Choose a readable, nonempty STEP file (.step or .stp), up to 64 MiB, without symbolic links.",
        )
    };
    if !path
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("step") || ext.eq_ignore_ascii_case("stp"))
    {
        return Err(bad());
    }
    let path = std::path::absolute(path).map_err(|_| bad())?;
    if !path.symlink_metadata().is_ok_and(|m| m.is_file())
        || path
            .ancestors()
            .skip(1)
            .any(|part| !part.symlink_metadata().is_ok_and(|m| !m.is_symlink()))
    {
        return Err(bad());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| bad())?;
    let meta = file.metadata().map_err(|_| bad())?;
    if !meta.is_file() || !(1..=MAX_BYTES).contains(&meta.len()) {
        return Err(bad());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad())?;
    if bytes.len() as u64 != meta.len() {
        return Err(bad());
    }
    Ok(bytes)
}

// The database binds the seed script to version 1. Its fixed first line
// in turn binds the original bytes, independently of any later user code.
fn verified_source(root: &Path, dir: &Path, hash: &str) -> Result<Arc<Vec<u8>>, ModelingError> {
    let bad = || {
        invalid("The original STEP is missing or changed. Restore version 1 or reimport the STEP.")
    };
    let base = dir
        .strip_prefix(root)
        .map_err(|_| bad())?
        .to_str()
        .ok_or_else(bad)?
        .replace('\\', "/");
    let code = read_capped(
        root,
        &format!("{base}/model.py"),
        super::MAX_CODE_BYTES as u64,
    )
    .map_err(|_| bad())?;
    if sha256_hex(&code) != hash {
        return Err(bad());
    }
    let bytes = read_capped(root, &format!("{base}/{SOURCE}"), MAX_BYTES).map_err(|_| bad())?;
    if !code.starts_with(format!("{SIGNATURE}{}\n", sha256_hex(&bytes)).as_bytes()) {
        return Err(bad());
    }
    Ok(Arc::new(bytes))
}

struct SplitSource<'a> {
    master: &'a Project,
    version: u32,
    digest: &'a str,
}

/// A dual-nozzle reach warning is acceptable only when the main nozzle
/// is positively identified as fitting. The warning stays on the copy.
fn main_fits(row: &CheckResult, main: i64) -> bool {
    matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
        && row.data["could_not_run"] != true
        && row.data["nozzles"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|n| n["nozzle_id"].as_i64() == Some(main) && n["fits"] == true)
        })
}

fn verified_pieces(result: &EngineResult, main: i64) -> bool {
    result.status == EngineStatus::Ok
        && result.design_eligible()
        && (2..=8).contains(&result.parts.len())
        && result.checks.iter().any(|c| {
            c.id == "parts_do_not_intersect"
                && c.part.is_none()
                && c.status == CheckStatus::Pass
                && c.data["could_not_run"] != true
        })
        && result.parts.iter().all(|part| {
            let measured = |id: &str| {
                result.checks.iter().find(|c| {
                    c.id == id
                        && c.part.as_ref() == Some(&part.name)
                        && c.data["could_not_run"] != true
                })
            };
            part.is_valid
                && part.is_manifold
                && part.solids == 1
                && part.volume > 0.0
                && [
                    "valid_solid",
                    "manifold",
                    "single_solid_per_part",
                    "min_wall",
                ]
                .iter()
                .all(|id| measured(id).is_some_and(|c| c.status == CheckStatus::Pass))
                && measured("fits_build_volume").is_some_and(|c| main_fits(c, main))
        })
}

impl Modeler {
    /// Run only a fixed import script. No model or network is needed to open
    /// the part. Only a complete, checked set of artifacts can create a project.
    pub(crate) async fn import_step(
        &self,
        project: Project,
        path: &Path,
    ) -> Result<Project, ModelingError> {
        self.build_source(project, path, None).await
    }

    /// Only an explicitly selected, oversized master can create a split copy.
    /// Re-export the frozen B-rep and verify that STEP, rather than running
    /// user code again or trusting a possibly stale model.step file.
    pub(crate) async fn split_for_print(
        &self,
        draft: Project,
        master: &Project,
        number: u32,
    ) -> Result<Project, ModelingError> {
        let detail = self.version_detail(&master.id, number)?;
        let result = &detail.result;
        if !result.is_split_candidate()
            || detail
                .files
                .as_ref()
                .is_some_and(|c| c.status != CheckStatus::Pass || !c.step_verified())
        {
            return Err(invalid(
                "Split a single solid only when printer size is its sole failed check.",
            ));
        }
        let scope = JobScope::default();
        let temp = tempfile::tempdir_in(self.data.jobs_dir())
            .map_err(|_| invalid("Could not stage the manufacturing copy."))?;
        let files = self
            .export(
                &scope,
                &master.id,
                Some(number),
                vec![crate::engine::ExportFormat::Step],
                None,
                temp.path(),
            )
            .await?;
        let [file] = files.as_slice() else {
            return Err(invalid("Could not verify the master STEP."));
        };
        let origin = SplitSource {
            master,
            version: number,
            digest: &file.sha256,
        };
        Box::pin(self.build_source(draft, &file.path, Some(origin))).await
    }

    async fn build_source(
        &self,
        project: Project,
        path: &Path,
        split: Option<SplitSource<'_>>,
    ) -> Result<Project, ModelingError> {
        let path = path.to_owned();
        let (source, hash) = tokio::task::spawn_blocking(move || {
            let bytes = picked(&path)?;
            let hash = sha256_hex(&bytes);
            Ok::<_, ModelingError>((Arc::new(bytes), hash))
        })
        .await
        .map_err(|_| invalid("STEP file selection was interrupted."))??;
        let is_split = split.is_some();
        let (seed, origin, note) = if let Some(source) = &split {
            if source.digest != hash {
                return Err(invalid("The master STEP changed while preparing the copy."));
            }
            let note = format!(
                "Split copy from {} v{}. Flat seams only. Verify joining and strength before use.",
                source.master.name, source.version
            );
            (SPLIT_SEED, "print_variant", note)
        } else {
            (SEED, "import_step", "Original STEP".to_owned())
        };
        let settings = self.settings()?;
        let calibration = self
            .data
            .root()
            .join("calibration")
            .join(format!("{}.json", settings.printer_id));
        let built_for = BuiltFor::of(&settings, &calibration);
        let (context, mut files) = self.context_for(&settings);
        let nozzle = context.printer.as_ref().and_then(|p| {
            p.nozzles
                .iter()
                .find(|n| n.role == "main")
                .or_else(|| p.nozzles.first())
        });
        let main = nozzle.map(|n| n.id);
        // Freeze the planning inputs in the saved script. A later profile
        // may reject the plates, but cannot move seams during a rebuild.
        let mut code = format!("{SIGNATURE}{hash}\n{seed}");
        if is_split {
            let (n, r) = nozzle
                .and_then(|n| n.reach.as_ref().map(|r| (n, r)))
                .ok_or_else(|| invalid("Choose a printer with a known build volume."))?;
            let plan = (
                r.x[1] - r.x[0],
                r.y[1] - r.y[0],
                r.z[1] - r.z[0],
                n.diameter,
            );
            code = code.replace("planning_nozzle=PLAN", &format!("planning_nozzle={plan:?}"));
        }
        files.push(("model.py", JobFile::Bytes(code.as_bytes().to_vec())));
        files.push((SOURCE, JobFile::StepSource(source.clone())));
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".into(),
            context,
            checks: CheckOptions {
                verify_determinism: is_split,
                inventory_bores: !is_split,
                min_wall: crate::profiles::wall_limit(&settings),
                ..CheckOptions::product()
            },
            ..BuildRequest::default()
        });
        let scope = JobScope::default();
        let job = self.jobs.run(&scope, &request, files).await?;
        if is_split && main.is_none_or(|id| !verified_pieces(&job.result, id)) {
            return Err(invalid(
                "No verified straight split fits this printer. The original is unchanged. Try another printer or design a custom joint.",
            ));
        }
        let status = match job.result.status {
            EngineStatus::Ok => VersionStatus::Ok,
            EngineStatus::CheckError => VersionStatus::CheckError,
            EngineStatus::ModelError => {
                // Only the trusted STEP reader's own diagnostics are path-free.
                // Never echo a native exception, traceback or arbitrary worker output.
                let message = match &job.result.error {
                    Some(error) if error.kind == "SourceStepError" => &error.message,
                    Some(error) if error.kind == "NotASolid" => {
                        "This STEP contains no solid body. Export closed solids instead of surfaces."
                    }
                    Some(error)
                        if error.kind == "AttributeError"
                            && error.message.contains("source_step") =>
                    {
                        "This engine cannot open native STEP projects. Update the Hotend engine and retry."
                    }
                    _ => {
                        "Hotend could not build a preview from this STEP. Export a self-contained STEP with valid solid bodies."
                    }
                };
                return Err(invalid(message));
            }
            // The job runner normally returns the more specific JobError first.
            EngineStatus::Timeout => return Err(invalid("STEP import timed out.")),
            EngineStatus::InternalError => {
                return Err(invalid("The engine failed during STEP import."));
            }
        };
        let mut record = turn::record(&job.result, None, None, None);
        if let Some(parent) = split {
            record["manufacturing_copy"] = serde_json::json!({
                "kind": "planar_split", "master_project": parent.master.id, "master_version": parent.version,
                "step_sha256": parent.digest, "joint_strength": "unverified"
            });
        }
        let first = NewVersion {
            parent: None,
            origin: origin.into(),
            note,
            code_sha256: sha256_hex(code.as_bytes()),
            status,
            params: job.result.params.clone(),
        };
        let (staged, ()) = publication::stage_checked(&scope, &self.data.jobs_dir(), move |dir| {
            // Keep the host's original bytes. Never copy the job's input back.
            let path = dir.join(SOURCE);
            std::fs::write(&path, &*source).map_err(|source| ModelingError::Io { path, source })?;
            publication::stage_version(&job, dir, &code, &built_for, None, &[], &record, None)?;
            Ok(())
        })
        .await?;
        if is_split {
            let row = self.verify_files(&scope, staged.path(), true).await?;
            let step = staged.path().join("model.step");
            let digest = tokio::task::spawn_blocking(move || picked(&step).map(|b| sha256_hex(&b)))
                .await
                .map_err(|_| invalid("Split file verification was interrupted."))??;
            if row.status != CheckStatus::Pass
                || !row.step_verified()
                || row.data["formats"]["threemf"] != "pass"
                || row.data["staged_step_sha256"].as_str() != Some(&digest)
            {
                return Err(invalid(
                    "The split files did not pass verification. The original is unchanged.",
                ));
            }
        }
        Ok(self
            .store
            .publish_import(&self.data, project, staged.path(), first)?)
    }

    /// Validate the stored STEP against the first version's immutable source
    /// hash. A changed file or a substituted directory must never change a build.
    pub(super) async fn script_context(
        &self,
        project_id: &str,
    ) -> Result<(EngineContext, JobFiles), ModelingError> {
        self.script_context_for(project_id, &self.settings()?).await
    }

    pub(super) async fn script_context_for(
        &self,
        project_id: &str,
        settings: &crate::settings::Settings,
    ) -> Result<(EngineContext, JobFiles), ModelingError> {
        let (context, mut files) = self.context_for(settings);
        if let Some(hash) = self.store.step_seed_hash(project_id)? {
            let root = self.data.root().to_owned();
            let dir = self.data.version_dir(project_id, 1)?;
            let source = tokio::task::spawn_blocking(move || verified_source(&root, &dir, &hash))
                .await
                .map_err(|_| invalid("STEP source verification was interrupted."))??;
            files.push((SOURCE, JobFile::StepSource(source)));
        }
        Ok((context, files))
    }

    /// No native file bytes, paths, names or STEP metadata enter either prompt.
    pub(crate) fn step_summary(&self, project_id: &str) -> Result<Option<String>, ModelingError> {
        if self.store.step_seed_hash(project_id)?.is_none() {
            return Ok(None);
        }
        let first = self.version_detail(project_id, 1)?;
        let kind = if first.version.origin == "print_variant" {
            "Version 1 contains the split pieces. ctx.source_step() is the unsplit master. Preserve seams and verify joining separately."
        } else {
            "Version 1 is the original STEP."
        };
        let result = first.result;
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for part in &result.parts {
            for axis in 0..3 {
                min[axis] = min[axis].min(part.bbox.min[axis]);
                max[axis] = max[axis].max(part.bbox.max[axis]);
            }
        }
        let volume: f64 = result.parts.iter().map(|p| p.volume).sum();
        let xyz = |[x, y, z]: [f64; 3]| format!("({x:.4}, {y:.4}, {z:.4})");
        let mut summary = format!(
            "{kind} Solid count {}, XYZ min {} and max {} mm, total volume {volume:.4} mm³.",
            result
                .parts
                .iter()
                .map(|p| u64::from(p.solids))
                .sum::<u64>(),
            xyz(min),
            xyz(max)
        );
        // A print variant's first version is the split model, not the master.
        if first.version.origin == "import_step" {
            let mut spans = String::new();
            crate::review::bore_positions(&mut spans, &result.bore_inventory);
            if !spans.is_empty() {
                summary.push_str("\nOriginal ");
                summary.push_str(spans.trim_end());
                summary.push_str(
                    "\nThis list can be partial. Measure the active part before editing.",
                );
            }
        }
        Ok(Some(summary))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::core::{Core, CoreConfig, SecretBackend};
    use crate::secrets::MemorySecretStore;
    use std::fs;

    #[test]
    fn refuses_links_and_limits_before_parsing() {
        let temp = tempfile::tempdir().unwrap();
        let step = temp.path().join("private.stp");
        fs::File::create(&step)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        let error = picked(&step).unwrap_err().to_string();
        assert!(!error.contains("private.stp"));
        fs::write(&step, b"abc").unwrap();
        assert_eq!(picked(&step).unwrap(), b"abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = temp.path().join("alias.step");
            symlink(&step, &link).unwrap();
            assert!(picked(&link).is_err());
            let link_dir = temp.path().join("folder");
            symlink(temp.path(), &link_dir).unwrap();
            assert!(picked(&link_dir.join("private.stp")).is_err());
        }
    }

    #[tokio::test]
    async fn split_copy_is_separate_checked_and_preserves_master() {
        let Some(runtime) = crate::testutil::sandboxed_python("split_copy").await else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(CoreConfig {
            data_dir: Some(temp.path().join("data")),
            runtime: Some(runtime),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            ..CoreConfig::default()
        })
        .await
        .unwrap();
        let original = core.project_create("Panel").await.unwrap().id;
        let script = r#"from build123d import Box
PARAMS = {}
def build(p,ctx):
    return {"beam": Box(400, 40, 8)}
"#;
        let built = core
            .model_build(&original, None, script, Default::default(), "Master")
            .await
            .unwrap();
        assert!(built.result.design_eligible());
        assert_eq!(built.result.status, EngineStatus::CheckError);
        assert!(built.result.is_split_candidate());
        let report = crate::gateway::render::build_report(&built, None);
        assert!(report.contains("Create split copy"));
        assert!(!report.contains("print verdict:"));
        let mut missing = built.result.clone();
        for row in &mut missing.checks {
            if row.id == "fits_build_volume" {
                row.part = None;
            }
        }
        assert!(!missing.is_split_candidate());
        let master = core.version_get(&original, 1).await.unwrap();
        let step = master.dir.join("model.step");
        let bytes = fs::read(&step).unwrap();
        let copy = core.project_split_for_print(&original, 1).await.unwrap();
        assert_ne!(original, copy.id);
        assert_eq!(fs::read(&step).unwrap(), bytes);
        assert_eq!(core.versions_list(&original).await.unwrap().len(), 1);
        assert!(core.project_has_source_step(&copy.id).await.unwrap());
        let first = core.version_get(&copy.id, 1).await.unwrap();
        assert_eq!(first.version.origin, "print_variant");
        assert!(first.result.bore_inventory.is_empty());
        let design: serde_json::Value =
            serde_json::from_slice(&fs::read(first.dir.join("design.json")).unwrap()).unwrap();
        assert_eq!(design["manufacturing_copy"]["master_project"], original);
        assert_eq!(design["manufacturing_copy"]["master_version"], 1);
        assert_eq!(first.version.status, VersionStatus::Ok);
        assert_eq!(first.result.parts.len(), 2);
        assert!((first.result.parts.iter().map(|p| p.volume).sum::<f64>() - 128000.0).abs() < 1e-3);
        assert!(
            first
                .result
                .checks
                .iter()
                .any(|c| c.id == "exported_files" && c.status == crate::engine::CheckStatus::Pass)
        );
        let row = first
            .result
            .checks
            .iter()
            .find(|c| c.id == "exported_files")
            .unwrap();
        assert_eq!(
            row.data["staged_step_sha256"],
            sha256_hex(&fs::read(first.dir.join("model.step")).unwrap())
        );
        for id in [
            "manifold",
            "valid_solid",
            "single_solid_per_part",
            "parts_do_not_intersect",
        ] {
            let mut incomplete = first.result.clone();
            incomplete.checks.retain(|c| c.id != id);
            assert!(!verified_pieces(&incomplete, 1));
        }
        let prep = core
            .prepare_run(&copy.id, Some(1), Default::default())
            .await
            .unwrap();
        assert!(prep.unplaced.is_empty() && !prep.plates.is_empty());
        assert!(core.project_split_for_print(&copy.id, 1).await.is_err());
        let wide = script.replace("400, 40, 8", "620, 620, 20");
        let _built = core
            .model_build(&original, None, &wide, Default::default(), "Too wide")
            .await
            .unwrap();
        assert!(core.project_split_for_print(&original, 2).await.is_err());
        assert_eq!(core.projects_list().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn source_step_assembly_can_open_when_too_large_to_print() {
        let Some(runtime) = crate::testutil::sandboxed_python("source_step_assembly").await else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(CoreConfig {
            data_dir: Some(temp.path().join("data")),
            runtime: Some(runtime),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            ..CoreConfig::default()
        })
        .await
        .unwrap();
        let original = core.project_create("Assembly fixture").await.unwrap().id;
        let model = r#"from build123d import Box, Cylinder, Pos
PARAMS = {}
def build(p,ctx):
    beam = Box(900, 10, 10) - Pos(-111.5, 0, 0) * Cylinder(2, 12)
    return {"beam": beam, "post": Pos(600, 0, 0) * Box(258, 110, 110)}
"#;
        let built = core
            .model_build(&original, None, model, Default::default(), "Assembly")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let step = core
            .data_dir()
            .join("projects")
            .join(&original)
            .join("versions/1/model.step");
        let imported = core
            .project_create_from_step("Assembly", &step)
            .await
            .unwrap();
        let first = core.version_get(&imported.id, 1).await.unwrap();
        assert_eq!(first.version.status, VersionStatus::CheckError);
        assert_eq!(first.result.parts.len(), 2);
        assert_eq!(first.result.parts[0].name, "source_1");
        assert_eq!(first.result.parts[1].name, "source_2");
        let volume = 900. * 10. * 10. + 258. * 110. * 110. - 40. * std::f64::consts::PI;
        assert!((first.result.parts.iter().map(|p| p.volume).sum::<f64>() - volume).abs() < 1e-4);
        let mut text = String::new();
        crate::review::bore_positions(&mut text, &first.result.bore_inventory);
        assert!(
            text.contains("diameter 4 through, center (-111.5, 0, 0), axis (0, 0, 1), length 10"),
            "{text}"
        );
        // The 258 mm post fits the main nozzle only when turned upright.
        // Both sides are 110 mm wide so even a 45° resting pose needs 260.2 mm.
        // The shorter auxiliary reach still warrants a warning.
        // Import and a later check of the same source must agree on its orientation.
        let post_fit = |result: &crate::engine::EngineResult| {
            result
                .checks
                .iter()
                .find(|row| {
                    row.id == "fits_build_volume" && row.data["size"][0].as_f64() == Some(258.0)
                })
                .cloned()
                .unwrap()
        };
        let fit = post_fit(&first.result);
        assert_eq!(
            fit.status,
            crate::engine::CheckStatus::Warn,
            "{}",
            fit.message
        );
        assert!(
            fit.data["nozzles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|nozzle| { nozzle["role"] == "main" && nozzle["fits"] == true })
        );
        assert!(fit.data["orientation"]["turned"].is_string());
        assert_ne!(fit.data["orientation"]["turned"], "as modelled");
        let rechecked = core
            .checks_run(&imported.id, None, None, false)
            .await
            .unwrap();
        assert_eq!(fit.data, post_fit(&rechecked).data);
    }

    #[tokio::test]
    async fn source_step_opens_measured_v1_and_survives_forks_and_relaunch() {
        let Some(runtime) = crate::testutil::sandboxed_python("source_step").await else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let cfg = || CoreConfig {
            data_dir: Some(temp.path().join("data")),
            runtime: Some(runtime.clone()),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            ..CoreConfig::default()
        };
        let core = Core::open(cfg()).await.unwrap();
        let file = temp.path().join("private.STP");
        fs::write(&file, b"This is not a STEP").unwrap();
        let error = core
            .project_create_from_step("invalid", &file)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("starting STEP"), "{error}");
        assert!(!error.contains("private.STP"));
        assert!(core.projects_list().await.unwrap().is_empty());
        let original = core.project_create("Fixture").await.unwrap().id;
        assert!(!core.project_has_source_step(&original).await.unwrap());
        let model = r#"from build123d import Box, Pos
PARAMS = {}
def build(p,ctx):
    return {"body": Pos(20, 3, 2)*Box(20, 10, 4)}
"#;
        let built = core
            .model_build(&original, None, model, Default::default(), "Fixture")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let step = core
            .data_dir()
            .join("projects")
            .join(&original)
            .join("versions/1/model.step");
        let file = temp.path().join("model.step");
        let original_bytes = fs::read(step).unwrap();
        fs::write(&file, &original_bytes).unwrap();
        let project = core
            .project_create_from_step("Imported", &file)
            .await
            .unwrap();
        assert_eq!(project.current_version, Some(1));
        let id = project.id;
        assert!(core.project_has_source_step(&id).await.unwrap());
        let start = core.version_get(&id, 1).await.unwrap();
        assert_eq!(start.version.origin, "import_step");
        assert_eq!(start.result.parts[0].name, "source");
        assert!((start.result.parts[0].bbox.min[0] - 10.).abs() < 1e-5);
        assert!((start.result.parts[0].volume - 800.).abs() < 1e-5);
        assert!(!core.version_mesh(&id, 1).await.unwrap().is_empty());
        // Move the input away before reopening to prove that the saved source is local.
        let moved = temp.path().join("moved.step");
        fs::rename(&file, &moved).unwrap();
        drop(core);
        let core = Core::open(cfg()).await.unwrap();
        let chat = core.chat_create(&id, 1, None).await.unwrap();
        let edit = r#"from build123d import Box, Pos
PARAMS = {}
def build(p,ctx):
    return {"source": ctx.source_step() - Pos(20,3,2)*Box(4,4,10)}
"#;
        let changed = core
            .model_build(&id, Some(&chat.id), edit, Default::default(), "Slot")
            .await
            .unwrap();
        assert_eq!(
            changed.version.as_ref().map(|v| v.number),
            Some(2),
            "{:?}",
            changed.result.error
        );
        assert!((changed.result.parts[0].volume - 736.).abs() < 1e-4);
        fs::rename(moved, &file).unwrap();
        let exported = core
            .export_run(
                &id,
                None,
                vec![crate::engine::ExportFormat::Step],
                None,
                temp.path(),
            )
            .await
            .unwrap();
        assert_eq!(exported[0].path, temp.path().join("model-2.step"));
        assert_eq!(fs::read(&file).unwrap(), original_bytes);
        let edited_bytes = fs::read(&exported[0].path).unwrap();
        assert_ne!(edited_bytes, original_bytes);
        assert_eq!(sha256_hex(&edited_bytes), exported[0].sha256);
        let again = core.checks_run(&id, None, None, false).await.unwrap();
        assert!((again.parts[0].volume - 736.).abs() < 1e-4);
        let old = core.checks_run(&id, Some(&id), None, false).await.unwrap();
        assert!((old.parts[0].volume - 800.).abs() < 1e-4);
        let seed = core
            .data_dir()
            .join("projects")
            .join(&id)
            .join("versions/1/source.step");
        fs::remove_file(&seed).unwrap();
        fs::write(seed, b"tampered").unwrap();
        let error = core
            .checks_run(&id, None, None, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing or changed"));
        assert_eq!(core.versions_list(&id).await.unwrap().len(), 2);
    }
}
