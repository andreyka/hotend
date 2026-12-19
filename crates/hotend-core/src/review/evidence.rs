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

fn pair(result: &EngineResult, parts: &Value) -> Option<String> {
    let [a, b] = parts.as_array()?.as_slice() else {
        return None;
    };
    let (a, b) = (a.as_str()?, b.as_str()?);
    (a != b
        && [a, b].iter().all(|name| {
            crate::util::is_model_name(name) && result.parts.iter().any(|p| p.name == *name)
        }))
    .then(|| format!("{a} relative to {b}"))
}

/// A measured bound comes from a locked follower, independently of a
/// successful synchronized path or consistent contact simulation.
fn shaft_summary(data: &Value) -> Option<String> {
    if data["method"] != "locked_shaft_v1" {
        return None;
    }
    let limit = data["max_play_deg"]
        .as_f64()
        .filter(|x| *x > 0.0 && *x <= 180.0)?;
    let limit_text = compact(limit);
    Some(match data["status"].as_str()? {
        "blocked" => {
            let bounds = &data["play_upper_by_direction_deg"];
            let angle = |side: &str| bounds[side].as_f64().filter(|x| *x > 0.0 && *x <= limit);
            format!(
                "locked-follower interference at -{} and +{} degrees bounds angular play",
                compact(angle("negative")?),
                compact(angle("positive")?)
            )
        }
        "free_at_samples" => format!("no interference at samples through +/-{limit_text} degrees"),
        "one_sided" => format!("only one side blocked at samples through +/-{limit_text} degrees"),
        "separated" => "axially separated, check external coupling".into(),
        "clash" => "initial overlap".into(),
        "inconclusive" => "shaft engagement unresolved".into(),
        _ => return None,
    })
}

fn interface_line(result: &EngineResult, row: &CheckResult) -> Option<String> {
    let data = &row.data;
    let names = pair(result, &data["parts"])?;
    let behavior = match data["behavior"].as_str()? {
        name @ ("drive" | "free_rotation" | "slide" | "seat" | "retention") => name,
        _ => return None,
    };
    let (source, d) = if row.id == "fit_pairs" {
        ("advisory", &data["measurement"])
    } else {
        ("interface", data)
    };
    let outcome = match data["met"].as_bool() {
        Some(true) => "met",
        Some(false) => "unmet",
        None => "unverified",
    };
    let mut line = format!("- {source} {behavior} ({outcome}), {names}");
    if let Some(axis @ ("x" | "y" | "z")) = d["axis"].as_str() {
        line.push_str(&format!(", axis={axis}"));
    }
    for key in [
        "max_play_deg",
        "min_engagement_mm",
        "engagement_mm",
        "first_contact_deg",
        "swept_min_gap_mm",
        "travel_mm",
        "samples",
        "smallest_gap_mm",
        "largest_gap_mm",
        "gap_mm",
        "actual_gap_mm",
        "tolerance_mm",
        "overlap_mm3",
        "min_gap_mm",
        "max_gap_mm",
    ] {
        if (key == "tolerance_mm" && behavior != "seat")
            || (matches!(key, "min_gap_mm" | "max_gap_mm")
                && !matches!(behavior, "free_rotation" | "slide"))
        {
            continue;
        }
        if let Some(n) = d[key].as_f64() {
            line.push_str(&format!(", {key}={}", compact(n)));
        }
    }
    for name in [
        "radial_gap",
        "side_gap",
        "engagement",
        "axial_play",
        "shoulder_overlap",
        "floor",
        "seat_depth",
        "flush",
    ] {
        let interval = |v: &Value| {
            let [min, max] = v.as_array()?.as_slice() else {
                return None;
            };
            let (lo, hi) = (min.as_f64()?, max.as_f64()?);
            (lo <= hi).then(|| format!("{} to {}", compact(lo), compact(hi)))
        };
        let target = interval(&d["profile_targets_mm"][name]);
        if let Some(measured) = interval(&d["profile_mm"][name]) {
            line.push_str(&format!(", {name} {measured} mm"));
        } else if target.is_some() {
            line.push_str(&format!(", {name} unknown"));
        } else {
            continue;
        }
        if let Some(bounds) = target {
            line.push_str(&format!(" (target {bounds} mm)"));
        }
    }
    if let Some(sweep @ ("clear" | "blocked" | "unresolved")) = d["sweep"].as_str() {
        line.push_str(&format!(", linear sweep {sweep}"));
    }
    if let (Some(axis @ ("x" | "y" | "z")), Some(low), Some(high)) = (
        d["side_axis"].as_str(),
        d["min_side_play_mm"].as_f64(),
        d["max_side_play_mm"].as_f64(),
    ) {
        line.push_str(&format!(
            ", {axis} side play target {}–{} mm",
            compact(low),
            compact(high)
        ));
        if let Some(rows) = d["side_tests"].as_array() {
            let stops = rows.iter().filter(|r| r["stop_witnessed"] == true).count();
            line.push_str(&format!(", {stops}/{} stops witnessed", rows.len()));
            if let Some(miss) = rows
                .iter()
                .find(|r| r["minimum_clear"] == false || r["stop_witnessed"] == false)
                && let (Some(station), Some(sign)) =
                    (miss["station_mm"].as_f64(), miss["sign"].as_i64())
            {
                let side = if sign < 0 { "-" } else { "+" };
                let why = if miss["minimum_clear"] == false {
                    "too tight"
                } else {
                    "too loose"
                };
                line.push_str(&format!(", {side}{axis} {why} at {} mm", compact(station)));
            }
        }
    }
    if let Some(n) = d["first_obstruction"].as_f64() {
        let unit = if behavior == "free_rotation" {
            "deg"
        } else {
            "mm"
        };
        line.push_str(&format!(", obstruction at {} {unit}", compact(n)));
    }
    if behavior == "drive"
        && let Some(probe) = shaft_summary(&d["engagement"])
    {
        line.push_str(&format!(", {probe}"));
    }
    Some(line)
}

