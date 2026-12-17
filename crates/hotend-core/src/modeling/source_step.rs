//! A native source belongs to the project's first immutable version. Every
//! script job gets a fresh copy of that source, never a sandbox-visible path
//! to the project or to the file picked by the maker.
use super::{
    BuildRequest, BuiltFor, CheckOptions, EngineContext, EngineRequest, EngineStatus, JobFile,
    JobFiles, JobScope, Modeler, ModelingError, publication, sha256_hex, turn,
};
use crate::import::read_capped;
use crate::store::{NewVersion, Project, VersionStatus};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const SOURCE: &str = "source.step";
const SIGNATURE: &str = "# Hotend STEP SHA-256 ";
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

impl Modeler {
    /// Run only a fixed import script. No model or network is needed to open
    /// the part. Only a complete, checked set of artifacts can create a project.
    pub(crate) async fn import_step(
        &self,
        project: Project,
        path: &Path,
    ) -> Result<Project, ModelingError> {
        let path = path.to_owned();
        let (source, code) = tokio::task::spawn_blocking(move || {
            let bytes = picked(&path)?;
            let code = format!("{SIGNATURE}{}\n{SEED}", sha256_hex(&bytes));
            Ok::<_, ModelingError>((Arc::new(bytes), code))
        })
        .await
        .map_err(|_| invalid("STEP file selection was interrupted."))??;
        let settings = self.settings()?;
        let calibration = self
            .data
            .root()
            .join("calibration")
            .join(format!("{}.json", settings.printer_id));
        let built_for = BuiltFor::of(&settings, &calibration);
        let (context, mut files) = self.context()?;
        files.push(("model.py", JobFile::Bytes(code.as_bytes().to_vec())));
        files.push((SOURCE, JobFile::StepSource(source.clone())));
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".into(),
            context,
            checks: CheckOptions {
                min_wall: crate::profiles::wall_limit(&settings),
                ..CheckOptions::product()
            },
            ..BuildRequest::default()
        });
        let scope = JobScope::default();
        let job = self.jobs.run(&scope, &request, files).await?;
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
        let record = turn::record(&job.result, None, None, None);
        let first = NewVersion {
            parent: None,
            origin: "import_step".into(),
            note: "Original STEP".into(),
            code_sha256: sha256_hex(code.as_bytes()),
            status,
            params: job.result.params.clone(),
        };
        let (staged, ()) = publication::stage_checked(&scope, &self.data.jobs_dir(), move |dir| {
            // Keep the host's original bytes. Never copy the job's input back.
            let path = dir.join(SOURCE);
            std::fs::write(&path, &*source).map_err(|source| ModelingError::Io { path, source })?;
            publication::stage_version(&job, dir, &code, &built_for, None, &[], &record)?;
            Ok(())
        })
        .await?;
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
        let (context, mut files) = self.context()?;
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
        let result = self.version_detail(project_id, 1)?.result;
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
        Ok(Some(format!(
            "Version 1 is the original STEP. Solid count {}, XYZ min {} and max {} mm, total volume {volume:.4} mm³.",
            result
                .parts
                .iter()
                .map(|p| u64::from(p.solids))
                .sum::<u64>(),
            xyz(min),
            xyz(max)
        )))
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
        let model = r#"from build123d import Box, Pos
PARAMS = {}
def build(p,ctx):
    return {"beam": Box(900, 10, 10), "post": Pos(600, 0, 0) * Box(258, 5, 5)}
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
        assert!((first.result.parts.iter().map(|p| p.volume).sum::<f64>() - 96450.).abs() < 1e-4);
        // The 258 mm post fits the main nozzle only when turned upright.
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
