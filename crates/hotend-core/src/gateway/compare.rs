//! Compare evidence for two concepts. This tool cannot select or store either one.
//! In particular, lower volume does not establish better function or printability.

use std::fmt::Write as _;

use base64::Engine as _;
use serde_json::{Value, json};

use super::{BASE64, ContentItem, Gateway, ModelingError, RunSession, ToolOutcome};
use crate::engine::{CheckResult, CheckStatus, EngineResult};
use crate::purpose::quoted_to;
use crate::util::truncate;

pub(super) struct Assessment<'a> {
    pub(super) excluded: Option<&'static str>,
    targets: Vec<(&'a str, &'a str)>,
    goal: Value,
    pub(super) questions: usize,
    pub(super) warnings: usize,
    pub(super) unresolved: usize,
}

fn is_requirement(row: &CheckResult) -> bool {
    row.id == "contract" && row.data["kind"] == "requirement"
}

fn is_assembly(row: &CheckResult) -> bool {
    row.id == "fit_pairs" && row.data["kind"] == "assembly"
}

/// Do not let an alternative win by changing the use or the measurements behind
/// the same contract IDs. Omit the proposed means (features, proofs and style)
/// so different constructions can still be compared under a shared brief.
fn goal(result: &EngineResult) -> Value {
    let sizes = result
        .param_specs
        .iter()
        .filter(|(_, spec)| {
            matches!(
                spec.provenance.as_str(),
                "measured" | "calibrated" | "standard" | "web"
            )
        })
        .map(|(name, spec)| {
            (
                name,
                result.params.get(name),
                &spec.provenance,
                &spec.source,
                &spec.unit,
            )
        })
        .collect::<Vec<_>>();
    let usage = result.use_brief.as_ref().map(|brief| {
        let mut goals = brief
            .characteristics
            .iter()
            .map(|c| (&c.id, &c.what))
            .collect::<Vec<_>>();
        goals.sort_unstable();
        (&brief.kind, &brief.purpose, &brief.holds, goals)
    });
    let devices = result
        .components
        .iter()
        .map(|device| (&device.id, device.size))
        .collect::<std::collections::BTreeMap<_, _>>();
    // A stationary pose or a shorter movement is not the same brief.
    let travel = result
        .checks
        .iter()
        .filter(|c| c.id == "motion")
        .map(|c| {
            (
                c.data["path"].as_str(),
                &c.data["moves"],
                &c.data["steps"],
                &c.data["mechanism"],
            )
        })
        .collect::<Vec<_>>();
    let mut laws = result
        .checks
        .iter()
        .filter(|c| c.id == "design_laws")
        .map(|c| (c.data["law"].as_str(), c.data["target_sha256"].as_str()))
        .collect::<Vec<_>>();
    laws.sort_unstable();
    // Assembly digests exclude the mate name. Bind both participants in
    // their original roles and count distinct targets on each pair.
    let mut assembly = result
        .checks
        .iter()
        .filter(|row| is_assembly(row))
        .map(|row| {
            (
                row.data["parts"][0].as_str(),
                row.data["parts"][1].as_str(),
                row.data["target_sha256"].as_str(),
            )
        })
        .collect::<Vec<_>>();
    assembly.sort_unstable();
    json!({"brief": [sizes, usage, devices, travel, laws], "assembly": assembly})
}

pub(super) fn assess(result: &EngineResult, conflict: bool) -> Assessment<'_> {
    let requirements = result.checks.iter().filter(|c| is_requirement(c));
    let mut targets: Vec<_> = requirements
        .clone()
        .filter_map(|row| {
            Some((
                row.data["target_sha256"].as_str()?,
                row.data["provenance"].as_str()?,
            ))
        })
        .collect();
    targets.sort_unstable();
    let brief = result.use_brief.as_deref();
    let unresolved = brief.map_or(0, |b| {
        b.characteristics
            .iter()
            .filter(|c| !matches!(c.state.as_str(), "checked" | "measured"))
            .count()
    });
    let excluded = if conflict {
        Some("conflicts with the saved design")
    } else if !result.design_eligible() {
        Some("build or check failed")
    } else if result.parts.is_empty()
        || result
            .parts
            .iter()
            .any(|p| p.solids != 1 || !p.is_valid || !p.is_manifold || p.volume <= 0.0)
    {
        Some("invalid or missing solid")
    } else if brief.is_none_or(|b| {
        b.characteristics.is_empty()
            || b.characteristics.iter().any(|c| c.state == "not_met")
            || b.needs.iter().any(|c| c.state == "not_met")
    }) {
        Some("missing or unmet USE")
    } else if targets.is_empty() || targets.len() != requirements.clone().count() {
        Some("missing measurable contract")
    } else if requirements
        .clone()
        .any(|c| c.data["met"] != true || c.status == CheckStatus::Skipped)
    {
        Some("unmet or unmeasured contract")
    } else if result.checks.iter().any(|row| {
        is_assembly(row)
            && (row.status != CheckStatus::Pass
                || row.data["target_sha256"].as_str().is_none_or(str::is_empty))
    }) {
        Some("unmet or unmeasured assembly target")
    } else {
        None
    };
    Assessment {
        excluded,
        targets,
        unresolved,
        goal: goal(result),
        questions: result.questions.as_ref().map_or(0, Vec::len),
        warnings: result.warnings.len()
            + result
                .checks
                .iter()
                .filter(|c| !c.is_print_check() && c.status == CheckStatus::Warn)
                .count(),
    }
}

