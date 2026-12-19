//! Pick a specialist question independently of the model and bind any
//! correction to ONE witnessed miss on the immutable input version.
use super::{CheckResult, EngineResult, Finding, quoted_to};
use crate::engine::CheckStatus;
use serde::Deserialize;
use serde_json::Value;

// Share the existing input budget with the maker's words and independent
// geometry report. Limit the space spent on labels, never split a measurement.
const MEASUREMENT_ROOM: usize = super::MAX_INPUT_TEXT / 6;

pub(crate) const INSTRUCTIONS: &str = include_str!("selective_prompt.txt");

pub(crate) fn visual_goal(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
        matches!(
            word.to_ascii_lowercase().as_str(),
            "silhouette"
                | "likeness"
                | "aesthetic"
                | "sculpture"
                | "figurine"
                | "decorative"
                | "ornamental"
                | "logo"
                | "portrait"
                | "symmetry"
        )
    })
}

fn inferred(c: &CheckResult) -> bool {
    c.id == "fit_pairs" && c.data["kind"] == "functional_probe"
}

fn requirement(c: &CheckResult) -> bool {
    c.id == "contract" && c.data["kind"] == "requirement"
}

fn checkable(c: &CheckResult) -> bool {
    let d = &c.data;
    if d["could_not_run"] == true || d["not_checkable"] == true || d["met"] != false {
        return false;
    }
    if inferred(c) {
        return d["actionable"] == true
            && working_axis(d).is_some()
            && (d["behavior"] == "free_rotation"
                || d["behavior"] == "drive"
                    && d["measurement"]["max_play_deg"]
                        .as_f64()
                        .is_some_and(|v| v > 0.));
    }
    requirement(c)
        && d["target_sha256"].as_str().is_some_and(|s| !s.is_empty())
        && match d["requirement_kind"].as_str() {
            Some(
                "interface" | "d_shaft" | "thread_pair" | "position" | "offset" | "through_bore"
                | "outer_max" | "cavity_min" | "cylinder_min",
            ) => true,
            Some("dimension") => d["actual"].is_number() && d["axis"].is_string(),
            _ => false,
        }
}

fn tests(result: &EngineResult) -> impl Iterator<Item = &CheckResult> {
    result
        .checks
        .iter()
        .filter(|r| checkable(r))
        .scan(MEASUREMENT_ROOM, |room, row| {
            // The same iterator feeds the prompt, parser and correction gate.
            // Leave room for the label, punctuation and newline on each row.
            *room = room.checked_sub(quoted_to(&row.message, 300).chars().count() + 20)?;
            Some(row)
        })
}

/// Ordinary print holds and missing optional measurements do not buy a review.
pub(crate) fn reason(result: &EngineResult, visual: bool) -> Option<&'static str> {
    if tests(result).next().is_some() {
        return Some("measured contradiction");
    }
    if visual {
        return Some("visual intent");
    }
    if result.checks.iter().any(|c| {
        (requirement(c) || inferred(c))
            && (c.data["met"] != true || c.data["could_not_run"] == true)
    }) {
        return Some("unresolved property");
    }
    let mut joint = false;
    for c in &result.checks {
        let d = &c.data;
        if (c.id == "motion" && matches!(c.status, CheckStatus::Warn | CheckStatus::Pass))
            || (c.id == "reference_fit" && d["path_clear"] == false)
        {
            return Some("motion or access");
        }
        joint |= inferred(c)
            || (requirement(c)
                && matches!(
                    d["requirement_kind"].as_str(),
                    Some("interface" | "d_shaft" | "thread_pair" | "fit" | "reference_fit")
                ))
            || (c.id == "fit_pairs"
                && matches!(d["kind"].as_str(), Some("pair" | "joint" | "assembly"))
                && c.status == CheckStatus::Pass);
    }
    if result.parts.len() >= 3 || (result.parts.len() == 2 && !joint) {
        return Some("assembly relationships");
    }
    if result.use_brief.as_ref().is_some_and(|b| {
        b.needs
            .iter()
            .any(|n| matches!(n.state.as_str(), "not_met" | "question"))
            || b.characteristics.iter().any(|c| {
                matches!(
                    c.state.as_str(),
                    "not_met" | "not_declared" | "question" | "not_checked"
                ) || (c.state == "cannot_check"
                    && (b.kind != "other"
                        || !result.checks.iter().any(|r| requirement(r) || inferred(r))))
            })
    }) {
        return Some("unverified use");
    }
    None
}

