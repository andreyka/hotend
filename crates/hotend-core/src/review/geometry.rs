//! Compare independently read bore centres in the saved coordinate system.
//! These are observations for the reviewer. Nothing here establishes a mate,
//! a design datum, symmetry intent or a required tolerance.
use super::{
    CheckResult, EngineResult, FILE_PARTS, bounded_lines, evidence::compact, quoted,
    sections::bore_span,
};
use crate::util::is_model_name;
use serde_json::Value;

type Point = [f64; 2];

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn pair(point: Point) -> String {
    // Subtracting rounded positions can leave a tiny floating point residual.
    let [x, y] = point.map(|v| compact(if v.abs() < 0.000_000_5 { 0.0 } else { v }));
    format!("({x}, {y})")
}

struct Bore {
    at: Point,
    diameter: f64,
}

struct Layout<'a> {
    name: &'a str,
    mid: Point,
    holes: Vec<Bore>,
}

/// STEP centres are rounded to 0.001 mm. Retain only axes reported as
/// Cartesian and complete inventories. A truncated row can hide a partner.
fn layout<'a>(result: &EngineResult, part: &'a Value, [i, j, k]: [usize; 3]) -> Option<Layout<'a>> {
    let name = part["name"].as_str().filter(|s| is_model_name(s))?;
    let saved = result.parts.iter().find(|p| p.name == name && p.is_valid)?;
    let bounds = &saved.bbox;
    let inventory = part["holes"].as_array()?;
    if inventory.len() > 64
        || part
            .get("more_holes")
            .is_some_and(|n| n.as_u64() != Some(0))
        || bounds.min.iter().chain(&bounds.max).any(|v| !v.is_finite())
    {
        return None;
    }
    let mid = [i, j].map(|d| bounds.min[d].midpoint(bounds.max[d]));
    let mut holes = Vec::new();
    for hole in inventory {
        let span = bore_span(hole, bounds)?;
        if span.through && span.axis[i] == 0. && span.axis[j] == 0. && span.axis[k].abs() == 1. {
            holes.push(Bore {
                at: [span.center[i], span.center[j]],
                diameter: span.diameter,
            });
        }
    }
    holes.sort_by(|a, b| a.diameter.total_cmp(&b.diameter));
    (!holes.is_empty()).then_some(Layout { name, mid, holes })
}

/// The range midpoint depends only on the extremes. Distances stay in the plane.
fn pattern(layout: &Layout<'_>, plane: &str, holes: &[Bore]) -> String {
    let mut lo = holes[0].at;
    let mut hi = lo;
    let mut nearest = f64::INFINITY;
    let mut farthest = 0f64;
    for (index, h) in holes.iter().enumerate() {
        for d in 0..2 {
            lo[d] = lo[d].min(h.at[d]);
            hi[d] = hi[d].max(h.at[d]);
        }
        let gap = holes
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .map(|(_, other)| distance(h.at, other.at))
            .fold(f64::INFINITY, f64::min);
        nearest = nearest.min(gap);
        farthest = farthest.max(gap);
    }
    let span = [0, 1].map(|d| hi[d] - lo[d]);
    let offset = [0, 1].map(|d| lo[d].midpoint(hi[d]) - layout.mid[d]);
    let mut spacing = super::mm(nearest);
    if spacing != super::mm(farthest) {
        spacing.push_str(&format!(" to {}", super::mm(farthest)));
    }
    format!(
        "- {} {plane}, {} of diameter {}. Centre spans {}, range midpoint minus box centre {}, nearest spacing {spacing}.\n",
        quoted(layout.name),
        holes.len(),
        compact(holes[0].diameter),
        pair(span),
        pair(offset)
    )
}

