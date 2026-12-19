//! Assembly evidence that a passing check count or the short motion message
//! can hide. Use only saved part names and typed numbers from the worker.
use serde_json::Value;

use super::{CheckResult, EngineResult, bounded_lines, evidence::compact, quoted};
use crate::engine::CheckStatus;

fn pair<'a>(result: &EngineResult, a: &'a str, b: &'a str) -> Option<(&'a str, &'a str)> {
    let known = |name: &str| {
        crate::util::is_model_name(name) && result.parts.iter().any(|p| p.name == name)
    };
    (a != b && known(a) && known(b)).then_some((a, b))
}

fn parts<'a>(result: &EngineResult, row: &'a Value) -> Option<(&'a str, &'a str)> {
    let [a, b] = row["parts"].as_array()?.as_slice() else {
        return None;
    };
    pair(result, a.as_str()?, b.as_str()?)
}

/// A solid replay beyond the declared path. Keep it separate from both the
/// rigid-path counts and the section simulation's speed estimate.
pub(crate) struct TurnCollision<'a> {
    moving: &'a str,
    other: &'a str,
    peer_angle: Option<f64>,
    input: f64,
    angle: f64,
    volume: f64,
}

pub(crate) fn turn_collision(physics: &Value) -> Option<TurnCollision<'_>> {
    let probe = &physics["turn_probe"];
    if physics["method"] != "section_contact_v1" || probe["status"] != "collision" {
        return None;
    }
    let [a, b] = probe["parts"].as_array()?.as_slice() else {
        return None;
    };
    let (moving, other) = (a.as_str()?, b.as_str()?);
    let peer_angle = match probe["method"].as_str()? {
        "fixed_obstacle_v1" if probe.get("peer_deg").is_none() => None,
        "moving_pair_v1" => Some(probe["peer_deg"].as_f64()?),
        _ => return None,
    };
    let pairs = probe["pairs_checked"].as_u64()?;
    let peers = match probe.get("moving_pairs_checked") {
        None => 0, // Older fixed-only probes had no peer count.
        Some(value) => value.as_u64()?,
    };
    let solids = probe["solid_intersections"].as_u64()?;
    let volume = probe["volume_mm3"].as_f64()?;
    // Match the independent replay limits in checks/motion.py.
    if moving == other
        || !crate::util::is_model_name(moving)
        || !crate::util::is_model_name(other)
        || !(1..=24).contains(&pairs)
        || peers > pairs
        || (peer_angle.is_some() && peers == 0)
        || (peer_angle.is_none() && peers == pairs)
        || !(1..=6).contains(&solids)
        || solids > pairs
        || volume <= 0.001
    {
        return None;
    }
    Some(TurnCollision {
        moving,
        other,
        peer_angle,
        input: probe["input_deg"].as_f64()?,
        angle: probe["part_deg"].as_f64()?,
        volume,
    })
}

impl TurnCollision<'_> {
    pub(super) fn known(&self, result: &EngineResult) -> bool {
        pair(result, self.moving, self.other).is_some()
    }

    pub(crate) fn line(&self) -> String {
        let obstacle = match self.peer_angle {
            Some(angle) => format!("{} rotated {} deg", self.other, compact(angle)),
            None => format!("fixed {}", self.other),
        };
        format!(
            "Beyond declared travel at {} deg input, {} rotated {} deg overlaps {obstacle} by {} mm3.",
            compact(self.input),
            self.moving,
            compact(self.angle),
            compact(self.volume),
        )
    }
}

/// A through bore alone establishes no mating diameter. The worker supplies
/// a mate only for a single coaxial journal covering the entire checked run.
fn journal(result: &EngineResult, row: &CheckResult) -> Option<String> {
    let d = &row.data;
    if d["met"] != true
        || d["through"] != true
        || d["wall_complete"] != true
        || !matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
    {
        return None;
    }
    let mate = &d["mating_shaft"];
    let (host, shaft) = pair(result, row.part.as_deref()?, mate["part"].as_str()?)?;
    let bore = d["measured_diameter"].as_f64()?;
    let diameter = mate["diameter"].as_f64()?;
    let length = d["length"].as_f64()?;
    let axis @ ("x" | "y" | "z") = d["axis"].as_str()? else {
        return None;
    };
    if diameter <= 0.0 || diameter > bore || length <= 0.0 {
        return None;
    }
    let radial = compact((bore - diameter) / 2.0);
    Some(format!(
        "- {host} {axis} bore {bore} mm, coaxial {shaft} diameter {diameter} mm over {length} mm. CAD radial gap about {radial} mm.\n"
    ))
}

