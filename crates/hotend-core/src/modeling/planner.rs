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
    // Scoped to a single reviewer-selected, linked measurement. Read-only.
    pending: Option<String>,
}

impl Trial {
    // A completed build can still teach us about an individual interface
    // while a different requirement keeps the whole design from qualifying.
    fn measured(&self) -> bool {
        self.built
            && self.conflict.is_none()
            && self.result.error.is_none()
            && matches!(
                self.result.status,
                EngineStatus::Ok | EngineStatus::CheckError
            )
    }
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
    if !trial.measured() || (result.status != EngineStatus::CheckError && trial.pending.is_none()) {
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
            || (trial.pending.is_none() && d["provenance"] == "guessed")
            || trial
                .pending
                .as_ref()
                .is_some_and(|id| d["requirement"] != *id)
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

// A rigid fit can be discontinuous, so a secant slope from an extent is
// inappropriate. Bracket ONE linked style input on the same immutable model.
// A proposal is just a probe. Only the worker can establish the new outcome.
fn interface_probe(base: &Trial, trials: &[Trial], adjust: &[String]) -> Option<(String, f64)> {
    let current = &base.result;
    current.checks.iter().find_map(|check| {
        let d = &check.data;
        if check.id != "contract"
            || d["kind"] != "requirement"
            || base
                .pending
                .as_ref()
                .is_some_and(|id| d["requirement"] != *id)
            || d["met"] != false
            || d["target_sha256"].as_str().is_none_or(str::is_empty)
            || !matches!(
                d["requirement_kind"].as_str(),
                Some("interface" | "d_shaft" | "thread_pair")
            )
        {
            return None;
        }
        let linked = d["params"].as_array()?;
        adjust
            .iter()
            .filter(|key| linked.iter().any(|v| v == key.as_str()))
            .filter_map(|key| {
                let spec = current.param_specs.get(key)?;
                let (low, high) = (spec.min?, spec.max?);
                let x = *current.params.get(key)?;
                if spec.provenance != "style"
                    || !low.is_finite()
                    || !high.is_finite()
                    || low >= high
                    || !(low..=high).contains(&x)
                {
                    return None;
                }
                let mut samples = [low, high, low.midpoint(high)];
                if high - x < x - low {
                    samples.swap(0, 1);
                }
                let candidate = samples.into_iter().find(|value| {
                    !trials
                        .iter()
                        .any(|t| t.result.params.get(key) == Some(value))
                })?;
                Some((key.clone(), candidate))
            })
            // For shared links, try a fresh slider before overwriting an
            // earlier adjustment that another interface may depend on.
            .min_by_key(|(key, _)| trials[0].result.params.get(key) != current.params.get(key))
    })
}

fn next_hint(trials: &[Trial], adjust: &[String], hint: &mut BTreeMap<String, f64>) -> bool {
    let Some(base) = trials.iter().rev().find(|t| t.measured()) else {
        return false;
    };
    let Some((key, value)) =
        probe(trials, adjust).or_else(|| interface_probe(base, trials, adjust))
    else {
        return false;
    };
    // Keep earlier corrections, but undo a rejected trial before trying
    // another bound. Its attempted values still count in the search above.
    hint.retain(|k, v| base.result.params.get(k) == Some(v));
    hint.insert(key, value);
    true
}

fn evidence_conflict(trials: &[Trial], result: &EngineResult) -> Option<String> {
    let previous = &trials.iter().rev().find(|t| t.measured())?.result;
    // Use the same target and evidence checks as a review correction. A
    // partial repair becomes the next baseline, even on a check_error.
    let missing_target = previous.checks.iter().any(|row| {
        row.id == "contract"
            && row.data["kind"] == "requirement"
            && row.data["target_sha256"].as_str().is_none_or(str::is_empty)
    });
    (missing_target || crate::review_cycle::lost_evidence(previous, result, true).is_some())
        .then(|| "A previously met requirement was lost or its target changed.".into())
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
                // A rejected bound is still an attempted point. Try the other
                // side if the original geometry had a mechanical mismatch.
                let mut plan = plan;
                if !hint.is_empty() {
                    plan.params.clone_from(&hint);
                }
                trials.push(Trial {
                    result: plan,
                    built: false,
                    conflict: None,
                    pending: None,
                });
                if next_hint(&trials, &study.adjust, &mut hint) {
                    continue;
                }
                break;
            }
            study.design.match_locks(&plan, true)?;
            if study.sizes_only {
                trials.push(Trial {
                    result: plan,
                    built: false,
                    conflict: None,
                    pending: None,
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
                    interface_intent: study.design.interface_intent.map(str::to_owned),
                    ..CheckOptions::product()
                },
                ..Default::default()
            });
            let mut result = self
                .jobs
                .run(scope, &request, files.clone())
                .await?
                .result
                .clone();
            let mut conflict = None;
            if result.error.is_none()
                && matches!(result.status, EngineStatus::Ok | EngineStatus::CheckError)
            {
                if result.params != plan.params || result.param_specs != plan.param_specs {
                    return Err(ModelingError::Invalid(
                        "The build did not reproduce the planned inputs.".into(),
                    ));
                }
                conflict = evidence_conflict(&trials, &result);
            } else if result.params.is_empty() {
                // A model error may omit its inputs. Do not repeat that probe.
                result.params = plan.params;
            }
            let mut pending = None;
            if conflict.is_none() && result.design_eligible() {
                match self.validate_candidate(project_id, chat_id, &result, study.design) {
                    Ok(()) => {}
                    Err(ModelingError::DesignConflict(reason)) => {
                        if let Some(target) = study.design.review_target
                            && parent == Some(target.version)
                        {
                            let original = self.version_detail(project_id, target.version)?;
                            pending = target.pending(&original.result, &result);
                        }
                        if pending.is_none() {
                            conflict = Some(reason);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            let solved = study.design.review_target.is_some()
                && pending.is_none()
                && conflict.is_none()
                && result.design_eligible();
            trials.push(Trial {
                result,
                built: true,
                conflict,
                pending,
            });
            if solved || !next_hint(&trials, &study.adjust, &mut hint) {
                break;
            }
        }
        if self.store.chat(project_id, chat_id)?.current_version != parent {
            return Err(ModelingError::DesignConflict(
                "The current version changed. Plan again.".into(),
            ));
        }
        for trial in &mut trials {
            if trial.pending.is_some() {
                trial.conflict = Some("The selected check still fails. Measurement only.".into());
            }
        }
        Ok(trials)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    fn drives(a: bool, b: bool, guessed_b: bool) -> Trial {
        let slider = json!({"default":0.45,"min":0.1,"max":0.9,"unit":"mm",
                            "label":"Gap","provenance":"style"});
        let check = |name: &str, met: bool, guessed: bool| {
            json!({"id":"contract","severity":"error","message":"fit",
                "status":if guessed {"warn"} else if met {"pass"} else {"fail"},
                "data":{"kind":"requirement","requirement_kind":"interface","met":met,
                    "requirement":name,"target_sha256":name,"params":[name],
                    "provenance":if guessed {"guessed"} else {"measured"}}})
        };
        let result = serde_json::from_value(json!({
            "protocol":0,"op":"build","status":if a && (b || guessed_b) {"ok"} else {"check_error"},
            "params":{"gap_a":if a {0.1} else {0.45},"gap_b":if b {0.1} else {0.45}},
            "param_specs":{"gap_a":slider,"gap_b":slider},
            "checks":[check("gap_a",a,false),check("gap_b",b,guessed_b)]
        }))
        .unwrap();
        Trial {
            result,
            built: true,
            conflict: None,
            pending: None,
        }
    }

    #[test]
    fn third_trial_keeps_the_first_repair_while_addressing_the_remaining_drive() {
        let adjust = ["gap_a".into(), "gap_b".into()];
        for guessed in [false, true] {
            let mut trials = vec![drives(false, false, guessed)];
            let mut hint = BTreeMap::new();
            assert!(next_hint(&trials, &adjust, &mut hint));
            assert_eq!(hint, BTreeMap::from([("gap_a".into(), 0.1)]));
            let partial = drives(true, false, guessed);
            assert_eq!(partial.result.design_eligible(), guessed);
            assert!(evidence_conflict(&trials, &partial.result).is_none());
            trials.push(partial);
            assert!(next_hint(&trials, &adjust, &mut hint));
            let fixed = drives(true, true, guessed);
            assert_eq!(hint, fixed.result.params);
            assert!(evidence_conflict(&trials, &fixed.result).is_none());
            // Solving B while silently losing A is a regression even though
            // neither check passed when the study began.
            assert!(evidence_conflict(&trials, &drives(false, true, guessed).result).is_some());
            trials.push(fixed);
            assert!(!next_hint(&trials, &adjust, &mut hint));
        }
    }

    #[test]
    fn unlinked_or_unadjustable_failures_do_not_hide_later_candidates() {
        let mut first = drives(false, false, false);
        let mut hint = BTreeMap::new();
        assert!(next_hint(
            std::slice::from_ref(&first),
            &["gap_b".into()],
            &mut hint
        ));
        assert_eq!(hint, BTreeMap::from([("gap_b".into(), 0.1)]));
        hint.clear();
        first
            .result
            .param_specs
            .get_mut("gap_a")
            .unwrap()
            .provenance = "measured".into();
        assert!(next_hint(
            &[first],
            &["gap_a".into(), "gap_b".into()],
            &mut hint
        ));
        assert_eq!(hint, BTreeMap::from([("gap_b".into(), 0.1)]));
    }

    #[test]
    fn rejected_attempts_do_not_release_targets_or_repeat_the_same_bound() {
        let adjust = ["gap_a".into(), "gap_b".into()];
        for arithmetic in [true, false] {
            let mut trials = vec![drives(false, false, false)];
            let mut hint = BTreeMap::new();
            assert!(next_hint(&trials, &adjust, &mut hint));
            let mut rejected = drives(true, false, false);
            if arithmetic {
                rejected.built = false;
                rejected.result.checks.clear();
                rejected.result.params = hint.clone();
            } else {
                rejected.result.checks[0].data["target_sha256"] = json!("easier");
                rejected.conflict = evidence_conflict(&trials, &rejected.result);
                assert!(rejected.conflict.is_some());
            }
            trials.push(rejected);
            assert!(next_hint(&trials, &adjust, &mut hint));
            assert_eq!(hint, BTreeMap::from([("gap_a".into(), 0.9)]));
        }
    }
}
