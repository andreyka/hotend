//! Compact physical evidence for an edit, independent of the prose preview.
//! The engine may check a path successfully while only a small part of two
//! gears shares a working face. The mean speed can also hide uneven travel.

use super::{Value, num};
use std::fmt::Write as _;

fn name(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    (!s.is_empty()).then(|| crate::research::plain(s, 48))
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && x.abs() < 1e9)
}

fn overlap(row: &Value) -> Option<String> {
    if row["kind"] != "spur" {
        return None;
    }
    let a = name(&row["parts"][0])?;
    let b = name(&row["parts"][1])?;
    let face = &row["face_alignment"];
    let common = number(&face["overlap_mm"])?;
    let width = number(&face["narrower_width_mm"])?;
    let shift = number(&face["center_follower_shift_mm"])?;
    if !(common >= 0. && width > 0. && common <= width + 1e-5) {
        return None;
    }
    let mut line = format!(
        "  {a} / {b} share {} of {} mm of the narrower tooth face.",
        num(common),
        num(width)
    );
    if width - common > 1e-5 {
        let _ = write!(
            line,
            " Check axial alignment. Moving {b} {shift:+.5} mm along its declared axis would center the faces. Check all mates before moving it."
        );
    }
    Some(line)
}

fn ripple(row: &Value) -> Option<String> {
    let part = name(&row["part"])?;
    let degrees = number(&row["travel_ripple_deg"])?;
    let pitches = number(&row["travel_ripple_pitches"])?;
    let delta = number(&row["ripple_step_delta_deg"])?;
    if degrees < 0. || pitches < 0. || delta < 0. {
        return None;
    }
    Some(format!(
        "  {part} simulated travel ripple {:.4} deg ({:.4} tooth pitches) peak-to-peak about mean speed. Time-step change {:.4} deg. Check flank shape, phase and backlash if uneven.",
        degrees, pitches, delta
    ))
}

pub(super) fn append(out: &mut String, data: &Value) {
    crate::review::transmission::append(out, data, None);
    for row in data["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(overlap)
        .take(3)
    {
        let _ = writeln!(out, "{row}");
    }
    for link in data["links"].as_array().into_iter().flatten().take(7) {
        if let Some((_, text)) = crate::review::shaft_occupant(link) {
            let _ = writeln!(out, "  {text}");
        }
    }
    let physics = &data["physics"];
    if let Some(hit) = crate::review::turn_collision(physics) {
        let _ = writeln!(out, "  Solid probe. {}", hit.line());
    }
    if matches!(physics["status"].as_str(), Some("consistent" | "mismatch")) {
        for row in physics["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(ripple)
            .take(3)
        {
            let _ = writeln!(out, "{row}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_partial_working_face_and_speed_variation_survive_an_unrelated_long_preview() {
        let mut data = json!({
            "links":[{"kind":"spur", "parts":["pinion","wheel"], "face_alignment":{
                "overlap_mm":1.25, "narrower_width_mm":6., "center_follower_shift_mm":-4.75}}],
            "physics":{"status":"consistent","outputs":[{
                "part":"wheel", "travel_ripple_deg":1.2, "travel_ripple_pitches":0.1,
                "ripple_step_delta_deg":0.08}]}
        });
        let mut text = String::new();
        append(&mut text, &data);
        assert!(text.contains("share 1.25 of 6 mm"));
        assert!(text.contains("wheel -4.75000 mm"));
        assert!(text.contains("1.2000 deg (0.1000 tooth pitches)"));
        data["physics"]["status"] = json!("inconclusive");
        data["links"][0]["face_alignment"]["overlap_mm"] = json!(6.);
        text.clear();
        append(&mut text, &data);
        assert!(!text.contains("Moving") && !text.contains("ripple"));
        data["links"][0]["face_alignment"] = Value::Null;
        text.clear();
        append(&mut text, &data);
        assert!(text.is_empty());
    }
}