/// Do not let a silent reviewer hide a failure already known to the engine.
/// The summary belongs to the maker and is never sent to a provider.
pub(crate) fn unresolved(result: &EngineResult) -> impl Iterator<Item = String> + '_ {
    result
        .checks
        .iter()
        .filter(|c| {
            (requirement(c) || inferred(c))
                && c.data["met"] == false
                && c.data["could_not_run"] != true
                && c.data["not_checkable"] != true
        })
        .map(|c| {
            format!(
                "Still unmet on this version — {}",
                quoted_to(&c.message, 300)
            )
        })
}

/// Trusted labels live outside quoted model data. Only the core assigns them.
pub(crate) fn input(result: &EngineResult, text: String) -> String {
    // Bind both the selective instructions and labels in the version input hash.
    let digest = crate::util::sha256_hex(INSTRUCTIONS.as_bytes());
    super::bounded_lines(
        format!("Selective protocol {digest}\n{}{text}", evidence(result)),
        super::MAX_INPUT_TEXT,
    )
}

fn evidence(result: &EngineResult) -> String {
    let mut text = String::from("Hotend measurements eligible for retesting on this revision\n");
    let mut any = false;
    for (i, row) in tests(result).enumerate() {
        any = true;
        text.push_str(&format!(
            "test:{} {}\n",
            i + 1,
            quoted_to(&row.message, 300)
        ));
    }
    if !any {
        text.push_str("No witnessed mismatch. Report concerns and the missing test only.\n");
    }
    text
}

pub(crate) fn labels(result: &EngineResult) -> impl Iterator<Item = String> + '_ {
    tests(result)
        .enumerate()
        .map(|(n, _)| format!("test:{}", n + 1))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Target {
    pub(crate) version: u32,
    slot: usize,
    pub(crate) inferred: bool,
}

pub(crate) fn select(
    version: u32,
    result: &EngineResult,
    findings: &[Finding],
) -> Option<(Target, usize)> {
    findings.iter().enumerate().find_map(|(i, f)| {
        if f.kind != "contradiction" || f.again.is_some() {
            return None;
        }
        let label = f.place.as_ref()?;
        let slot = labels(result).position(|s| &s == label)?;
        Some((
            Target {
                version,
                slot,
                inferred: inferred(tests(result).nth(slot)?),
            },
            i,
        ))
    })
}

/// The line and physical roles matter even if a correction replaces a
/// cylindrical journal with a keyed or rectangular shaft.
#[derive(Deserialize)]
struct WorkingAxis<'a> {
    pin: &'a str,
    socket: &'a str,
    axis: &'a str,
    center: [f64; 3],
}

impl WorkingAxis<'_> {
    fn same_as(&self, next: &Self) -> bool {
        self.pin == next.pin
            && self.socket == next.socket
            && self.axis == next.axis
            // The midpoint can move along the axis as engagement changes.
            && ["x", "y", "z"].iter().enumerate().all(|(i, name)| {
                self.axis == *name || (self.center[i] - next.center[i]).abs() <= 0.0001
            })
    }

    fn instruction(&self) -> String {
        let [x, y, z] = self.center;
        format!(
            "Keep the joint between shaft {} and socket {} on the same {} axis through ({x}, {y}, {z}) mm. ",
            quoted_to(self.pin, 64),
            quoted_to(self.socket, 64),
            self.axis
        )
    }
}