/// A gap in the union of projected boxes excludes even an indirect bridge
/// made from other modelled parts. Overlapping projections say nothing about
/// contact. Keep the largest break, even when each side has several parts.
fn separation(result: &EngineResult) -> Option<String> {
    let mut parts: Vec<_> = result.parts.iter().collect();
    if parts.iter().any(|p| {
        !p.is_valid
            || !crate::util::is_model_name(&p.name)
            || (0..3).any(|i| p.bbox.min[i] >= p.bbox.max[i])
    }) {
        return None;
    }
    // Part bounds in parts.py are rounded to six decimal places.
    let mut widest = 0.000002;
    let mut evidence = None;
    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
        parts.sort_by(|a, b| a.bbox.min[i].total_cmp(&b.bbox.min[i]));
        let mut edge = *parts.first()?;
        for &next in parts.iter().skip(1) {
            let (lo, hi) = (edge.bbox.max[i], next.bbox.min[i]);
            let width = hi - lo;
            if width.is_finite() && width > widest {
                widest = width;
                evidence = Some(format!(
                    "- Saved pose: no part bounds cross the gap along {axis} from {} at {lo} to {} at {hi} mm (about {} mm). Allow for separate pieces, running clearance or external hardware.\n",
                    edge.name,
                    next.name,
                    compact(width)
                ));
            }
            if next.bbox.max[i] > edge.bbox.max[i] {
                edge = next;
            }
        }
    }
    evidence
}

pub(crate) fn shaft_occupant(link: &Value) -> Option<(&str, String)> {
    let space = &link["shaft_space"];
    let hit = &space["hits"][0];
    if link["kind"] != "shaft"
        || space["scope"] != "static_cylinder"
        || space["basis"] != "smaller_bore_between_sections"
        || space["status"] != "blocked"
        || hit["status"] != "blocked"
        || hit["overlap_mm3"].as_f64()? <= 0.0
    {
        return None;
    }
    let a = link["parts"][0].as_str()?;
    let b = link["parts"][1].as_str()?;
    let name = hit["part"].as_str()?;
    let d = space["diameter_mm"].as_f64()?;
    let bores = &link["section_bores"];
    let expected = bores[a]["diameter_mm"]
        .as_f64()?
        .min(bores[b]["diameter_mm"].as_f64()?);
    if a == b
        || ![name, a, b].into_iter().all(crate::util::is_model_name)
        || d <= 0.0
        || (d - expected).abs() > 1e-6
        || !(0.0..=1e-5).contains(&bores[a]["offset_mm"].as_f64()?)
        || !(0.0..=1e-5).contains(&bores[b]["offset_mm"].as_f64()?)
    {
        return None;
    }
    Some((
        name,
        format!(
            "{name} occupies the {} mm round shaft space between the {a} and {b} gear sections. Check if this is the intended shaft or an obstruction.",
            compact(d)
        ),
    ))
}

fn shaft(link: &Value, a: &str, b: &str) -> String {
    let mut line = format!("assumed shaft coupling {a} to {b}.");
    for name in [a, b] {
        let bore = &link["section_bores"][name];
        if let (Some(d), Some(offset)) = (bore["diameter_mm"].as_f64(), bore["offset_mm"].as_f64())
            && d > 0.0
            && offset >= 0.0
            && offset < d / 2.0
        {
            line.push_str(&format!(
                " {name} section bore {} mm, axis offset {} mm.",
                compact(d),
                compact(offset)
            ));
        }
    }
    line
}

