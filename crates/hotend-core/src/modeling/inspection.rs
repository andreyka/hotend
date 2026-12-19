//! Read-only operations on an immutable model. The gateway passes the same
//! version used to interpret the tool arguments and label its evidence. A slider
//! change in another session cannot redirect an in-flight inspection.
use super::{
    BTreeMap, BuildRequest, CheckOptions, EngineLimits, EngineRequest, EngineResult, JobError,
    JobFile, JobScope, Modeler, ModelingError, Outputs, PNG_MAGIC, RenderedView,
    SWEEP_BUDGET_SECONDS, SWEEP_WALL_SECONDS, Value, Version,
};
use crate::engine::{MeasureRequest, Section, VIEW_NAMES, ViewsRequest};

impl Modeler {
    /// Runs the checks on the current version of chat `chat_id` without creating a version.
    pub async fn run_checks(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        only: Option<Vec<String>>,
        sample_ranges: bool,
    ) -> Result<EngineResult, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        self.check_version(scope, current, only, sample_ranges)
            .await
    }

    /// Recover the original automatic fit probe without reinterpreting the maker's message.
    /// Recheck it against fresh geometry instead of copying the old outcome.
    pub(super) fn saved_interface_intent(
        &self,
        project_id: &str,
        version: u32,
    ) -> Result<Option<String>, ModelingError> {
        Ok(self
            .version_detail(project_id, version)?
            .result
            .checks
            .iter()
            .find(|c| c.id == "fit_pairs" && c.data["kind"] == "functional_probe")
            .and_then(|c| c.data["behavior"].as_str())
            .filter(|s| matches!(*s, "drive" | "free_rotation"))
            .map(str::to_owned))
    }

    pub(crate) async fn check_version(
        &self,
        scope: &JobScope,
        current: Version,
        only: Option<Vec<String>>,
        sample_ranges: bool,
    ) -> Result<EngineResult, ModelingError> {
        let code = self.read_code(&current)?;
        let interface_intent = self.saved_interface_intent(&current.project_id, current.number)?;
        let min_wall = crate::profiles::wall_limit(&self.settings()?);
        let (context, mut files) = self.script_context(&current.project_id).await?;
        files.push(("model.py", JobFile::Bytes(code.into_bytes())));
        let request = EngineRequest::Build(BuildRequest {
            model_path: "model.py".to_owned(),
            params: current.params,
            preserve_parts: vec![],
            saved_parameters: BTreeMap::new(),
            context,
            outputs: Outputs::none(),
            checks: CheckOptions {
                only,
                sample_ranges,
                interface_intent,
                min_wall,
                ..CheckOptions::product()
            },
            limits: EngineLimits::default(),
            orient: None,
        });
        Ok(self.jobs.run(scope, &request, files).await?.result.clone())
    }

    /// Builds the current version at a few parameter settings, one after the other, without
    /// creating a version or storing anything (the engine's `sweep` op: the range sampler in
    /// the model process). Each setting overrides some of the version's parameters. The
    /// report is advice for the agent; nothing in it becomes a check outcome of a version.
    pub async fn sweep(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        settings: Vec<BTreeMap<String, f64>>,
    ) -> Result<EngineResult, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        self.sweep_version(scope, current, settings).await
    }

    pub(crate) async fn sweep_version(
        &self,
        scope: &JobScope,
        current: Version,
        settings: Vec<BTreeMap<String, f64>>,
    ) -> Result<EngineResult, ModelingError> {
        if settings.is_empty() || settings.len() > crate::engine::MAX_SWEEP_SETTINGS {
            return Err(ModelingError::Invalid(format!(
                "a sweep builds 1 to {} settings",
                crate::engine::MAX_SWEEP_SETTINGS
            )));
        }
        let code = self.read_code(&current)?;
        let min_wall = crate::profiles::wall_limit(&self.settings()?);
        let (context, mut files) = self.script_context(&current.project_id).await?;
        files.push(("model.py", JobFile::Bytes(code.into_bytes())));
        let mut limits = EngineLimits::default();
        limits.wall_seconds = limits.wall_seconds.max(SWEEP_WALL_SECONDS);
        let request = EngineRequest::Sweep(crate::engine::SweepRequest {
            model_path: "model.py".to_owned(),
            params: current.params,
            settings,
            context,
            min_wall,
            budget_seconds: SWEEP_BUDGET_SECONDS,
            limits,
        });
        Ok(self.jobs.run(scope, &request, files).await?.result.clone())
    }

    /// Renders views of the current version of chat `chat_id`, optionally cut open by a
    /// section plane.
    pub async fn render_views(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        views: Vec<String>,
        section: Option<Section>,
        size: [u32; 2],
    ) -> Result<Vec<RenderedView>, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        self.render_version_views(scope, project_id, current.number, views, section, size)
            .await
    }

    /// Renders views of version `number`, optionally cut open by a section plane.
    pub async fn render_version_views(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        views: Vec<String>,
        section: Option<Section>,
        size: [u32; 2],
    ) -> Result<Vec<RenderedView>, ModelingError> {
        if views.is_empty()
            || views.len() > VIEW_NAMES.len()
            || views.iter().any(|v| !VIEW_NAMES.contains(&v.as_str()))
        {
            return Err(ModelingError::Invalid(format!(
                "views must be one or more of: {}",
                VIEW_NAMES.join(", ")
            )));
        }
        let request = EngineRequest::Views(ViewsRequest {
            views: views.clone(),
            size,
            section,
            limits: EngineLimits::default(),
        });
        let files = self.geometry_files(project_id, number)?;
        let job = self.jobs.run(scope, &request, files).await?;
        tokio::task::spawn_blocking(move || {
            let mut rendered = Vec::new();
            for name in views {
                if rendered.iter().any(|r: &RenderedView| r.name == name) {
                    continue;
                }
                let expected = format!("views/{name}.png");
                if job.result.artifacts.views.get(&name) != Some(&expected) {
                    return Err(JobError::MalformedResult {
                        reason: format!("view `{name}` was not reported at {expected}"),
                    });
                }
                let png = job.read_artifact(&expected, super::MAX_PNG_BYTES)?;
                if !png.starts_with(PNG_MAGIC) {
                    return Err(JobError::MalformedResult {
                        reason: format!("{expected} is not a PNG image"),
                    });
                }
                rendered.push(RenderedView { name, png });
            }
            Ok(rendered)
        })
        .await
        .map_err(|e| ModelingError::Invalid(format!("the view import was interrupted: {e}")))?
        .map_err(ModelingError::Job)
    }

    /// Exact measurements on the current version of chat `chat_id`. Returns one result
    /// object per query.
    pub async fn measure(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        queries: Vec<Value>,
    ) -> Result<Vec<Value>, ModelingError> {
        let current = self.current_version(project_id, chat_id)?;
        self.measure_version(scope, project_id, current.number, queries)
            .await
    }

    pub(crate) async fn measure_version(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        queries: Vec<Value>,
    ) -> Result<Vec<Value>, ModelingError> {
        let request = EngineRequest::Measure(MeasureRequest {
            queries,
            limits: EngineLimits::default(),
        });
        let files = self.geometry_files(project_id, number)?;
        Ok(self
            .jobs
            .run(scope, &request, files)
            .await?
            .result
            .results
            .clone())
    }
}
