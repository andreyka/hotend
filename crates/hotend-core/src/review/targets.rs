//! Cross-check planned datums on the independently reloaded export. No script
//! labels, stdout, claimed actuals or near-equal unrelated numbers are evidence.
use serde_json::Value;

use super::{
    CheckResult, EngineResult, bounded_lines, evidence::compact, probes::coordinate, quoted,
};
use crate::util::is_model_name;

fn observe(data: &Value, parts: &[Value]) -> Option<(String, f64, f64)> {
    let axis @ ("x" | "y" | "z") = data["axis"].as_str()? else {
        return None;
    };
    let index = "xyz".find(axis)?;
    let part = |name: &Value| {
        let mut matches = parts.iter().filter(|p| p["name"] == *name);
        let p = matches.next()?;
        let size = p["size"].get(index)?.as_f64()?;
        (matches.next().is_none() && p["solids"] == 1 && size > 0.0).then_some((p, size))
    };
    let datum = |name: &Value, bound: &Value| {
        let (p, size) = part(name)?;
        let min = p["min"].get(index)?.as_f64()?;
        let max = p["max"].get(index)?.as_f64()?;
        // The three independent STEP fields are rounded to 0.001 mm.
        if min >= max || (max - min - size).abs() > 0.001_501 {
            return None;
        }
        let bound = bound.as_str()?;
        let v = match bound {
            "min" => min,
            "max" => max,
            "center" => min.midpoint(max),
            _ => return None,
        };
        Some((
            format!(
                "{}.{}",
                quoted(name.as_str().filter(|s| is_model_name(s))?),
                bound
            ),
            v,
        ))
    };
    match (
        data["requirement_kind"].as_str()?,
        data["parts"].as_array()?.as_slice(),
    ) {
        ("position", [p]) if matches!(data["bound"].as_str(), Some("min" | "max")) => {
            let (label, v) = datum(p, &data["bound"])?;
            Some((format!("{axis} {label}"), v, 0.000_501))
        }
        ("offset", [a, b]) if a != b => {
            let [start, end] = data["bounds"].as_array()?.as_slice() else {
                return None;
            };
            let (from, v1) = datum(a, start)?;
            let (to, v2) = datum(b, end)?;
            Some((format!("{axis} {to} - {from}"), v2 - v1, 0.001_002))
        }
        ("dimension", [p]) => {
            let name = p.as_str().filter(|s| is_model_name(s))?;
            Some((
                format!("{axis} span {}", quoted(name)),
                part(p)?.1,
                0.000_501,
            ))
        }
        _ => None,
    }
}

pub(super) fn text(result: &EngineResult, files: Option<&CheckResult>) -> String {
    let parts = files
        .filter(|row| row.step_verified())
        .and_then(|row| row.data["step"].as_array());
    let mut rows = Vec::new();
    for check in &result.checks {
        let d = &check.data;
        if check.id != "contract"
            || d["kind"] != "requirement"
            || !matches!(
                d["requirement_kind"].as_str(),
                Some("position" | "offset" | "dimension")
            )
        {
            continue;
        }
        let Some(id) = d["requirement"].as_str().filter(|s| is_model_name(s)) else {
            continue;
        };
        let id = quoted(id);
        let reading = parts.and_then(|p| observe(d, p));
        let (Some((label, value, rounding)), Some(target), Some(tolerance)) = (
            reading,
            coordinate(d, "value"),
            coordinate(d, "tolerance").filter(|t| *t > 0.0),
        ) else {
            rows.push((
                1,
                format!("- {id} lacks an independent STEP axis comparison.\n"),
            ));
            continue;
        };
        let error = (value - target).abs();
        let (priority, status) = if error > tolerance + rounding {
            (0, "outside")
        } else if error + rounding > tolerance {
            (1, "rounding inconclusive")
        } else {
            (2, "within")
        };
        let assumption = if d["provenance"] == "guessed" {
            " (estimate)"
        } else {
            ""
        };
        rows.push((
            priority,
            format!(
                "- {id}{assumption} {label}: STEP {}, target {target} +/- {tolerance}, {status}.\n",
                compact(value)
            ),
        ));
    }
    if rows.is_empty() {
        return String::new();
    }
    rows.sort_by_key(|r| r.0);
    let heading = "Envelope targets in mm. Compare with maker intent. Bounds cannot establish local contact.\n";
    let rows = rows.into_iter().map(|(_, s)| s).collect();
    format!("{heading}{}", bounded_lines(rows, 1050))
}