fn motion(result: &EngineResult, path: &Value, important: &mut String, more: &mut String) {
    let Some(id) = path["path"]
        .as_str()
        .filter(|n| crate::util::is_model_name(n))
    else {
        return;
    };
    let id = quoted(id);
    let moves = path["moves"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rotating = result
        .parts
        .iter()
        .filter(|part| {
            moves.iter().take(8).any(|m| {
                m["part"] == part.name && m["rotate"]["degrees"].as_f64().is_some_and(|n| n != 0.0)
            })
        })
        .count();
    if rotating == result.parts.len() {
        more.push_str(&format!("- {id} prescribes rotation for all {rotating} parts. No stationary part in this model on that path.\n"));
    }
    if rotating > 1 && path.get("links").is_none() {
        more.push_str(&format!(
            "- {id}: prescribed rotations alone give no evidence of coupling.\n"
        ));
    }
    let physics = &path["physics"];
    if physics["method"] == "section_contact_v1" && physics["status"] == "inconclusive" {
        for probe in physics["solid_contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
        {
            if probe["confirmed"] == false
                && let Some((a, b)) = parts(result, probe)
                && let (Some(back), Some(forward)) = (
                    probe["backed_off_mm3"].as_f64(),
                    probe["advanced_mm3"].as_f64(),
                )
                && back >= 0.0
                && forward >= 0.0
            {
                important.push_str(&format!("- {id} {a} to {b}: one solid probe did not confirm simulated contact. Overlap backed off {} mm3, advanced {} mm3.\n", compact(back),compact(forward)));
            }
        }
    }
    for link in path["links"].as_array().into_iter().flatten().take(7) {
        let Some((a, b)) = parts(result, link) else {
            continue;
        };
        match link["kind"].as_str() {
            Some("shaft") => {
                important.push_str(&format!("- {id} {}\n", shaft(link, a, b)));
                if let Some((part, text)) = shaft_occupant(link)
                    && result.parts.iter().any(|p| p.name == part)
                {
                    important.push_str(&format!("- {id} {text}\n"));
                }
            }
            Some(kind @ ("spur" | "bevel")) => {
                let face = &link["face_alignment"];
                if kind == "spur"
                    && let (Some(overlap), Some(width)) = (
                        face["overlap_mm"].as_f64(),
                        face["narrower_width_mm"].as_f64(),
                    )
                    && width > 0.0
                    && (0.0..=width + 1e-5).contains(&overlap)
                {
                    important.push_str(&format!(
                        "- {id} {a} to {b} sampled tooth face overlap {} of {} mm on narrower gear.\n",
                        compact(overlap), compact(width)
                    ));
                }
                let teeth = |name: &str| {
                    let p = &path["profiles"][name];
                    p["teeth"]
                        .as_u64()
                        .filter(|n| p["ok"] == true && (4..=160).contains(n))
                };
                if let (Some(na), Some(nb)) = (teeth(a), teeth(b)) {
                    more.push_str(&format!("- {id} {kind}, teeth counted at pitch sections: {a} {na} drives {b} {nb} (declared link).\n"));
                }
            }
            _ => {}
        }
    }
    for gap in path["interfaces"].as_array().into_iter().flatten().take(8) {
        if gap["scope"] == "sampled_nearest_distance"
            && let Some((a, b)) = parts(result, gap)
            && let (Some(lo), Some(hi)) = (gap["min_mm"].as_f64(), gap["max_mm"].as_f64())
            && lo >= 0.0
            && hi >= lo
        {
            more.push_str(&format!(
                "- {id} {a} to {b}: sampled nearest distance {} to {} mm.\n",
                compact(lo),
                compact(hi)
            ));
        }
    }
}

fn coordinates(value: &Value) -> Option<[f64; 3]> {
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    Some([x.as_f64()?, y.as_f64()?, z.as_f64()?])
}

/// A pair may share several pins. Match the station in the observed span.
struct Span<'a> {
    pin: &'a str,
    host: &'a str,
    centre: [f64; 3],
    axis: [f64; 3],
    overlap: f64,
    outer: f64,
}

impl Span<'_> {
    fn contains(&self, point: &Value, radius: f64) -> bool {
        let Some(p) = coordinates(point) else {
            return false;
        };
        let delta: [f64; 3] = std::array::from_fn(|i| p[i] - self.centre[i]);
        let along = (0..3).map(|i| delta[i] * self.axis[i]).sum::<f64>();
        let radial = (0..3)
            .map(|i| (delta[i] - along * self.axis[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        along.abs() <= self.overlap / 2. + 1e-5 && (radial - radius).abs() <= 0.01
    }

    // Local tests have their own verdict, including failures. A generic
    // clearance or a seat on the same pair says nothing about this span.
    fn addressed(&self, c: &CheckResult) -> bool {
        let d = &c.data;
        let Some([a, b]) = d["parts"].as_array().map(Vec::as_slice) else {
            return false;
        };
        if !((a == self.pin && b == self.host) || (b == self.pin && a == self.host))
            || c.status == CheckStatus::Skipped
            || d["could_not_run"] == true
        {
            return false;
        }
        match (c.id.as_str(), d["kind"].as_str()) {
            ("fit_pairs", Some("assembly")) => self.contains(&d["pin_at"], 0.),
            ("fit_pairs", Some("pair")) if d["pair"] == "radial" => {
                self.contains(&d["points"][0], self.outer / 2.)
            }
            ("contract", Some("requirement")) if d["requirement_kind"] == "interface" => {
                self.contains(&d["journal"]["center"], 0.)
            }
            ("fit_pairs", Some("functional_probe")) => {
                self.contains(&d["measurement"]["journal"]["center"], 0.)
            }
            _ => false,
        }
    }
}

/// Surface geometry read directly from the worker's solids. Never use these
/// observations as a proof of fit, part identity or an insertion path.
fn cylinder_line<'a>(
    result: &EngineResult,
    row: &'a Value,
    sites: &mut Vec<Span<'a>>,
) -> Option<String> {
    let (name, host) = parts(result, row)?;
    let axis = coordinates(&row["axis"])?;
    let centre = coordinates(&row["center"])?;
    let outer = row["outer_mm"].as_f64()?;
    let bore = row["bore_mm"].as_f64()?;
    let offset = row["axis_offset_mm"].as_f64()?;
    let overlap = row["overlap_mm"].as_f64()?;
    let gap = (bore - outer) / 2. - offset;
    if outer <= 0.
        || bore <= 0.
        || offset < 0.
        || overlap <= 0.
        || gap < -1e-6
        || (axis.iter().map(|x| x * x).sum::<f64>() - 1.).abs() > 1e-6
    {
        return None;
    }
    // Screening thresholds in mm, never fit limits. Keep all measurements.
    if offset <= 0.01 && gap <= 1. && overlap >= 1. {
        sites.push(Span {
            pin: name,
            host,
            centre,
            axis,
            overlap,
            outer,
        });
    }
    let xyz = |v: [f64; 3]| v.map(compact).join(", ");
    Some(format!(
        "- {name} OD {} in {host} bore {}, axis offset {}, minimum radial gap {}, axial overlap {}, bore midpoint of overlap ({}), axis ({}).\n",
        compact(outer),
        compact(bore),
        compact(offset),
        compact(gap.max(0.)),
        compact(overlap),
        xyz(centre),
        xyz(axis)
    ))
}

pub(crate) fn cylinder_text(result: &EngineResult) -> String {
    let mut sites = Vec::new();
    let rows: String = result
        .cylindrical_interfaces
        .iter()
        .take(12)
        .filter_map(|row| cylinder_line(result, row, &mut sites))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    let mut missing = Vec::new();
    for site in sites {
        if result.checks.iter().any(|c| site.addressed(c)) {
            continue;
        }
        let point = site.centre.map(compact).join(", ");
        let label = format!("{} in {} ({point})", site.pin, site.host);
        if !missing.contains(&label) {
            missing.push(label);
        }
        if missing.len() == 3 {
            break;
        }
    }
    let hint = if missing.is_empty() {
        String::new()
    } else {
        format!(
            "VERIFY JOINTS if intended at {}. Check ASSEMBLY pin_at or CONTRACT interface against the request. Allow for external hardware.\n",
            missing.join(", ")
        )
    };
    format!(
        "Measured parallel cylinders (XYZ mm). Compare diameters, offsets and overlap with the request. Local walls alone cannot establish a clear path, calibrated fit or intervening hardware.\n{hint}{}",
        bounded_lines(rows, 950usize.saturating_sub(hint.len()))
    )
}

fn mate_line(result: &EngineResult, row: &CheckResult) -> Option<String> {
    let d = &row.data;
    if row.id != "fit_pairs"
        || d["kind"] != "assembly"
        || row.status != CheckStatus::Pass
        || d["could_not_run"] == true
    {
        return None;
    }
    let (part, host) = parts(result, d)?;
    let tolerance = d["tolerance_mm"].as_f64()?;
    if !(0. < tolerance && tolerance <= 1.) {
        return None;
    }
    let mut values = Vec::new();
    if !d["expected_gap_mm"].is_null() {
        let label = if d["seat_at"].is_null() {
            "nearest gap".to_owned()
        } else {
            format!("seat gap at {}", super::xyz(&d["seat_at"])?)
        };
        let target = d["expected_gap_mm"].as_f64()?;
        let measured = d["gap_mm"].as_f64()?;
        if target < 0. || measured < -1e-6 || (measured - target).abs() > tolerance + 1e-6 {
            return None;
        }
        values.push(format!(
            "{label} {} (target {} +/- {})",
            compact(measured),
            compact(target),
            compact(tolerance)
        ));
    }
    if !d["expected_radial_gap_mm"].is_null() && d["pin_at"].is_null() {
        return None;
    }
    if !d["pin_at"].is_null() {
        let station = super::xyz(&d["pin_at"])?;
        let pin = d["pin_diameter_mm"].as_f64()?;
        let bore = d["bore_diameter_mm"].as_f64()?;
        let offset = d["axis_offset_mm"].as_f64()?;
        let length = d["engagement_mm"].as_f64()?;
        if pin <= 0.
            || bore <= 0.
            || (bore - pin) / 2. - offset < -1e-6
            || offset < 0.
            || offset > tolerance + 1e-6
            || length <= 0.
        {
            return None;
        }
        let min = match &d["min_engagement_mm"] {
            Value::Null => String::new(),
            v => {
                let minimum = v.as_f64()?;
                if minimum <= 0. || length + 1e-6 < minimum {
                    return None;
                }
                format!(" (minimum {})", compact(minimum))
            }
        };
        values.push(format!(
            "pin {} in bore {} at {station}, axis offset {}, engagement {}{min}",
            compact(pin),
            compact(bore),
            compact(offset),
            compact(length)
        ));
        if !d["expected_radial_gap_mm"].is_null() {
            let target = d["expected_radial_gap_mm"].as_f64()?;
            let actual = d["radial_gap_mm"].as_f64()?;
            if target < 0.
                || (actual - ((bore - pin) / 2. - offset)).abs() > 1e-6
                || (actual - target).abs() > tolerance + 1e-9
            {
                return None;
            }
            values.push(format!(
                "minimum radial gap {} (target {} +/- {})",
                compact(actual),
                compact(target),
                compact(tolerance)
            ));
        }
    }
    (!values.is_empty()).then(|| {
        format!(
            "- {part} to {host}, declared check in mm: {}.\n",
            values.join(", ")
        )
    })
}

pub(super) fn text(result: &EngineResult) -> String {
    if result.parts.len() < 2 {
        return String::new();
    }
    let mut rows = String::new();
    let mut more = String::new();
    for row in result.checks.iter().filter(|r| r.id == "motion").take(4) {
        motion(result, &row.data, &mut rows, &mut more);
    }
    for line in result
        .checks
        .iter()
        .filter_map(|r| mate_line(result, r))
        .take(6)
    {
        rows.push_str(&line);
    }
    if let Some(line) = separation(result) {
        rows.push_str(&line);
    }
    for row in result
        .checks
        .iter()
        .filter(|r| r.id == "contract" && r.data["requirement_kind"] == "through_bore")
        .take(256)
    {
        if let Some(line) = journal(result, row) {
            rows.push_str(&line);
        }
    }
    rows.push_str(&more);
    if rows.is_empty() {
        return rows;
    }
    format!(
        "Assembly geometry. Contact, support and torque transfer require separate evidence.\n{}",
        bounded_lines(rows, 1050)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn build() -> EngineResult {
        let parts = ["pins", "hub", "wheel"].map(|name| {
            json!({
                "name":name, "area":1, "volume":1, "faces":6, "solids":1,
                "is_valid":true, "is_manifold":true, "color":"#eeeeee",
                "bbox":{"min":[0,0,0],"max":[30,30,30]}
            })
        });
        serde_json::from_value(json!({
            "protocol":0, "status":"ok", "parts":parts,
            "checks":[{"id":"fit_pairs","status":"pass","severity":"error","message":"",
                "data":{"kind":"assembly","parts":["pins","hub"],"pin_at":[5,5,11]}}]
        }))
        .unwrap_or_else(|error| panic!("invalid assembly fixture: {error}"))
    }

    fn span(host: &str, x: i32, z: i32) -> Value {
        json!({"parts":["pins",host],"axis":[0,0,-1],"center":[x,5,z],
            "outer_mm":4,"bore_mm":4.4,"overlap_mm":4,"axis_offset_mm":0})
    }

    #[test]
    fn repeated_pins_and_separate_spans_need_their_own_checks() {
        let mut r = build();
        r.cylindrical_interfaces = vec![
            span("hub", 5, 10),
            span("hub", 15, 10),
            span("hub", 15, 10),
            span("hub", 5, 20),
            span("wheel", 5, 10),
        ];
        let text = cylinder_text(&r);
        let hint = text
            .lines()
            .find(|s| s.starts_with("VERIFY JOINTS"))
            .unwrap_or_else(|| panic!("missing joint hint in {text}"));
        assert!(!hint.contains("pins in hub (5, 5, 10)"));
        assert_eq!(hint.matches("pins in hub (15, 5, 10)").count(), 1);
        assert!(hint.contains("pins in hub (5, 5, 20)"));
        assert!(hint.contains("pins in wheel (5, 5, 10)"));
        assert!(text.contains("minimum radial gap 0.2"));
        assert!(text.chars().count() < 1200);
    }

    #[test]
    fn only_local_joint_evidence_suppresses_the_hint() {
        let mut r = build();
        r.cylindrical_interfaces = vec![span("hub", 5, 10)];
        assert!(!cylinder_text(&r).contains("VERIFY JOINTS"));
        r.checks[0].id = "contract".into();
        r.checks[0].data = json!({"kind":"requirement","requirement_kind":"interface",
            "parts":["hub","pins"],"journal":{"center":[5,5,10]}});
        assert!(!cylinder_text(&r).contains("VERIFY JOINTS"));
        r.checks[0].data["journal"]["center"] = json!([15, 5, 10]);
        assert!(cylinder_text(&r).contains("VERIFY JOINTS"));
        r.checks[0].id = "fit_pairs".into();
        r.checks[0].data = json!({"kind":"pair","pair":"radial","parts":["pins","hub"],
            "points":[[7,5,8],[7.2,5,8]]});
        assert!(!cylinder_text(&r).contains("VERIFY JOINTS"));
        r.checks[0].data["kind"] = json!("undeclared");
        assert!(cylinder_text(&r).contains("VERIFY JOINTS"));
    }

    #[test]
    fn distant_or_offset_cylinders_remain_observations() {
        let mut r = build();
        r.cylindrical_interfaces = vec![span("wheel", 5, 10); 3];
        r.cylindrical_interfaces[0]["axis_offset_mm"] = json!(0.1);
        r.cylindrical_interfaces[1]["bore_mm"] = json!(12);
        r.cylindrical_interfaces[2]["overlap_mm"] = json!(0.2);
        let text = cylinder_text(&r);
        assert!(!text.contains("VERIFY JOINTS"));
        assert_eq!(text.matches("minimum radial gap").count(), 3);
    }
}