/// A declaration alone (including an explicit origin) cannot replace the
/// observed working line. Require a single measurement on the named pair.
fn working_axis(data: &Value) -> Option<WorkingAxis<'_>> {
    let measurement = if data["kind"] == "functional_probe" {
        &data["measurement"]
    } else {
        data
    };
    let observed = match (&measurement["journal"], &measurement["rotation_axis"]) {
        (joint @ Value::Object(_), Value::Null) | (Value::Null, joint @ Value::Object(_)) => joint,
        _ => return None,
    };
    let line = WorkingAxis::deserialize(observed).ok()?;
    let names = data["parts"].as_array()?;
    (matches!(line.axis, "x" | "y" | "z")
        && line.axis == measurement["axis"]
        && names.len() == 2
        && line.pin != line.socket
        && [line.pin, line.socket]
            .into_iter()
            .all(|role| !role.is_empty() && names.iter().any(|name| name == role)))
    .then_some(line)
}

/// A guessed requirement may stay a warning whether it fails or becomes
/// impossible to test. Keep its actual measurement across automatic repairs.
/// For an interface the target hash alone does not locate an inferred axis.
fn retains_measurement(old: &CheckResult, row: &CheckResult) -> bool {
    let (a, b) = (&old.data, &row.data);
    if !requirement(old) || !a["met"].is_boolean() {
        return true;
    }
    b["met"].is_boolean()
        && b["could_not_run"] != true
        && b["not_checkable"] != true
        && matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
        && (a["requirement_kind"] != "interface"
            || working_axis(a)
                .is_none_or(|axis| working_axis(b).is_some_and(|now| axis.same_as(&now))))
}

/// A correction must keep every measured requirement independently of
/// which discrepancy was chosen. Read-only intermediate trials can still fail.
pub(crate) fn lost_measurement(before: &EngineResult, after: &EngineResult) -> bool {
    before.checks.iter().any(|old| {
        requirement(old)
            && old.data["met"].is_boolean()
            && !after.checks.iter().any(|new| same_requirement(old, new))
    })
}

fn proof_index(old: &CheckResult, after: &EngineResult) -> Option<usize> {
    let a = &old.data;
    let previous = &a["measurement"];
    let axis = working_axis(a)?;
    after.checks.iter().position(|row| {
        let b = &row.data;
        if b["met"] != true
            || b["could_not_run"] == true
            || a["behavior"] != b["behavior"]
            || b["not_checkable"] == true
            || !matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
        {
            return false;
        }
        let fresh = if inferred(row) {
            &b["measurement"]
        } else if requirement(row) && b["requirement_kind"] == "interface" {
            b
        } else {
            return false;
        };
        working_axis(b).is_some_and(|now| axis.same_as(&now))
            && (a["behavior"] == "free_rotation"
                || (a["behavior"] == "drive"
                    && previous["max_play_deg"]
                        .as_f64()
                        .zip(fresh["max_play_deg"].as_f64())
                        .is_some_and(|(old, new)| new > 0. && new <= old)))
    })
}

/// Re-evaluate inferred behavior in a correction, while allowing a different
/// construction or an explicit requirement that demonstrates the same claim.
pub(crate) fn lost_probe(before: &EngineResult, after: &EngineResult) -> bool {
    before.checks.iter().any(|c| {
        inferred(c)
            && c.data["met"] == true
            && working_axis(&c.data).is_some()
            && proof_index(c, after).is_none()
    })
}

impl Target {
    pub(crate) fn instruction(self, before: &EngineResult) -> String {
        let Some(check) = tests(before).nth(self.slot) else {
            return String::new();
        };
        let joint = working_axis(&check.data)
            .map(|line| line.instruction())
            .unwrap_or_default();
        format!(
            "\nHotend selected test:{} on version {}. Original measurement {}. \
            {joint}Use plan_design or compare_designs for read-only alternatives. Repair only this \
            discrepancy if the maker's intent supports it. Preserve every measured target and \
            prior pass. Only one corrected version may be saved. If uncertain, leave it unchanged.\n",
            self.slot + 1,
            self.version,
            quoted_to(&check.message, 400)
        )
    }