fn preference(a: &Assessment<'_>, b: &Assessment<'_>) -> &'static str {
    if !a.targets.is_empty() && !b.targets.is_empty() && a.targets != b.targets {
        return "No ranking. Contract targets or their sources differ. Use the same requirements.";
    }
    if a.goal["assembly"] != b.goal["assembly"] {
        return "No ranking. Assembly targets or mating parts differ. Compare the same assembly.";
    }
    if a.goal != b.goal && a.excluded.is_none() && b.excluded.is_none() {
        return "No ranking. The use, dimension rules, travel tests or confirmed inputs differ. Compare the same brief.";
    }
    match (a.excluded, b.excluded) {
        (Some(_), Some(_)) => "Neither candidate qualifies. Fix the reported problems first.",
        (Some(_), None) => "Only B cleared the CAD checks.",
        (None, Some(_)) => "Only A cleared the CAD checks.",
        (None, None) => {
            let risks = |v: &Assessment<'_>| (v.questions, v.unresolved, v.warnings);
            match risks(a).cmp(&risks(b)) {
                std::cmp::Ordering::Less => "A has fewer open issues.",
                std::cmp::Ordering::Greater => "B has fewer open issues.",
                std::cmp::Ordering::Equal => "Tied on CAD checks and open design issues.",
            }
        }
    }
}

fn report(
    label: &str,
    result: &EngineResult,
    score: &Assessment<'_>,
    conflict: Option<&str>,
) -> String {
    let mut text = format!(
        "Candidate {label} — {}. Build {}, {} requirements, {} questions, {} unresolved USE characteristics, {} warnings.\n",
        score.excluded.unwrap_or("eligible for visual review"),
        result.status.as_str(),
        score.targets.len(),
        score.questions,
        score.unresolved,
        score.warnings
    );
    super::render::assessment_counts(&mut text, &result.checks);
    if let Some(reason) = conflict {
        let _ = writeln!(text, "Constraint conflict: {}", quoted_to(reason, 450));
    }
    if let Some(error) = &result.error {
        let _ = writeln!(
            text,
            "{}: {}",
            quoted_to(&error.kind, 64),
            quoted_to(&error.message, 350)
        );
    }
    let mut issues: Vec<_> = result
        .checks
        .iter()
        .filter(|row| {
            matches!(row.status, CheckStatus::Fail | CheckStatus::Warn)
                || (is_requirement(row) && row.data["met"] != true)
        })
        .collect();
    issues.sort_by_key(|c| {
        (
            c.is_print_check(),
            c.status != CheckStatus::Fail,
            !is_requirement(c),
        )
    });
    for issue in issues.into_iter().take(5) {
        let _ = writeln!(text, "- {}: {}", issue.id, quoted_to(&issue.message, 220));
    }
    if let Some(brief) = &result.use_brief {
        for c in brief
            .characteristics
            .iter()
            .filter(|c| !matches!(c.state.as_str(), "checked" | "measured"))
            .take(3)
        {
            let _ = writeln!(text, "- USE {}: {}", quoted_to(&c.what, 110), c.state);
        }
    }
    for warning in result.warnings.iter().take(2) {
        let _ = writeln!(text, "- warning: {}", quoted_to(warning, 180));
    }
    for line in crate::review::evidence_limits(result) {
        let _ = writeln!(text, "- Evidence gap: {line}");
    }
    for row in result
        .checks
        .iter()
        .filter(|c| c.id == "motion" && c.status == CheckStatus::Pass)
    {
        let scope = if row.data["continuous"] == true {
            "Continuous translation"
        } else {
            "Sampled travel"
        };
        let _ = writeln!(text, "- {scope}: {}", quoted_to(&row.message, 240));
    }
    for part in result.parts.iter().take(6) {
        let size = |i: usize| part.bbox.max[i] - part.bbox.min[i];
        let _ = writeln!(
            text,
            "- {}: {:.3} x {:.3} x {:.3} mm, {:.3} cm3 of solid",
            part.name,
            size(0),
            size(1),
            size(2),
            part.volume / 1000.0
        );
    }
    if result.parts.len() > 6 {
        let _ = writeln!(text, "- {} additional parts", result.parts.len() - 6);
    }
    truncate(&text, 3500)
}

