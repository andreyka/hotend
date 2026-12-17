//! Bounded measurements for the reviewer. A sweep runs in the model process.
//! Its reports are leads for an independent check, never new build verdicts.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CheckResult, EngineResult, NewAudit, Store, StoreError, bounded_lines, quoted};
use crate::engine::{CheckStatus, MAX_SWEEP_SETTINGS, SweepReport};

const SWEEP_AUDIT: &str = "review_sweep";
type Setting = BTreeMap<String, f64>;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct SampledSetting {
    setting: Setting,
    // Keep old failure audits readable after adding positive observations.
    #[serde(rename = "issue")]
    outcome: SampleOutcome,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sizes: BTreeMap<String, [f64; 3]>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum SampleOutcome {
    Build,
    Check,
    Printer,
    Target,
    Partial,
    Built,
    Met,
}

impl SampleOutcome {
    fn failed(&self) -> bool {
        matches!(self, Self::Build | Self::Check | Self::Target)
    }
}

pub(crate) fn sampled_settings(
    store: &Store,
    project: &str,
    version: u32,
) -> Result<Vec<SampledSetting>, StoreError> {
    let row = store.latest_audit(project, SWEEP_AUDIT, &format!("v{version}"))?;
    Ok(row
        .and_then(|r| serde_json::from_value::<Vec<SampledSetting>>(r.detail).ok())
        .filter(|v| v.len() <= MAX_SWEEP_SETTINGS)
        .unwrap_or_default())
}

/// Keep requested settings, categorical outcomes and up to four known part
/// extents. No model diagnostics, arbitrary part names, or proof text. Only
/// a verified retest can clear an earlier contradiction for the same setting.
pub(crate) fn record_sweep(
    store: &Store,
    project: &str,
    version: u32,
    run: &str,
    requested: &[Setting],
    report: &SweepReport,
    saved: &EngineResult,
) -> Result<(), StoreError> {
    let old = sampled_settings(store, project, version)?;
    let mut observations = old.clone();
    // A model process can omit rows, repeat an ID or substitute a different
    // target. Compare against the saved build, never a previous sweep's labels.
    let targets: BTreeSet<_> = saved
        .checks
        .iter()
        .filter(|row| row.id == "contract" && row.data["kind"] == "requirement")
        .map(|row| row.data["requirement"].as_str().unwrap_or_default())
        .collect();
    for sample in &report.samples {
        let Some(setting) = requested.iter().find(|s| **s == sample.params) else {
            continue;
        };
        let unmet = sample
            .requirements
            .iter()
            .any(|r| r.met == Some(false) || r.status == CheckStatus::Fail);
        let outcome = match sample.status.as_str() {
            "model_error" => SampleOutcome::Build,
            "check_error" | "ok" if unmet => SampleOutcome::Target,
            "check_error" if sample.only_print_findings() => SampleOutcome::Printer,
            "check_error" => SampleOutcome::Check,
            "ok" if !sample.failed.is_empty() => SampleOutcome::Check,
            "ok" if sample.requirements.is_empty() => SampleOutcome::Built,
            "ok" if report.checks.iter().any(|id| id == "contract")
                && sample.requirements.len() == targets.len()
                && sample.requirements.iter().all(|r| {
                    !r.not_checkable && r.met == Some(true) && r.status == CheckStatus::Pass
                })
                && sample
                    .requirements
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<BTreeSet<_>>()
                    == targets =>
            {
                SampleOutcome::Met
            }
            "ok" => SampleOutcome::Partial,
            _ => continue,
        };
        // A failed build or check cannot supersede an unmet target. Otherwise
        // a later build with no contract results could clear it indirectly.
        if outcome == SampleOutcome::Printer
            && observations
                .iter()
                .any(|row| row.setting == *setting && row.outcome.failed())
        {
            continue;
        }
        if !matches!(outcome, SampleOutcome::Met | SampleOutcome::Target)
            && observations
                .iter()
                .any(|row| row.setting == *setting && row.outcome == SampleOutcome::Target)
        {
            continue;
        }
        let mut sizes = BTreeMap::new();
        if !outcome.failed() {
            for part in saved.parts.iter().take(4) {
                if let Some(size) = sample.parts.get(&part.name)
                    && size.iter().all(|n| n.is_finite() && *n > 0.0)
                {
                    sizes.insert(part.name.clone(), *size);
                }
            }
        }
        observations.retain(|row| row.setting != *setting);
        observations.push(SampledSetting {
            setting: setting.clone(),
            outcome,
            sizes,
        });
    }
    // A flood of ordinary samples cannot evict a known failure.
    while observations.len() > MAX_SWEEP_SETTINGS {
        let oldest = observations
            .iter()
            .position(|s| !s.outcome.failed())
            .unwrap_or(0);
        observations.remove(oldest);
    }
    if old != observations {
        store.audit(NewAudit {
            project_id: Some(project.to_owned()),
            run_id: Some(run.to_owned()),
            kind: SWEEP_AUDIT,
            name: format!("v{version}"),
            outcome: if !observations.iter().any(|row| row.outcome.failed()) {
                "retested"
            } else {
                "reported"
            }
            .to_owned(),
            detail: json!(observations),
            ..NewAudit::default()
        })?;
    }
    Ok(())
}

pub(super) fn sweep_text(out: &mut String, result: &EngineResult, samples: &[SampledSetting]) {
    let mut rows = String::new();
    let mut ordered: Vec<_> = samples.iter().rev().collect();
    ordered.sort_by_key(|row| !row.outcome.failed());
    for observation in ordered {
        let setting = &observation.setting;
        if setting.is_empty()
            || setting.keys().any(|key| {
                !crate::util::is_model_name(key) || !result.param_specs.contains_key(key)
            })
        {
            continue;
        }
        let sample = setting
            .iter()
            .map(|(key, value)| format!("{}={value}", quoted(key)))
            .collect::<Vec<_>>()
            .join(", ");
        let description = match observation.outcome {
            SampleOutcome::Build => "build failed",
            SampleOutcome::Check => "check failed",
            SampleOutcome::Printer => "only printer checks reported failure, CAD unverified",
            SampleOutcome::Target => "contract target unmet",
            SampleOutcome::Partial => "built, contract incomplete or conditional",
            SampleOutcome::Built => "built, no contract results",
            SampleOutcome::Met => "built, sampled requirements met",
        };
        rows.push_str(&format!("- {sample}: {description}"));
        for (name, [x, y, z]) in &observation.sizes {
            if result.parts.iter().any(|p| p.name == *name) {
                rows.push_str(&format!(
                    "; {} {} x {} x {} mm",
                    quoted(name),
                    super::mm(*x),
                    super::mm(*y),
                    super::mm(*z)
                ));
            }
        }
        rows.push('\n');
    }
    if !rows.is_empty() {
        out.push_str("Slider samples on this version (reported by the model process, verify separately). Part sizes are XYZ extents. No sample proves an entire range. Missing samples do not establish that a test was never run.\n");
        out.push_str(&bounded_lines(rows, 950));
    }
}

/// Compare material in the reloaded STEP to its own axis-aligned extents.
/// Empty space includes every intentionally open region and curved boundary.
pub(super) fn stock_text(out: &mut String, files: &CheckResult) {
    let mut rows = String::new();
    for part in files.data["step"]
        .as_array()
        .into_iter()
        .flatten()
        .take(super::FILE_PARTS)
    {
        let (Some(name), Some(size), Some(volume)) = (
            part["name"].as_str(),
            part["size"].as_array(),
            part["volume"].as_f64(),
        ) else {
            continue;
        };
        let Some(envelope) = size
            .iter()
            .try_fold(1.0, |v, x| x.as_f64().filter(|x| *x > 0.0).map(|x| x * v))
        else {
            continue;
        };
        if size.len() != 3 || !envelope.is_finite() || volume <= 0.0 || envelope - volume < 0.5 {
            continue;
        }
        rows.push_str(&format!(
            "- {}: {:.0} mm3 outside the solid ({:.1}% of its box)\n",
            quoted(name),
            envelope - volume,
            100.0 * ((envelope - volume) / envelope)
        ));
    }
    if !rows.is_empty() {
        out.push_str("STEP bounding box comparison. Empty space includes intended openings, curves and external space. Only compare against rectangular stock when the maker describes it.\n");
        out.push_str(&bounded_lines(rows, 700));
    }
}

/// The design contract and the STEP reader are independent. Only compare a
/// single named part and an explicit outside axis, never a free-form dimension.
pub(super) fn dimension_conflicts(out: &mut String, result: &EngineResult, files: &CheckResult) {
    let Some(parts) = files.data["step"].as_array() else {
        return;
    };
    let mut rows = String::new();
    for check in &result.checks {
        let d = &check.data;
        if check.id != "contract" || d["requirement_kind"] != "dimension" {
            continue;
        }
        let Some([part]) = d["parts"].as_array().map(Vec::as_slice) else {
            continue;
        };
        let Some(name) = part.as_str() else { continue };
        let (axis, index) = match d["axis"].as_str() {
            Some("x") => ("X", 0),
            Some("y") => ("Y", 1),
            Some("z") => ("Z", 2),
            _ => continue,
        };
        let Some(measured) = parts
            .iter()
            .find(|p| p["name"] == *part)
            .and_then(|p| p["size"].get(index))
            .and_then(Value::as_f64)
        else {
            continue;
        };
        let decimal = |key: &str| {
            d[format!("{key}_decimal")]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .or_else(|| d[key].as_f64())
        };
        let (Some(target), Some(tolerance)) = (decimal("value"), decimal("tolerance")) else {
            continue;
        };
        // readback.py rounds STEP extents to the nearest 0.001 mm.
        if tolerance >= 0.0
            && measured > 0.0
            && (target - measured).abs() > tolerance + 0.000_500_001
        {
            rows.push_str(&format!(
                "- {} outside {axis}: STEP {measured} mm, declared target {target} +/- {tolerance} mm\n",
                quoted(name)
            ));
        }
    }
    if !rows.is_empty() {
        out.push_str(
            "STEP differs from the design contract. Check the target against the maker's words.\n",
        );
        out.push_str(&bounded_lines(rows, 550));
    }
}

/// Keep small simulated displacements visible without padding every
/// dimension with zeros or printing kernel noise at full precision.
pub(super) fn compact(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if !(0.00001..1e6).contains(&value.abs()) {
        return format!("{value:.5e}");
    }
    format!("{value:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Show the contact model's measured speeds separately from prescribed motion.
/// Only the engine's known method, numeric fields and saved part names belong
/// here. A free-form reason can contain paths or text from a model.
pub(super) fn physics_text(result: &EngineResult, data: &Value) -> Option<String> {
    if data["method"] != "section_contact_v1" {
        return None;
    }
    let status = match data["status"].as_str()? {
        "inconclusive" => {
            return Some("Contact simulation inconclusive. No output speed established.\n".into());
        }
        status @ ("consistent" | "mismatch") => status,
        _ => return None,
    };
    let rpm = data["input_rpm"].as_f64().filter(|v| *v != 0.0)?;
    let turns = data["input_turns"].as_f64().filter(|v| *v > 0.0)?;
    let outputs = data["outputs"].as_array()?;
    if !(1..=8).contains(&outputs.len()) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut ranked = Vec::new();
    let mut has_ripple = false;
    for target in outputs {
        let part = target["part"].as_str()?;
        if !crate::util::is_model_name(part)
            || !result.parts.iter().any(|p| p.name == part)
            || !seen.insert(part)
        {
            return None;
        }
        let nominal = target["expected_rpm"].as_f64().filter(|v| *v != 0.0)?;
        let simulated = target["simulated_rpm"].as_f64()?;
        let error = target["relative_error"].as_f64().filter(|v| *v >= 0.0)?;
        let stalled = target["stalled_fraction"]
            .as_f64()
            .filter(|v| (0.0..=1.0).contains(v))?;
        let mut ripple = String::new();
        if let (Some(angle), Some(pitches)) = (
            target["travel_ripple_deg"].as_f64(),
            target["travel_ripple_pitches"].as_f64(),
        ) && angle >= 0.0
            && pitches >= 0.0
        {
            has_ripple = true;
            ripple = format!(
                " Ripple {} degrees ({} tooth pitches).",
                compact(angle),
                compact(pitches)
            );
            if let Some(delta) = target["ripple_step_delta_deg"]
                .as_f64()
                .filter(|n| *n >= 0.0)
            {
                ripple.push_str(&format!(
                    " Time-step difference {} degrees.",
                    compact(delta)
                ));
            }
        }
        ranked.push((error.max(stalled), stalled, format!(
            "  {part}: nominal {nominal:?} rpm, simulated {simulated:?} rpm, relative error {error:?}, stalled fraction {stalled:?}.{ripple}\n"
        )));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)));
    let lines = ranked.into_iter().map(|(_, _, line)| line).collect();
    let assumed = if data["assumed_speed"] == true {
        "assumed "
    } else {
        ""
    };
    let mut scope = String::from("Fixed-axis sections only. Full-rig speed unverified.");
    if has_ripple {
        scope.push_str(" Travel ripple measures peak-to-peak deviation from uniform travel at each output's mean speed over the second input turn.");
    }
    if data["projected_bevel"] == true {
        scope.push_str(" Bevel faces projected from a single section.");
    }
    if data["assumed_coupling"] == true {
        scope.push_str(" Shared shaft coupling assumed.");
    }
    if let Some(probes) = data["solid_contacts"].as_array()
        && (1..=3).contains(&probes.len())
        && probes.iter().all(|p| p["confirmed"] == true)
    {
        scope.push_str(" One solid contact pose checked per mesh.");
    }
    Some(format!(
        "Contact simulation {status} at {assumed}{rpm:?} rpm input over {turns:?} turns. {scope}\n{}",
        bounded_lines(lines, 740)
    ))
}

pub(super) fn priority(status: CheckStatus) -> u8 {
    match status {
        CheckStatus::Fail => 0,
        CheckStatus::Warn => 1,
        CheckStatus::Skipped => 2,
        CheckStatus::Pass => 3,
    }
}

/// State the nominal plug separately from measurements on the socket.
/// A seated fit does not imply it can slide in from either side.
fn socket_evidence(measures: &mut Vec<String>, d: &Value, result: &EngineResult) {
    if let Some([host]) = d["parts"].as_array().map(Vec::as_slice)
        && let Some(name) = host.as_str()
        && crate::util::is_model_name(name)
        && result.parts.iter().any(|p| p.name == name)
    {
        measures.push(format!("host={name}"));
    }
    if let (Some(axis @ ("x" | "y" | "z")), Some(neg), Some(pos)) = (
        d["axis"].as_str(),
        d["entry_negative_clear"].as_bool(),
        d["entry_positive_clear"].as_bool(),
    ) {
        let state = |free| if free { "clear" } else { "blocked" };
        measures.push(format!(
            "straight entry through host only from -{axis} {} / +{axis} {}",
            state(neg),
            state(pos)
        ));
    }
    if let Some([x, y, z]) = d["center"].as_array().map(Vec::as_slice)
        && let (Some(x), Some(y), Some(z)) = (x.as_f64(), y.as_f64(), z.as_f64())
    {
        measures.push(format!(
            "declared_center_mm=[{},{},{}]",
            compact(x),
            compact(y),
            compact(z)
        ));
    }
    for (key, label) in [
        ("diameter", "plug_diameter_mm"),
        ("flat", "axis_to_flat_mm"),
        ("flat_angle_deg", "flat_angle_deg"),
        ("length", "span_mm"),
        ("min_gap", "min_gap_mm"),
        ("max_gap", "max_gap_mm"),
        ("max_play_deg", "max_play_deg"),
    ] {
        if let Some(value) = d[key].as_f64() {
            measures.push(format!("declared_{label}={}", compact(value)));
        }
    }
}

/// Successful checks normally collapse to a count. Keep the measured geometry
/// for mating features, regardless of verdict, without quoting script messages.
pub(super) fn mechanical_text(out: &mut String, result: &EngineResult) {
    let mut rows = String::new();
    let mut checks: Vec<_> = result
        .checks
        .iter()
        .filter(|c| c.id == "contract")
        .collect();
    checks.sort_by_key(|row| priority(row.status));
    for row in checks {
        let d = &row.data;
        let Some(kind @ ("d_shaft" | "thread_pair")) = d["requirement_kind"].as_str() else {
            continue;
        };
        let fields: &[&str] = if kind == "d_shaft" {
            &[
                "sections",
                "samples",
                "min_gap_mm",
                "max_gap_mm",
                "plug_overlap_mm3",
                "play_negative_deg",
                "play_positive_deg",
            ]
        } else {
            &[
                "starts",
                "lead_mm",
                "poses",
                "travel_mm",
                "rotation_deg",
                "helix_error_mm",
                "min_gap_mm",
                "max_pose_min_gap_mm",
            ]
        };
        let mut measures = Vec::new();
        if let Some(axis @ ("x" | "y" | "z")) = d["axis"].as_str() {
            measures.push(format!("axis={axis}"));
        }
        if kind == "thread_pair"
            && let Some(hand @ ("left" | "right")) = d["hand"].as_str()
        {
            measures.push(format!("hand={hand}"));
        }
        for &key in fields {
            if let Some(value) = d[key].as_f64() {
                measures.push(format!("{key}={value}"));
            }
        }
        if kind == "d_shaft" {
            socket_evidence(&mut measures, d, result);
        } else {
            // The sampled crest overlap is radial. The axial window is selected
            // by the designer and says nothing about regions outside that span.
            for (key, label) in [
                ("min_engagement_mm", "min_radial_engagement_mm"),
                ("length", "declared_axial_check_span_mm"),
                ("pitch", "declared_pitch_mm"),
            ] {
                if let Some(value) = d[key].as_f64() {
                    measures.push(format!("{label}={value}"));
                }
            }
        }
        if !measures.is_empty() {
            let requirement = super::quoted_to(d["requirement"].as_str().unwrap_or_default(), 64);
            rows.push_str(&format!(
                "- {kind} {requirement} ({:?}): {}\n",
                row.status,
                measures.join(", ")
            ));
        }
    }
    if !rows.is_empty() {
        out.push_str("Sampled mechanical checks. Compare gaps, play, engagement and travel to the requested fit. Sampling cannot establish continuous motion, torque capacity or printed fit.\n");
        out.push_str(&bounded_lines(rows, 950));
    }
}
