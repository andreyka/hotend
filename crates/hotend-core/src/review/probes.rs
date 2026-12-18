//! Successful contract rows normally collapse to counts. Show the geometry
//! actually tested, especially when a local check could be mistaken for an
//! assembled fit. Never forward notes, diagnostics, or arbitrary field names.
use serde_json::Value;

use super::{CheckResult, EngineResult, bounded_lines, evidence::compact, quoted, xyz};
use crate::{engine::CheckStatus, util::is_model_name};

fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| *n > 0.0)
}

fn size(v: &Value) -> Option<String> {
    let [x, y, z] = v.as_array()?.as_slice() else {
        return None;
    };
    Some(format!(
        "{} x {} x {}",
        positive(x)?,
        positive(y)?,
        positive(z)?
    ))
}

// Position rows carry exact decimal strings next to four-place display numbers.
// A small positive tolerance may have rounded to zero. Parse numbers only and
// keep the compact representation for older rows without exact fields.
pub(super) fn coordinate(row: &Value, field: &str) -> Option<f64> {
    let rounded = row[field].as_f64()?;
    let Some(raw) = row.get(format!("{field}_decimal")) else {
        return Some(rounded);
    };
    let exact = raw.as_str()?.parse::<f64>().ok()?;
    (exact.is_finite() && (exact - rounded).abs() <= 0.00005 + f64::EPSILON * rounded.abs())
        .then_some(exact)
}

fn probe(row: &CheckResult) -> Option<String> {
    let d = &row.data;
    if row.id != "contract"
        || d["kind"] != "requirement"
        || d["met"] != true
        || d["not_checkable"] == true
        || d["could_not_run"] == true
        || !matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
    {
        return None;
    }
    // The named host must agree with the contract's complete part list.
    let [part] = d["parts"].as_array()?.as_slice() else {
        return None;
    };
    if part.as_str()? != row.part.as_deref()? {
        return None;
    }
    let id = d["requirement"].as_str().filter(|s| is_model_name(s))?;
    let description = match d["requirement_kind"].as_str()? {
        "position" => {
            let axis @ ("x" | "y" | "z") = d["axis"].as_str()? else {
                return None;
            };
            let bound @ ("min" | "max") = d["bound"].as_str()? else {
                return None;
            };
            format!(
                "{axis} {bound} measured {} mm, target {} +/- {} mm",
                compact(coordinate(d, "actual")?),
                compact(coordinate(d, "value")?),
                compact(coordinate(d, "tolerance").filter(|t| *t > 0.0)?)
            )
        }
        "cavity_min" => format!(
            "box {} fits somewhere within bounds. Position and entry untested",
            size(&d["size"])?,
        ),
        "keepout_box" if d["intrusion_mm3"].as_f64()? == 0.0 => format!(
            "clear box {} centered at {}",
            size(&d["size"])?,
            xyz(&d["center"])?,
        ),
        "cylinder_min" if d["axis"] == "+z" => format!(
            "cylinder diameter {}, depth {}, floor center {}, entry from +Z",
            positive(&d["diameter"])?,
            positive(&d["depth"])?,
            xyz(&d["center"])?,
        ),
        "through_bore" if d["through"] == true && d["wall_complete"] == true => {
            let axis @ ("x" | "y" | "z") = d["axis"].as_str()? else {
                return None;
            };
            // The engine substitutes the requested axial coordinate into the
            // measured center. This is the checked run, not the whole bore.
            format!(
                "{axis} through bore measured diameter {}, wall >= {} over run {} centered at {}",
                positive(&d["measured_diameter"])?,
                positive(&d["min_wall"])?,
                positive(&d["length"])?,
                xyz(&d["measured_center"])?,
            )
        }
        _ => return None,
    };
    Some(format!(
        "  {} ({:?}): {description}.\n",
        quoted(id),
        row.status
    ))
}

pub(super) fn text(result: &EngineResult) -> String {
    let mut rows = String::new();
    for part in &result.parts {
        let b = &part.bbox;
        if !part.is_valid || !is_model_name(&part.name) || (0..3).any(|i| b.min[i] >= b.max[i]) {
            continue;
        }
        let mut probes = result
            .checks
            .iter()
            .filter(|r| r.part.as_ref() == Some(&part.name))
            .filter_map(probe)
            .peekable();
        if probes.peek().is_none() {
            continue;
        }
        let point = |p: [f64; 3]| p.map(compact).join(", ");
        rows.push_str(&format!(
            "- {} bounds ({}) to ({})\n",
            quoted(&part.name),
            point(b.min),
            point(b.max)
        ));
        rows.extend(probes);
    }
    if rows.is_empty() {
        return rows;
    }
    format!(
        "Local CAD probes (XYZ mm, named part only). Compare the tested sizes and positions with the request. Probe sizes are nominal. Bounds alone cannot establish access.\n{}",
        bounded_lines(rows, 1_200)
    )
}

/// Preserve the world location of parts even if the script omitted a probe.
/// Bounding-box centres describe placement, not centres of mass or hole axes.
pub(super) fn placements(result: &EngineResult) -> String {
    if result.parts.len() < 2 {
        return String::new();
    }
    let mut rows = String::new();
    for part in &result.parts {
        let b = &part.bbox;
        if !part.is_valid || !is_model_name(&part.name) || (0..3).any(|i| b.min[i] >= b.max[i]) {
            continue;
        }
        let midpoint: [f64; 3] = std::array::from_fn(|i| b.min[i] / 2. + b.max[i] / 2.);
        rows.push_str(&format!(
            "- {} box centre ({}), min ({}), max ({}).\n",
            quoted(&part.name),
            midpoint.map(compact).join(", "),
            b.min.map(compact).join(", "),
            b.max.map(compact).join(", ")
        ));
    }
    if rows.is_empty() {
        return rows;
    }
    format!(
        "Installed part bounds (XYZ mm). Box centres are not feature axes.\n{}",
        bounded_lines(rows, 860)
    )
}
