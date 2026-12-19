//! Two non-saving, independent builds of proposed scripts. Both see the same project
//! inputs. The jobs own all files, including the pictures, and remove them on drop.

use super::{
    BuildRequest, CheckOptions, DesignTurn, EngineRequest, EngineResult, FinishedJob, JobFile,
    JobScope, MAX_CODE_BYTES, Modeler, ModelingError, Outputs, PNG_MAGIC, RenderedView,
};

pub(crate) struct Candidate {
    pub result: EngineResult,
    pub conflict: Option<String>,
    pub views: Vec<RenderedView>,
}

const VIEWS: [&str; 3] = ["iso", "top", "front"];

impl Modeler {
    pub(crate) async fn preview_pair(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        scripts: [&str; 2],
        base: Option<super::features::Base<'_>>,
        design: &DesignTurn,
    ) -> Result<[Candidate; 2], ModelingError> {
        if scripts
            .iter()
            .any(|code| code.len() > MAX_CODE_BYTES || code.trim().is_empty())
            || scripts[0].trim() == scripts[1].trim()
        {
            return Err(ModelingError::Invalid(
                "Give two different, complete model scripts to compare.".into(),
            ));
        }
        let lock = self.project_lock(project_id);
        let _guard = lock.lock().await;
        let parent = self.store.chat(project_id, chat_id)?.current_version;
        let (context, mut inputs) = self.script_context(project_id).await?;
        if let Some(b) = base {
            b.verify(parent)?;
            b.stage_inputs(self, project_id, &mut inputs)?;
        }
        let preserve = base.map_or(&[][..], |b| b.preserve);
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".into(),
            preserve_parts: preserve.to_vec(),
            saved_parameters: self.saved_parameters(project_id, parent)?,
            context,
            outputs: Outputs {
                views: VIEWS.map(String::from).to_vec(),
                view_size: [512, 512],
                ..Outputs::none()
            },
            checks: CheckOptions {
                require_use: true,
                min_wall: crate::profiles::wall_limit(&self.settings()?),
                interface_intent: design.interface_intent.map(str::to_owned),
                ..CheckOptions::product()
            },
            ..BuildRequest::default()
        });
        // Separate sandbox jobs with the usual cancellation and time limits. Never
        // advance the turn baseline, stage a version, run a slicer or store a plan.
        let build = async |code: &str| -> Result<Candidate, ModelingError> {
            let mut files = inputs.clone();
            files.push(("model.py", JobFile::Bytes(code.as_bytes().to_vec())));
            let job = self.jobs.run(scope, &request, files).await?;
            let mut conflict = None;
            if job.result.design_eligible() {
                super::features::require_preserved(preserve, &job.result)?;
                match self.validate_candidate(project_id, chat_id, &job.result, design) {
                    Ok(()) => {}
                    Err(ModelingError::DesignConflict(reason)) => conflict = Some(reason),
                    Err(error) => return Err(error),
                }
            }
            tokio::task::spawn_blocking(move || read_preview(job, conflict))
                .await
                .map_err(|e| ModelingError::Invalid(format!("preview import interrupted: {e}")))
        };
        // The existing job semaphore bounds concurrency, including on a single-slot engine.
        let (a, b) = tokio::try_join!(Box::pin(build(scripts[0])), Box::pin(build(scripts[1])))?;
        if self.store.chat(project_id, chat_id)?.current_version != parent {
            return Err(ModelingError::DesignConflict(
                "The model changed during comparison. Compare again on the latest version.".into(),
            ));
        }
        Ok([a, b])
    }
}

/// Pictures are optional. Read only the three fixed paths, through the same capped
/// importer as saved views. Never forward a sandbox-provided filename.
fn read_preview(job: FinishedJob, conflict: Option<String>) -> Candidate {
    let views = VIEWS
        .into_iter()
        .filter_map(|name| {
            let expected = format!("views/{name}.png");
            if job.result.artifacts.views.get(name) != Some(&expected) {
                return None;
            }
            let png = job.read_artifact(&expected, 1536 * 1024).ok()?;
            png.starts_with(PNG_MAGIC).then(|| RenderedView {
                name: name.to_owned(),
                png,
            })
        })
        .collect();
    Candidate {
        result: job.result.clone(),
        conflict,
        views,
    }
}
