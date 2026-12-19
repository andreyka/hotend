//! Signed ratios are relative to two directed axes. A nominal ratio can
//! still be useful when no contact simulation established an output speed.

use std::fmt::Write as _;

use serde_json::Value;

use super::{EngineResult, evidence::compact};
use crate::util::is_model_name;

fn axis(value: &Value) -> Option<String> {
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    let (x, y, z) = (x.as_f64()?, y.as_f64()?, z.as_f64()?);
    if (x.hypot(y).hypot(z) - 1.).abs() > 1e-6 {
        return None;
    }
    Some(format!("({}, {}, {})", compact(x), compact(y), compact(z)))
}

// The short designer preview describes just one output. Join each terminal
// to its own contact result by name, never by position in the array.
fn speeds(physics: &Value, driver: &str, output: &str, ratio: f64) -> Option<String> {
    if physics["method"] != "section_contact_v1"
        || !matches!(physics["status"].as_str(), Some("consistent" | "mismatch"))
        || physics["driver"] != driver
    {
        return None;
    }
    let input = physics["input_rpm"].as_f64()?;
    let assumed = if physics["assumed_speed"].as_bool()? {
        "assumed "
    } else {
        ""
    };
    let outputs = physics["outputs"].as_array()?;
    if outputs.len() > 7 || !(1.0..=10000.).contains(&input.abs()) {
        return None;
    }
    let mut matches = outputs.iter().filter(|row| row["part"] == output);
    let row = matches.next()?;
    let nominal = row["expected_rpm"].as_f64()?;
    let simulated = row["simulated_rpm"].as_f64()?;
    if matches.next().is_some() || (nominal - input * ratio).abs() > 1e-8 * nominal.abs() {
        return None;
    }
    Some(format!(
        " At {assumed}{} rpm input, nominal {} rpm, simulated {} rpm unloaded.",
        compact(input),
        compact(nominal),
        compact(simulated)
    ))
}

