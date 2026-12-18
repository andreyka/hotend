//! A design study owns no version. Each numerical plan and every measurement is
//! a fresh sandbox job on the same script, settings and reference files.
use super::{
    BTreeMap, BuildRequest, CheckOptions, DesignTurn, EngineLimits, EngineRequest, EngineResult,
    EngineStatus, JobFile, JobScope, MAX_CODE_BYTES, Modeler, ModelingError, Outputs,
};
use crate::engine::PlanRequest;

pub(crate) struct Study<'a> {
    pub code: &'a str,
    pub adjust: Vec<String>,
    pub goal: &'a str,
    pub sizes_only: bool,
    pub design: &'a DesignTurn,
}

pub(crate) struct Trial {
    pub result: EngineResult,
    pub built: bool,
    pub conflict: Option<String>,
}

struct Sample {
    requirement: String,
    slider: String,
    input: f64,
    output: f64,
    target: f64,
    other_inputs: BTreeMap<String, f64>,
}

// Only probe a signed coordinate, offset or extent with one linked adjustable length. A measured
// residual gives a useful first probe, then two measurements give a local slope.
// Neither estimate counts as evidence. Only a new build can confirm a candidate.
fn sample(trial: &Trial, adjust: &[String]) -> Option<Sample> {
    let result = &trial.result;
    if !trial.built || result.status != EngineStatus::CheckError {
        return None;
    }
    result.checks.iter().find_map(|check| {
        let d = &check.data;
        if check.id != "contract"
            || !matches!(
                d["requirement_kind"].as_str(),
                Some("dimension" | "position" | "offset")
            )
            || d["met"] != false
            || d["provenance"] == "guessed"
        {
            return None;
        }
        let mut linked = d["params"]
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|n| adjust.iter().any(|a| a == n));
        let slider = linked.next()?;
        if linked.next().is_some() || result.param_specs.get(slider)?.unit != "mm" {
            return None;
        }
        let mut other_inputs = result.params.clone();
        other_inputs.remove(slider);
        Some(Sample {
            other_inputs,
            requirement: d["requirement"].as_str()?.to_owned(),
            slider: slider.to_owned(),
            input: *result.params.get(slider)?,
            output: d["actual_decimal"].as_str()?.parse().ok()?,
            target: d["value_decimal"].as_str()?.parse().ok()?,
        })
    })
}

fn probe(trials: &[Trial], adjust: &[String]) -> Option<(String, f64)> {
    let current = trials.last()?;
    let s = sample(current, adjust)?;
    let spec = current.result.param_specs.get(&s.slider)?;
    let previous = trials
        .iter()
        .rev()
        .skip(1)
        .filter_map(|t| sample(t, adjust))
        .find(|old| {
            old.slider == s.slider
                && old.requirement == s.requirement
                && old.input != s.input
                && old.other_inputs == s.other_inputs
        });
    let slope = previous.map_or(1.0, |old| (s.output - old.output) / (s.input - old.input));
    if !slope.is_finite() || slope.abs() < 1e-9 {
        return None;
    }
    let (low, high) = (spec.min?, spec.max?);
    if !(low.is_finite() && high.is_finite() && low < high) {
        return None;
    }
    let mut x = (s.input + (s.target - s.output) / slope).clamp(low, high);
    if x == s.input && trials.len() == 1 {
        // The response could be reversed, e.g. an inset reduces outside width.
        x = (low + high) / 2.0;
    }
    if !x.is_finite()
        || trials
            .iter()
            .any(|t| t.result.params.get(&s.slider) == Some(&x))
    {
        return None;
    }
    Some((s.slider, x))
}

impl Modeler {
    pub(crate) async fn plan_design(
        &self,
        scope: &JobScope,
        project_id: &str,
        chat_id: &str,
        study: Study<'_>,
    ) -> Result<Vec<Trial>, ModelingError> {
        if study.code.trim().is_empty() || study.code.len() > MAX_CODE_BYTES {
            return Err(ModelingError::Invalid(
                "Provide one model or dimension specification.".into(),
            ));
        }
        let lock = self.project_lock(project_id);
        let _guard = lock.lock().await;
        let parent = self.store.chat(project_id, chat_id)?.current_version;
        let saved = self.saved_parameters(project_id, parent)?;
        let (context, mut files) = self.script_context(project_id).await?;
        let script = ("model.py", JobFile::Bytes(study.code.as_bytes().to_vec()));
        files.push(script.clone());
        let mut trials = Vec::new();
        let mut hint = BTreeMap::new();
        let wall = crate::profiles::wall_limit(&self.settings()?);
        for _ in 0..3 {
            let request = EngineRequest::Plan(PlanRequest {
                adjust: study.adjust.clone(),
                goal: study.goal.to_owned(),
                sizes_only: study.sizes_only,
                saved_parameters: saved.clone(),
                params: hint.clone(),
                limits: EngineLimits {
                    wall_seconds: 15,
                    ..Default::default()
                },
            });
            let plan = self
                .jobs
                .run(scope, &request, vec![script.clone()])
                .await?
                .result
                .clone();
            if plan.status != EngineStatus::Ok {
                trials.push(Trial {
                    result: plan,
                    built: false,
                    conflict: None,
                });
                break;
            }
            study.design.match_locks(&plan, true)?;
            if study.sizes_only {
                trials.push(Trial {
                    result: plan,
                    built: false,
                    conflict: None,
                });
                break;
            }
            let request = EngineRequest::Build(BuildRequest {
                model_path: "model.py".into(),
                params: plan.params.clone(),
                saved_parameters: saved.clone(),
                context: context.clone(),
                outputs: Outputs::none(),
                checks: CheckOptions {
                    require_use: true,
                    min_wall: wall,
                    ..CheckOptions::product()
                },
                ..Default::default()
            });
            let result = self
                .jobs
                .run(scope, &request, files.clone())
                .await?
                .result
                .clone();
            let mut conflict = None;
            if result.design_eligible() {
                if result.params != plan.params || result.param_specs != plan.param_specs {
                    return Err(ModelingError::Invalid(
                        "The build did not reproduce the planned inputs.".into(),
                    ));
                }
                match self.validate_candidate(project_id, chat_id, &result, study.design) {
                    Ok(()) => {}
                    Err(ModelingError::DesignConflict(reason)) => conflict = Some(reason),
                    Err(error) => return Err(error),
                }
            }
            trials.push(Trial {
                result,
                built: true,
                conflict,
            });
            let Some((key, value)) = probe(&trials, &study.adjust) else {
                break;
            };
            // Keep earlier corrections when another axis misses its target.
            hint.insert(key, value);
        }
        if self.store.chat(project_id, chat_id)?.current_version != parent {
            return Err(ModelingError::DesignConflict(
                "The current version changed. Plan again.".into(),
            ));
        }
        Ok(trials)
    }
}
