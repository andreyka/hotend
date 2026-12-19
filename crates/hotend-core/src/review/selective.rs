//! Pick a specialist question independently of the model and bind any
//! correction to ONE witnessed miss on the immutable input version.
use super::{CheckResult, EngineResult, Finding, quoted_to};
use crate::engine::CheckStatus;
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
        return d["actionable"] == true && d["parts"].as_array().is_some_and(|v| v.len() == 2);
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

fn same_pair(a: &Value, b: &Value) -> bool {
    match (a.as_array(), b.as_array()) {
        (Some(a), Some(b)) if a.len() == 2 && b.len() == 2 && a[0] != a[1] => {
            a.iter().all(|p| p.is_string() && b.contains(p))
        }
        _ => false,
    }
}

fn same_journal(a: &Value, b: &Value) -> bool {
    let (Some(ax), Some(left), Some(right)) = (
        a["axis"].as_str(),
        a["center"].as_array(),
        b["center"].as_array(),
    ) else {
        return false;
    };
    matches!(ax, "x" | "y" | "z")
        && a["pin"].is_string()
        && a["socket"].is_string()
        && a["pin"] == b["pin"]
        && a["socket"] == b["socket"]
        && left.len() == 3
        && right.len() == 3
        && a["axis"] == b["axis"]
        && ["x", "y", "z"].iter().enumerate().all(|(i, name)| {
            *name == ax
                || left[i]
                    .as_f64()
                    .zip(right[i].as_f64())
                    .is_some_and(|(a, b)| (a - b).abs() <= 0.0001)
        })
}

fn proof_index(old: &CheckResult, after: &EngineResult) -> Option<usize> {
    let a = &old.data;
    let previous = &a["measurement"];
    after.checks.iter().position(|row| {
        let b = &row.data;
        if b["met"] != true
            || b["could_not_run"] == true
            || !same_pair(&a["parts"], &b["parts"])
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
        previous["axis"].is_string()
            && previous["axis"] == fresh["axis"]
            && same_journal(&previous["journal"], &fresh["journal"])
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
            && c.data["measurement"]["journal"].is_object()
            && proof_index(c, after).is_none()
    })
}

impl Target {
    pub(crate) fn instruction(self, before: &EngineResult) -> String {
        let Some(check) = tests(before).nth(self.slot) else {
            return String::new();
        };
        format!(
            "\nHotend selected test:{} on version {}. Original measurement {}. \
            Use plan_design or compare_designs for read-only alternatives. Repair only this \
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
        for key in ["requirement", "target_sha256", "parts", "provenance"] {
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