    // An unchanged failed requirement is useful for computing the next probe,
    // but must never count as a solution. Inferred pairs lack a linked slider.
    pub(crate) fn pending(self, before: &EngineResult, after: &EngineResult) -> Option<String> {
        let old = tests(before).nth(self.slot)?;
        if !requirement(old) || crate::review_cycle::regression(before, after).is_some() {
            return None;
        }
        let row = after
            .checks
            .iter()
            .find(|c| checkable(c) && same_requirement(old, c))?;
        Some(row.data["requirement"].as_str()?.to_owned())
    }

    // Bind STEP replay to the very row that proved the correction, even when
    // the new design has another passing joint or declares this one explicitly.
    pub(crate) fn bind_replay(self, before: &EngineResult, after: &mut EngineResult) -> bool {
        let Some(index) = tests(before)
            .nth(self.slot)
            .and_then(|old| proof_index(old, after))
        else {
            return false;
        };
        let row = &mut after.checks[index];
        if requirement(row) {
            return true; // All declared interfaces already undergo STEP readback.
        }
        if !row.data["replay"].is_object() {
            return false;
        }
        row.data["review_replay"] = serde_json::json!(true);
        true
    }

    pub(crate) fn improved(self, before: &EngineResult, after: &EngineResult) -> bool {
        let Some(old) = tests(before).nth(self.slot) else {
            return false;
        };
        if inferred(old) {
            return proof_index(old, after).is_some();
        }
        after.checks.iter().any(|r| {
            same_requirement(old, r)
                && r.data["met"] == true
                && r.data["could_not_run"] != true
                && r.data["not_checkable"] != true
                && matches!(r.status, CheckStatus::Pass | CheckStatus::Warn)
        })
    }
}

fn same_requirement(old: &CheckResult, row: &CheckResult) -> bool {
    let (a, b) = (&old.data, &row.data);
    requirement(row)
        && retains_measurement(old, row)
        && old.part == row.part
        && a["requirement_kind"] == b["requirement_kind"]
        && a["requirement"] == b["requirement"]
        && a["target_sha256"] == b["target_sha256"]
        && a["parts"] == b["parts"]
        && a["provenance"] == b["provenance"]
}

#[cfg(test)]
mod unit {
    #![allow(clippy::expect_used)]
    use super::*;
    use serde_json::json;

    fn build(met: Value) -> EngineResult {
        serde_json::from_value(json!({"protocol":0,"op":"build","status":"ok","checks":[
          {"id":"contract","part":"arm","status":"warn","severity":"error","message":"Height",
           "data":{"kind":"requirement","requirement":"height","requirement_kind":"dimension",
                   "axis":"z","actual":7,"parts":["arm"],"provenance":"guessed","met":met,"target_sha256":"stable"}}
        ]})).expect("well-formed example")
    }

    fn probe(met: bool) -> EngineResult {
        let mut r = build(json!(met));
        r.checks[0].id = "fit_pairs".into();
        r.checks[0].part = None;
        r.checks[0].data = json!({"kind":"functional_probe","behavior":"drive","met":met,
            "parts":["pin","gear"],"actionable":!met,
            "measurement":{"axis":"x","max_play_deg":5,"journal":{"axis":"x","pin":"pin","socket":"gear","center":[1,2,3]}}});
        r
    }

    fn finding(kind: &str, label: &str) -> Finding {
        Finding {
            kind: kind.into(),
            place: Some(label.into()),
            row: "general".into(),
            doubt: "test:1".into(),
            why: "test:1".into(),
            again: None,
        }
    }

    #[test]
    fn specialist_is_called_for_visual_or_missing_evidence_not_normal_passes() {
        let mut verified = build(json!(true));
        assert_eq!(reason(&verified, false), None);
        assert_eq!(reason(&verified, true), Some("visual intent"));
        assert_eq!(
            reason(&build(Value::Null), false),
            Some("unresolved property")
        );
        assert_eq!(reason(&probe(false), false), Some("measured contradiction"));
        assert!(visual_goal("Match the silhouette."));
        assert!(!visual_goal("make a spacer"));
        let mut hold = verified.checks[0].clone();
        hold.id = "fits_build_volume".into();
        hold.status = CheckStatus::Fail;
        hold.data = Value::Null;
        verified.checks.push(hold);
        assert_eq!(reason(&verified, false), None);
    }