/// Independent review only uses saved parts and already reports simulated
/// speeds separately. Older paths without terminal evidence need no change.
pub(crate) fn append(out: &mut String, path: &Value, review: Option<&EngineResult>) {
    let Some(rows) = path["transmissions"].as_array().filter(|r| r.len() <= 7) else {
        return;
    };
    let known = |name: &&str| {
        is_model_name(name) && review.is_none_or(|r| r.parts.iter().any(|p| p.name == *name))
    };
    let id = path["path"]
        .as_str()
        .filter(|s| is_model_name(s))
        .unwrap_or("drive");
    for row in rows {
        let (Some(driver), Some(output), Some(input_axis), Some(output_axis), Some(ratio)) = (
            row["driver"].as_str().filter(known),
            row["output"].as_str().filter(known),
            axis(&row["input_axis"]),
            axis(&row["output_axis"]),
            row["ratio"].as_f64(),
        ) else {
            continue;
        };
        if driver == output || ratio == 0. {
            continue;
        }
        let _ = write!(
            out,
            "  {id}: {driver} axis {input_axis} -> {output} axis {output_axis}, nominal output/input ratio {}.",
            compact(ratio)
        );
        if review.is_none()
            && let Some(text) = speeds(&path["physics"], driver, output, ratio)
        {
            out.push_str(&text);
        }
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::render::check_table;
    use crate::review::input_text;
    use serde_json::json;

    fn model() -> Result<EngineResult, serde_json::Error> {
        let parts = ["motor", "wheel", "bevel"].map(|name| {
            json!({
                "name":name, "area":1, "volume":1, "faces":6, "solids":1,
                "is_valid":true, "is_manifold":true, "color":"#eeeeee",
                "bbox":{"min":[0,0,0],"max":[30,30,30]}
            })
        });
        serde_json::from_value(json!({
            "protocol":0, "status":"ok", "parts":parts,
            "checks":[{"id":"motion","status":"warn","severity":"warning",
                "message":"Other findings. ".repeat(50), "data":{
                    "path":"mesh", "transmissions":[
                        {"driver":"motor","output":"wheel","ratio":0.25,
                         "input_axis":[0,0,1],"output_axis":[0,0,-1],"raw":"PRIVATE"},
                        {"driver":"motor","output":"bevel","ratio":-0.5,
                         "input_axis":[0,0,1],"output_axis":[-1,0,0]}],
                    "physics":{"method":"section_contact_v1","status":"mismatch",
                        "driver":"motor","input_rpm":-60,"assumed_speed":true,"input_turns":2,
                        "outputs":[
                            {"part":"bevel","expected_rpm":30,"simulated_rpm":29.9,
                             "relative_error":0.0033,"stalled_fraction":0},
                            {"part":"wheel","expected_rpm":-15,"simulated_rpm":1.2,
                             "relative_error":1.08,"stalled_fraction":0.2}]}
                }}]
        }))
    }

    fn designer(result: &EngineResult) -> String {
        let mut out = String::new();
        check_table(&mut out, &result.checks);
        out
    }

    #[test]
    fn transmission_signs_and_branches_survive_a_long_preview() -> Result<(), serde_json::Error> {
        let mut result = model()?;
        let design = designer(&result);
        let review = input_text(&result, &[], &[], &[], None);
        for text in [&design, &review] {
            for line in [
                "motor axis (0, 0, 1) -> wheel axis (0, 0, -1), nominal output/input ratio 0.25.",
                "motor axis (0, 0, 1) -> bevel axis (-1, 0, 0), nominal output/input ratio -0.5.",
            ] {
                assert_eq!(text.matches(line).count(), 1, "{text}");
            }
            assert!(!text.contains("PRIVATE"));
        }
        assert!(
            design.contains("0.25. At assumed -60 rpm input, nominal -15 rpm, simulated 1.2 rpm")
        );
        assert!(
            design.contains("-0.5. At assumed -60 rpm input, nominal 30 rpm, simulated 29.9 rpm")
        );
        assert!(review.contains("wheel: nominal -15.0 rpm, simulated 1.2 rpm"));
        result.checks[0].data["physics"]["status"] = json!("inconclusive");
        for text in [designer(&result), input_text(&result, &[], &[], &[], None)] {
            assert_eq!(text.matches("nominal output/input ratio").count(), 2);
            assert!(!text.contains("29.9 rpm") && !text.contains("1.2 rpm"));
        }
        Ok(())
    }

    #[test]
    fn transmission_evidence_omits_invalid_fields_and_unknown_review_parts()
    -> Result<(), serde_json::Error> {
        let mut result = model()?;
        let data = &mut result.checks[0].data;
        data["transmissions"][1]["output"] = json!("absent");
        data["physics"]["assumed_speed"] = json!(false);
        let review = input_text(&result, &[], &[], &[], None);
        assert!(!review.contains("absent"));
        assert!(designer(&result).contains("At -60 rpm input"));
        for (field, value) in [
            ("input_axis", json!([0, 0, 0])),
            ("output_axis", json!([0, "PRIVATE", 1])),
            ("output_axis", json!([1, 0])),
            ("driver", json!("PRIVATE")),
            ("driver", json!("wheel")),
            ("ratio", json!("PRIVATE")),
            ("ratio", json!(0)),
        ] {
            let mut invalid = result.clone();
            invalid.checks[0].data["transmissions"][0][field] = value;
            for text in [
                designer(&invalid),
                input_text(&invalid, &[], &[], &[], None),
            ] {
                assert!(
                    !text.contains("wheel axis") && !text.contains("PRIVATE"),
                    "{text}"
                );
            }
        }
        let physics = &mut result.checks[0].data["physics"];
        physics["outputs"][1]["expected_rpm"] = json!(15);
        assert!(!designer(&result).contains("1.2 rpm"));
        Ok(())
    }
}