/// Count only one-to-one overlaps between the projected circular openings.
/// A larger opening over two smaller ones supplies no clear correspondence.
fn registration(a: &Layout<'_>, b: &Layout<'_>, plane: &str) -> Option<String> {
    if a.name == b.name {
        return None;
    }
    let mut used = vec![false; b.holes.len()];
    let mut pairs = 0;
    let mut worst = None;
    // Allow for two rounded centres and diameters near tangency.
    const ROUNDING: f64 = 0.002;
    let mut largest = ROUNDING;
    let mut unpaired = None;
    for h in &a.holes {
        let mut matched = false;
        for (i, other) in b.holes.iter().enumerate() {
            let gap = distance(h.at, other.at);
            let radii = h.diameter.midpoint(other.diameter);
            if (gap - radii).abs() <= ROUNDING {
                return None;
            }
            if gap > radii {
                continue;
            }
            if matched || used[i] {
                return None;
            }
            matched = true;
            used[i] = true;
            pairs += 1;
            if gap > largest {
                largest = gap;
                worst = Some((h.at, other.at));
            }
        }
        if !matched {
            unpaired = Some((a.name, h.at));
        }
    }
    let detail = if let Some((from, to)) = worst {
        let shift = [0, 1].map(|d| to[d] - from[d]);
        format!(
            "Largest centre shift {} at {}, distance {}.",
            pair(shift),
            pair(from),
            super::mm(largest)
        )
    } else if pairs >= 2 && a.holes.len() + b.holes.len() == 2 * pairs + 1 {
        // One additional opening can be easy to miss in a long regular array.
        let (name, at) = unpaired.or_else(|| {
            used.iter()
                .position(|v| !v)
                .map(|i| (b.name, b.holes[i].at))
        })?;
        format!(
            "No projected counterpart for {} at {}.",
            quoted(name),
            pair(at)
        )
    } else {
        return None;
    };
    let noun = if pairs == 1 { "pair" } else { "pairs" };
    Some(format!(
        "- {} to {} {plane}, {pairs} overlapping {noun} ({} vs {} holes). {detail}\n",
        quoted(a.name),
        quoted(b.name),
        a.holes.len(),
        b.holes.len()
    ))
}