/// Successful checks normally collapse to a count. Keep the measured geometry
/// for mating features, regardless of verdict, without quoting script messages.
pub(super) fn mechanical_text(out: &mut String, result: &EngineResult) {
    let mut rows = String::new();
    let mut checks: Vec<_> = result
        .checks
        .iter()
        .filter(|c| {
            matches!(c.id.as_str(), "contract" | "motion")
                || (c.id == "fit_pairs" && c.data["kind"] == "functional_probe")
        })
        .collect();
    checks.sort_by_key(|row| priority(row.status));
    for row in checks {
        let d = &row.data;
        if row.id == "motion" {
            for link in d["links"].as_array().into_iter().flatten().take(7) {
                if link["kind"] == "shaft"
                    && let Some(names) = pair(result, &link["parts"])
                    && let Some(probe) = shaft_summary(&link["engagement"])
                {
                    rows.push_str(&format!(
                        "- Shaft {names}, {probe}. Rigid coupling assumed.\n"
                    ));
                }
            }
            continue;
        }
        if row.id == "fit_pairs" || d["requirement_kind"] == "interface" {
            if let Some(line) = interface_line(result, row) {
                rows.push_str(&line);
                rows.push('\n');
            }
            continue;
        }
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

#[cfg(test)]
#[test]
fn reviewer_distinguishes_observed_shaft_limits_from_inferred_interface_checks()
-> Result<(), serde_json::Error> {
    let mut result: EngineResult = serde_json::from_str(include_str!(
        "../../tests/fixtures/engine_result_example.json"
    ))?;
    result.parts[0].name = "pin".into();
    let mut gear = result.parts[0].clone();
    gear.name = "gear".into();
    result.parts.push(gear);
    let mut row = result.checks[0].clone();
    row.message = "PRIVATE".into();
    row.id = "motion".into();
    let proof = json!({"method":"locked_shaft_v1","status":"blocked","reason":"PRIVATE",
        "max_play_deg":5, "play_upper_by_direction_deg":{"negative":2,"positive":3}});
    row.data = json!({"links":[{"kind":"shaft","parts":["pin","gear"],"engagement":proof}]});
    result.checks = vec![row.clone()];
    row.id = "contract".into();
    row.data = json!({"kind":"requirement","requirement_kind":"interface","behavior":"slide",
        "parts":["pin","gear"],"met":true,"travel_mm":8,"smallest_gap_mm":0.2,"note":"PRIVATE",
        "profile_mm":{"side_gap":[0.18,0.25],"floor":[3,1],"PRIVATE":[1,2]},
        "profile_targets_mm":{"side_gap":[0.15,0.3],"PRIVATE":[3,4]}});
    result.checks.push(row.clone());
    row.id = "fit_pairs".into();
    row.data = json!({"kind":"functional_probe","behavior":"free_rotation","parts":["pin","gear"],
        "met":false,"measurement":{"first_obstruction":22.5,"axis":"PRIVATE"}});
    result.checks.push(row);
    let mut out = String::new();
    mechanical_text(&mut out, &result);
    assert!(out.contains("pin relative to gear"));
    assert!(out.contains("-2 and +3 degrees"));
    assert!(out.contains("Rigid coupling assumed"));
    assert!(
        out.contains("side_gap 0.18 to 0.25 mm (target 0.15 to 0.3 mm)"),
        "{out}"
    );
    assert!(!out.contains("floor 3"));
    assert!(out.contains("interface slide (met)") && out.contains("smallest_gap_mm=0.2"));
    assert!(out.contains("advisory free_rotation (unmet)") && out.contains("22.5 deg"));
    assert!(!out.contains("PRIVATE"));
    result.checks[0].data["links"][0]["engagement"]["play_upper_by_direction_deg"]["positive"] =
        json!(6);
    result.checks[1].data["parts"][0] = json!("unknown");
    result.checks[2].data["behavior"] = json!("PRIVATE");
    out.clear();
    mechanical_text(&mut out, &result);
    assert!(out.is_empty());
    Ok(())
}