// Views are framed independently. Compare the physical envelopes and the
// sum of solid volumes, without inferring material, support cost or style.
fn form_change(a: &EngineResult, b: &EngineResult) -> String {
    let measures = |result: &EngineResult| {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut volume = 0.0;
        for part in &result.parts {
            volume += part.volume;
            for i in 0..3 {
                lo[i] = lo[i].min(part.bbox.min[i]);
                hi[i] = hi[i].max(part.bbox.max[i]);
            }
        }
        [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2], volume / 1000.0]
    };
    let (a, b) = (measures(a), measures(b));
    if a.iter().chain(&b).any(|v| !v.is_finite() || *v <= 0.0) {
        return String::new();
    }
    format!(
        "B minus A in the modelled pose: X {:+.3}, Y {:+.3}, Z {:+.3} mm overall. Sum of solid volumes {:+.3} cm3. Views may have different scales.\n",
        b[0] - a[0],
        b[1] - a[1],
        b[2] - a[2],
        b[3] - a[3]
    )
}

impl Gateway {
    pub(super) async fn compare_designs(
        &self,
        session: &RunSession,
        args: &Value,
        detail: &mut Value,
    ) -> Result<ToolOutcome, ModelingError> {
        use crate::modeling::features::Base;
        let scope = session.scope();
        let p = session.project_id.as_str();
        let chat = session.chat_id.as_str();
        let candidates = &args["candidates"];
        let invalid = || {
            ModelingError::Invalid(
                "Give two complete scripts, or a version and two sets of edits with replacements."
                    .into(),
            )
        };
        let pair = if let Some(number) = args["version"].as_u64() {
            let preserve: Vec<String> = args["preserve_parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect();
            let base = Base {
                number: number as u32,
                preserve: &preserve,
                targeted: true,
            };
            let edits = |i: usize| {
                if candidates[i].get("code").is_some() {
                    return Err(invalid());
                }
                serde_json::from_value(candidates[i]["edits"].clone()).map_err(|_| invalid())
            };
            self.modeler
                .preview_feature_pair(
                    &scope,
                    p,
                    chat,
                    base,
                    [edits(0)?, edits(1)?],
                    &session.design,
                )
                .await?
        } else {
            if args.get("preserve_parts").is_some()
                || (0..2).any(|i| candidates[i].get("edits").is_some())
            {
                return Err(invalid());
            }
            let code = |i: usize| candidates[i]["code"].as_str().ok_or_else(invalid);
            self.modeler
                .preview_pair(&scope, p, chat, [code(0)?, code(1)?], None, &session.design)
                .await?
        };
        let scores = pair
            .each_ref()
            .map(|c| assess(&c.result, c.conflict.is_some()));
        let decision = preference(&scores[0], &scores[1]);
        let change = form_change(&pair[0].result, &pair[1].result);
        detail["candidates"] = json!(pair.each_ref().map(|c| c.result.status.as_str()));
        detail["excluded"] = json!(scores.each_ref().map(|s| s.excluded));
        detail["preference"] = json!(decision);
        let mut out = ToolOutcome::text(format!(
            "Comparison only. No version saved. {decision}\n{change}Compare questions first, then unresolved USE characteristics, then warnings. Verify both against the maker's brief. Cite a visible tradeoff for each design. Inspect openings, proportions, silhouette and seams against the brief before saving the choice with write_model_code or edit_features. No slice or physical fit test."
        ));
        for ((label, candidate), score) in ["A", "B"].into_iter().zip(&pair).zip(&scores) {
            let mut text = report(
                label,
                &candidate.result,
                score,
                candidate.conflict.as_deref(),
            );
            if candidate.views.len() != 3 {
                text.push_str("Some views unavailable. Do not infer unseen details.");
            }
            out.content.push(ContentItem::Text { text });
            for view in &candidate.views {
                out.content.push(ContentItem::Text {
                    text: format!("Candidate {label}, {}:", view.name),
                });
                out.content.push(ContentItem::Image {
                    path: format!("views/{label}-{}.png", view.name),
                    media_type: "image/png".into(),
                    data_b64: BASE64.encode(&view.png),
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn plate() -> EngineResult {
        let mut result: EngineResult = serde_json::from_str(include_str!(
            "../../tests/fixtures/engine_result_example.json"
        ))
        .unwrap();
        result.parts[0].solids = 1;
        result.checks[0].id = "contract".into();
        result.checks[0].data =
            json!({"kind":"requirement","met":true,"target_sha256":"test","provenance":"measured"});
        result
    }

    #[test]
    fn compare_keeps_assembly_targets_and_part_roles_but_excludes_inferred_intent() {
        let mut first = plate();
        for other in ["plate", "knob"] {
            let mut mate = first.checks[0].clone();
            mate.id = "fit_pairs".into();
            mate.data = json!({"kind":"assembly","parts":["pin",other],"target_sha256":"same"});
            first.checks.push(mate);
        }
        let verdict = |b: &EngineResult| preference(&assess(&first, false), &assess(b, false));
        let mut next = first.clone();
        next.checks.swap(1, 2);
        next.checks[1].data["actual_gap_mm"] = json!(0.3);
        assert!(verdict(&next).starts_with("Tied"));
        let mut hint = next.checks[1].clone();
        hint.data = json!({"kind":"functional_probe","behavior":"drive","met":false});
        next.checks.push(hint);
        assert_eq!(goal(&first), goal(&next));
        next.checks.pop();
        next.checks[1].data["target_sha256"] = Value::Null;
        assert!(assess(&next, false).excluded.is_some());
        assert!(verdict(&next).starts_with("No ranking"));
        next.checks[1].data["target_sha256"] = json!("weaker");
        assert!(verdict(&next).starts_with("No ranking"));
        next.checks[1].data["target_sha256"] = json!("same");
        next.checks[1].data["parts"] = json!(["knob", "pin"]);
        assert!(verdict(&next).starts_with("No ranking"));
        next.checks.pop();
        assert!(verdict(&next).starts_with("No ranking"));
    }

    #[test]
    fn compare_only_equivalent_goals_and_count_unresolved_evidence() {
        let first = plate();
        let mut second = plate();
        let verdict = |b: &EngineResult| preference(&assess(&first, false), &assess(b, false));
        assert!(verdict(&second).starts_with("Tied"));
        let mut law = second.checks[0].clone();
        law.id = "design_laws".into();
        law.data = json!({"law":"room", "target_sha256":"a", "current_met":true});
        second.checks.push(law);
        assert!(verdict(&second).starts_with("No ranking"));
        let mut changed = second.clone();
        changed.checks.last_mut().unwrap().data["target_sha256"] = json!("b");
        assert_ne!(goal(&second), goal(&changed));
        second.checks.pop();
        let mut slide = second.checks[0].clone();
        slide.id = "motion".into();
        slide.data =
            json!({"path":"out", "steps":10, "moves":[{"part":"holder","translate":[25,0,0]}]});
        second.checks.push(slide);
        assert!(verdict(&second).starts_with("No ranking"));
        let mut with_gap = second.clone();
        with_gap.checks.last_mut().unwrap().data["mechanism"] =
            json!({"interfaces":[{"parts":["holder","case"],"min_mm":0.3}]});
        assert_ne!(goal(&second), goal(&with_gap));
        second.checks.pop();
        second.warnings.push("check edge".into());
        assert!(verdict(&second).starts_with("A has fewer"));
        second.use_brief.as_mut().unwrap().purpose = Some("an easier goal".into());
        assert!(verdict(&second).starts_with("No ranking"));
        second = plate();
        second.components[0].size[0] += 1.0;
        assert!(verdict(&second).starts_with("No ranking"));
        second = plate();
        second.checks[0].data["met"] = Value::Null;
        assert!(verdict(&second).starts_with("Only A"));
        second.checks[0].data["met"] = json!(false);
        assert!(verdict(&second).starts_with("Only A"));
        second.checks.clear();
        assert!(verdict(&second).starts_with("Only A"));
    }
}