    #[test]
    fn test_token_cannot_authorize_a_guess_or_an_unverified_claim() {
        let bad = build(json!(false));
        let ok = build(json!(true));
        let issue = finding("contradiction", "test:1");
        let (target, i) = select(7, &bad, std::slice::from_ref(&issue)).expect("measured");
        assert_eq!((target.version, i), (7, 0));
        assert!(target.improved(&bad, &ok));
        assert!(!target.improved(&bad, &bad));
        assert!(!target.improved(&bad, &build(Value::Null)));
        for key in [
            "requirement",
            "requirement_kind",
            "target_sha256",
            "parts",
            "provenance",
        ] {
            let mut changed = ok.clone();
            changed.checks[0].data[key] = json!("new");
            assert!(!target.improved(&bad, &changed));
        }
        for row in [
            finding("risk", "test:1"),
            finding("unproven", "test:1"),
            finding("contradiction", "test:2"),
            finding("contradiction", "top"),
        ] {
            assert!(select(7, &bad, &[row]).is_none());
        }
        for r in [ok, build(Value::Null)] {
            assert!(select(7, &r, std::slice::from_ref(&issue)).is_none());
        }
        let mut untrusted = bad;
        untrusted.checks[0].data["could_not_run"] = json!(true);
        assert!(select(7, &untrusted, &[issue]).is_none());
    }

    #[test]
    fn replay_follows_the_selected_joint_and_never_the_first_success() {
        let bad = probe(false);
        let (target, _) = select(2, &bad, &[finding("contradiction", "test:1")]).expect("drive");
        let mut fixed = probe(true);
        let mut other = fixed.checks[0].clone();
        other.data["parts"] = json!(["different", "pair"]);
        other.data["replay"] = json!({});
        fixed.checks.insert(0, other);
        assert!(!target.bind_replay(&bad, &mut fixed));
        fixed.checks[1].data["replay"] = json!({"requirement":"drive"});
        assert!(target.bind_replay(&bad, &mut fixed));
        assert!(fixed.checks[0].data.get("review_replay").is_none());
        assert_eq!(fixed.checks[1].data["review_replay"], true);
    }

    #[test]
    fn all_visible_labels_are_eligible_and_unshown_labels_are_rejected() {
        let mut many = build(json!(false));
        many.checks = vec![many.checks[0].clone(); 128];
        let offered = labels(&many).count();
        assert!(offered > 6 && offered < 128);
        let text = input(&many, "maker's design".into());
        assert!(text.contains(&format!("test:{offered} ")));
        let excluded = format!("test:{}", offered + 1);
        assert!(!text.contains(&excluded));
        assert!(select(1, &many, &[finding("contradiction", &excluded)]).is_none());
        assert_eq!(unresolved(&many).count(), 128);
    }

    #[test]
    fn retest_follows_the_observed_axis_across_changes_of_shaft_profile() {
        let mut square = probe(false);
        let data = &mut square.checks[0].data["measurement"];
        data["rotation_axis"] = data["journal"].take();
        let issue = finding("contradiction", "test:1");
        let (target, _) = select(3, &square, std::slice::from_ref(&issue)).expect("square shaft");
        let instruction = target.instruction(&square);
        assert!(instruction.contains("shaft \"pin\" and socket \"gear\""));
        assert!(instruction.contains("x axis through (1, 2, 3) mm"));
        let keyed = probe(true);
        assert!(target.improved(&square, &keyed));
        let mut fixed = square.clone();
        fixed.checks[0].data["met"] = json!(true);
        fixed.checks[0].data["actionable"] = json!(false);
        // An axial change in engagement keeps the line of rotation.
        fixed.checks[0].data["measurement"]["rotation_axis"]["center"][0] = json!(8);
        assert!(target.improved(&square, &fixed));
        assert!(!lost_probe(&fixed, &keyed));
        let mut moved = fixed.clone();
        moved.checks[0].data["measurement"]["rotation_axis"]["center"][1] = json!(8);
        assert!(!target.improved(&square, &moved));
        assert!(lost_probe(&fixed, &moved));
        for (key, value) in [
            ("pin", json!("other")),
            ("socket", json!("pin")),
            ("axis", json!("y")),
            ("center", json!([null, 2, 3])),
        ] {
            let mut broken = square.clone();
            broken.checks[0].data["measurement"]["rotation_axis"][key] = value;
            assert!(select(3, &broken, std::slice::from_ref(&issue)).is_none());
        }
    }

