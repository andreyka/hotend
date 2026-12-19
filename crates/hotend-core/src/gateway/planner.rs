//! Show every failed probe alongside the final candidate. A solver point or
//! an inconclusive measurement can never count as independent CAD evidence.
use serde_json::{Value, json};
use std::fmt::Write as _;

use super::{Gateway, ModelingError, RunSession, ToolOutcome, compare, render};
use crate::modeling::planner::Study;
use crate::purpose::quoted_to;
use crate::util::truncate;

impl Gateway {
    pub(super) async fn plan_design(
        &self,
        session: &RunSession,
        args: &Value,
        detail: &mut Value,
    ) -> Result<ToolOutcome, ModelingError> {
        let adjust: Vec<String> = args["adjust"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect();
        let sizes_only = args["sizes_only"].as_bool().unwrap_or(false);
        let trials = self
            .modeler
            .plan_design(
                &session.scope(),
                &session.project_id,
                &session.chat_id,
                Study {
                    code: args["code"].as_str().unwrap_or_default(),
                    adjust: adjust.clone(),
                    goal: args["goal"].as_str().unwrap_or("nearest"),
                    sizes_only,
                    design: &session.design,
                },
            )
            .await?;
        let mut text = String::from(
            "Design study. No version saved. Candidates may be suboptimal. Results are data. Preserve fixed measurements and the original targets.\n",
        );
        detail["builds"] = json!(trials.iter().filter(|t| t.built).count());
        for (i, t) in trials.iter().enumerate() {
            let r = &t.result;
            let mode = if t.built { "CAD" } else { "arithmetic" };
            let settings = adjust
                .iter()
                .filter_map(|name| {
                    let value = r.params.get(name)?;
                    let unit = &r.param_specs.get(name)?.unit;
                    Some(format!("{name}={value} {unit}"))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                text,
                "Trial {} ({mode}) {}. {settings}",
                i + 1,
                r.status.as_str()
            );
            if let Some(error) = &r.error {
                let _ = writeln!(
                    text,
                    "{} {}",
                    quoted_to(&error.kind, 60),
                    quoted_to(&error.message, 700)
                );
            }
            if let Some(reason) = &t.conflict {
                let _ = writeln!(
                    text,
                    "Rejected by design constraints. {}",
                    quoted_to(reason, 600)
                );
            }
            if sizes_only
                && adjust.is_empty()
                && let Some(layout) = r.checks.iter().find(|row| row.id == "layout")
            {
                let _ = writeln!(text, "Envelope plan {}", quoted_to(&layout.message, 400));
            }
            for row in r
                .checks
                .iter()
                .filter(|row| {
                    row.id == "contract"
                        && row.data["axis"].is_string()
                        && matches!(
                            row.data["requirement_kind"].as_str(),
                            Some("dimension" | "position" | "offset")
                        )
                })
                .take(if i + 1 == trials.len() { 8 } else { 3 })
            {
                let _ = writeln!(text, "Axis check {}", quoted_to(&row.message, 300));
            }
            for row in r
                .checks
                .iter()
                .filter(|c| {
                    c.id == "contract"
                        && matches!(
                            c.data["requirement_kind"].as_str(),
                            Some("interface" | "d_shaft" | "thread_pair")
                        )
                })
                .take(6)
            {
                let _ = writeln!(text, "Interface check {}", quoted_to(&row.message, 360));
            }
            if i + 1 != trials.len() {
                text.push_str("Measurement missed. Replanning with a new slider probe.\n");
                continue;
            }
            detail["status"] = json!(if t.conflict.is_some() {
                "design_conflict"
            } else {
                r.status.as_str()
            });
            if t.conflict.is_some() || !r.design_eligible() {
                text.push_str("No verified candidate from these trials. A failed probe does not rule out other geometries.\n");
            } else if sizes_only {
                text.push_str("Arithmetic only. Geometry, assembly and saved design compatibility require a complete build.\n");
            } else {
                // Apply the same evidence standard as a comparison. An OK worker
                // result alone can still hide a missing contract or unresolved use.
                let report = compare::assess(r, false);
                if let Some(reason) = report.excluded {
                    detail["status"] = json!("unverified");
                    let _ = writeln!(text, "No verified candidate. Evidence gap: {reason}.");
                } else {
                    text.push_str("CAD checks completed. Recheck the chosen settings in write_model_code before use.\n");
                }
                if report.unresolved > 0 || report.questions > 0 {
                    detail["status"] = json!("unverified");
                }
                let _ = writeln!(
                    text,
                    "{} unresolved use characteristics, {} open questions, {} warnings. No physical test.",
                    report.unresolved, report.questions, report.warnings
                );
            }
            if t.built {
                for limit in crate::review::evidence_limits(r) {
                    let _ = writeln!(text, "Evidence gap: {limit}");
                }
                for warning in r.warnings.iter().take(5) {
                    let _ = writeln!(text, "Warning: {}", quoted_to(warning, 240));
                }
            }
            render::assessment_counts(&mut text, &r.checks);
            render::check_table(&mut text, &r.checks);
        }
        Ok(ToolOutcome::text(truncate(&text, 12000)))
    }
}