pub(super) fn text(result: &EngineResult, files: Option<&CheckResult>) -> String {
    let Some(parts) = files
        .filter(|row| row.step_verified())
        .and_then(|row| row.data["step"].as_array())
    else {
        return String::new();
    };
    let mut rows = String::new();
    let mut patterns = String::new();
    for (plane, axes) in [("XY", [0, 1, 2]), ("XZ", [0, 2, 1]), ("YZ", [1, 2, 0])] {
        let layouts: Vec<_> = parts
            .iter()
            .take(FILE_PARTS)
            .filter_map(|part| layout(result, part, axes))
            .collect();
        for (i, a) in layouts.iter().enumerate() {
            for b in &layouts[i + 1..] {
                if let Some(line) = registration(a, b, plane) {
                    rows.push_str(&line);
                }
            }
            for holes in a.holes.chunk_by(|h, other| h.diameter == other.diameter) {
                if holes.len() >= 2 {
                    patterns.push_str(&pattern(a, plane, holes));
                }
            }
        }
    }
    rows.push_str(&patterns);
    if rows.is_empty() {
        return rows;
    }
    let heading = "STEP through bores projected onto the named plane in the saved pose (mm). Compare with requested datums only. Projected overlap alone cannot establish intended alignment or fit.\n";
    format!("{heading}{}", bounded_lines(rows, 1599 - heading.len()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    fn bore(x: f64, y: f64, z: f64) -> Value {
        json!({"center":[x, y, z],"axis":[0, 1, 0],"through":true,
               "diameter":3.0,"length":3.0,"note":"PRIVATE"})
    }

    fn fixture() -> (EngineResult, CheckResult) {
        let solid = |name: &str, y: f64| {
            json!({
                "name":name,"bbox":{"min":[0,y,-10],"max":[30,y+3.,10]},
                "volume":1500,"area":1000,"solids":1,"faces":8,
                "is_valid":true,"is_manifold":true,"color":"#888888"
            })
        };
        let result = serde_json::from_value(json!({
            "protocol":0,"op":"build","status":"ok","error":null,
            "parts":[solid("base",2.),solid("cover",5.)]
        }))
        .unwrap();
        let files = serde_json::from_value(json!({
            "id":"exported_files","status":"pass","severity":"error","message":"PRIVATE",
            "data":{"step":[
                {"name":"base","holes":[bore(5.,3.5,1.),bore(25.,3.5,1.)]},
                {"name":"cover","holes":[bore(25.3,6.5,0.6),bore(5.,6.5,1.)]}
            ]}
        }))
        .unwrap();
        (result, files)
    }

    #[test]
    fn reports_projected_offsets_in_matching_order_and_spacing() {
        let (result, mut files) = fixture();
        files.data["step"][1]["holes"][0]["axis"] = json!([0, -1, 0]);
        let observed = text(&result, Some(&files));
        assert!(observed.contains("XZ, 2 overlapping pairs"));
        assert!(observed.contains("shift (0.3, -0.4) at (25, 1), distance 0.5"));
        assert!(observed.contains(
            "spans (20, 0), range midpoint minus box centre (0, 1), nearest spacing 20."
        ));
        assert!(!observed.contains("PRIVATE"));
        let review = crate::review::input_text(&result, &[], &[], &[], Some(&files));
        assert!(review.contains(&observed));
    }

    #[test]
    fn omits_noise_ambiguous_pairs_and_different_diameters_from_patterns() {
        let (result, mut files) = fixture();
        let parts = &mut files.data["step"];
        parts[1]["holes"][0] = bore(25.001, 6.5, 1.);
        parts[1]["holes"][1]["diameter"] = json!(3.5);
        assert!(!text(&result, Some(&files)).contains("cover"));
        files.data["step"][1]["holes"] = json!([bore(15., 6.5, 1.)]);
        files.data["step"][1]["holes"][0]["diameter"] = json!(20.);
        assert!(!text(&result, Some(&files)).contains("cover"));
    }

    #[test]
    fn ignores_incomplete_unknown_oblique_or_unverified_evidence() {
        let (result, mut files) = fixture();
        assert!(text(&result, None).is_empty());
        files.status = crate::engine::CheckStatus::Fail;
        assert!(text(&result, Some(&files)).is_empty());
        files.status = crate::engine::CheckStatus::Pass;
        files.data["step"][0]["more_holes"] = json!(1);
        for (field, value) in [
            ("through", json!(false)),
            ("axis", json!([0, 0.8, 0.6])),
            ("center", json!([0, 1])),
            ("diameter", json!(-4)),
        ] {
            let mut row = files.clone();
            row.data["step"][1]["holes"][0][field] = value;
            assert!(text(&result, Some(&row)).is_empty());
        }
        files.data["step"][1]["name"] = json!("unsaved");
        assert!(text(&result, Some(&files)).is_empty());
    }

    #[test]
    fn identifies_one_unpaired_projection_without_inventing_a_missing_feature() {
        let (result, mut files) = fixture();
        files.data["step"][1]["holes"] =
            json!([bore(5., 6.5, 1.), bore(25., 6.5, 1.), bore(15., 6.5, 1.)]);
        let observed = text(&result, Some(&files));
        assert!(observed.contains("No projected counterpart for \"cover\" at (15, 1)."));
        assert!(!observed.contains("missing"));
    }

    #[test]
    fn large_arrays_keep_complete_rows_within_budget() {
        let (mut result, mut files) = fixture();
        let mut parts = vec![];
        for index in 0..20 {
            let mut part = result.parts[0].clone();
            part.name = format!("mount_{index}");
            parts.push(json!({"name":part.name, "holes":[bore(4.,3.5,0.),bore(12.,3.5,0.),bore(24.,3.5,0.)]}));
            result.parts.push(part);
        }
        files.data["step"] = json!(parts);
        let s = text(&result, Some(&files));
        assert!(s.contains("nearest spacing 8 to 12."));
        assert!(s.chars().count() < 1600);
        assert!(s.ends_with("more lines omitted)\n"));
    }
}