    #[test]
    fn failed_extent_probes_can_guide_a_study_but_cannot_be_accepted_as_repairs() {
        let mut low = build(json!(false));
        low.checks[0].status = CheckStatus::Fail;
        let mut high = low.clone();
        high.checks[0].data["actual"] = json!(11);
        assert!(crate::review_cycle::lost_evidence(&low, &high, true).is_none());
        assert!(crate::review_cycle::regression(&low, &high).is_some());
    }

    #[test]
    fn a_repair_must_keep_the_actual_joint_and_other_measured_requirements() {
        let mut old = build(json!(false));
        let mut drive = old.checks[0].clone();
        drive.part = None;
        drive.data = json!({"kind":"requirement","requirement_kind":"interface",
            "requirement":"coupling","parts":["gear","pin"],"behavior":"drive",
            "target_sha256":"unchanged","met":true,"axis":"z","max_play_deg":4,
            "rotation_axis":{"axis":"z","pin":"pin","socket":"gear","center":[1,2,3]}});
        old.checks.push(drive);
        let mut repaired = old.clone();
        repaired.checks[0].data["met"] = json!(true);
        assert!(crate::review_cycle::regression(&old, &repaired).is_none());
        let mut moved = repaired.clone();
        moved.checks[1].data["rotation_axis"]["center"] = json!([10, 2, 3]);
        assert!(crate::review_cycle::regression(&old, &moved).is_some());
        let mut hidden = old.clone();
        hidden.checks[0].data["met"] = Value::Null;
        hidden.checks[0].data["not_checkable"] = json!(true);
        assert!(crate::review_cycle::regression(&old, &hidden).is_some());
        assert!(crate::review_cycle::regression(&hidden, &repaired).is_none());
    }

    #[test]
    fn original_drive_must_be_proven_on_the_same_joint_without_loosening_it() {
        let old = probe(true);
        let bad = probe(false);
        let (target, _) =
            select(2, &bad, &[finding("contradiction", "test:1")]).expect("a witnessed miss");
        assert!(target.improved(&bad, &old));
        assert!(!lost_probe(&old, &old));
        for key in ["axis", "max_play_deg", "journal", "parts", "behavior"] {
            let mut changed = old.clone();
            let row = &mut changed.checks[0].data;
            match key {
                "axis" => row["measurement"][key] = json!("y"),
                "max_play_deg" => row["measurement"][key] = json!(20),
                "journal" => row["measurement"][key] = Value::Null,
                "parts" => row[key] = json!(["pin", "spare"]),
                _ => row[key] = json!("free_rotation"),
            }
            assert!(lost_probe(&old, &changed));
            assert!(!target.improved(&bad, &changed));
        }
        let mut redirected = old.clone();
        redirected.checks[0].data["measurement"]["journal"]["center"] = json!([1, 22, 3]);
        assert!(!target.improved(&bad, &redirected));
        let mut declared = old.clone();
        let evidence = &mut declared.checks[0];
        evidence.id = "contract".into();
        evidence.data = json!({"kind":"requirement","requirement_kind":"interface",
           "behavior":"drive","parts":["gear","pin"],"axis":"x","max_play_deg":4,
           "met":true,"journal":{"axis":"x","pin":"pin","socket":"gear","center":[1,2,3]}});
        assert!(!lost_probe(&old, &declared));
        assert!(target.improved(&bad, &declared));
        let mut guessed = bad;
        guessed.checks[0].data["actionable"] = json!(false);
        assert_eq!(tests(&guessed).count(), 0);
    }
}
