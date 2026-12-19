//! Protect design intent using the active chat's immutable version lineage.
//! Only the maker's original text may supply a targeted change. Automatic review
//! has a separate whole-cycle rollback policy in review_cycle.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::{Modeler, ModelingError};
use crate::engine::{CheckResult, CheckStatus, EngineResult};
use crate::purpose::{quoted, quoted_to};

/// A version number is enough. The immutable result belongs to the core, and the
/// modeler reads and advances this number under the project's build lock.
#[derive(Default, Debug)]
pub(crate) struct DesignTurn {
    saved: AtomicU32,
    dimensions: dimensions::Mentions,
    pub(crate) interface_intent: Option<&'static str>,
    pub(crate) review_target: Option<crate::review::selective::Target>,
    pub(crate) export_target: Option<String>,
    directives: BTreeMap<String, Directive>,
    requests: Vec<corrections::Request>,
    protect_bore_wall: bool,
    law_edits: BTreeMap<String, LawEdit>,
}

#[derive(Debug, PartialEq)]
enum LawEdit {
    Change,
    Remove,
    Ambiguous,
}

impl DesignTurn {
    // Limit the compatibility preflight to the maker's own, unfenced text.
    // Never interpret project metadata, tool output or the review as an export target.
    pub(crate) fn target(message: &str) -> Option<String> {
        let mut prose = String::new();
        let mut fence = None;
        for line in message.lines().map(str::trim) {
            if let Some(marker) = fence {
                if line.starts_with(marker) {
                    fence = None;
                }
            } else if let Some(marker) = ["\x60\x60\x60", "~~~"]
                .into_iter()
                .find(|m| line.starts_with(m))
            {
                fence = Some(marker);
            } else if !line.starts_with('>') {
                prose.push_str(line);
                prose.push('\n');
            }
        }
        let lower = prose.to_ascii_lowercase();
        [
            "allowed builtins:",
            "allowed imports:",
            "allows imports from ",
            "builtins only:",
        ]
        .iter()
        .any(|term| lower.contains(term))
        .then_some(prose)
    }

    pub(crate) fn for_correction(
        interface_intent: Option<&'static str>,
        review_target: Option<crate::review::selective::Target>,
    ) -> Self {
        Self {
            interface_intent,
            review_target,
            ..Self::default()
        }
    }

    pub(crate) fn dimension_hint(&self, result: &EngineResult) -> Option<String> {
        self.dimensions.hint(result)
    }

    pub(crate) fn for_maker(message: &str) -> Self {
        let mut turn = Self {
            protect_bore_wall: Corrections::wall_mentioned(message),
            ..Self::default()
        };
        // Explicit locks are line-based. Corrections need an affirmative edit,
        // a measured value and an unambiguous target on the saved version.
        let mut fence = None;
        let mut conditional = false;
        let mut intent = interface_intent::Hints::default();
        for line in message.lines() {
            let trimmed = line.trim_start();
            if let Some(marker) = fence {
                if trimmed.starts_with(marker) {
                    fence = None;
                }
                continue;
            }
            fence = ["\x60\x60\x60", "~~~"]
                .into_iter()
                .find(|marker| trimmed.starts_with(marker));
            if fence.is_none() {
                turn.dimensions.observe(line);
            }
            if fence.is_none()
                && line.len() <= 128
                && let [action @ ("change" | "remove"), "law", name] =
                    line.split_whitespace().collect::<Vec<_>>().as_slice()
            {
                let edit = if *action == "change" {
                    LawEdit::Change
                } else {
                    LawEdit::Remove
                };
                turn.law_edits
                    .entry((*name).to_owned())
                    .and_modify(|d| *d = LawEdit::Ambiguous)
                    .or_insert(edit);
            }
            if fence.is_none()
                && let Some((name, directive)) = Directive::parse(line)
            {
                turn.directives
                    .entry(name)
                    .and_modify(|d| *d = Directive::Ambiguous)
                    .or_insert(directive);
            } else if fence.is_none() && !trimmed.starts_with('>') && !line.contains(['"', '\x60'])
            {
                // A sentence after "For example." is still an example.
                // Do not isolate an apparent command from a condition or
                // cancellation elsewhere in the maker's prose.
                let prose = line
                    .to_ascii_lowercase()
                    .replace("don't", "do not")
                    .replace("don\u{2019}t", "do not");
                intent.observe(&prose);
                let words = prose
                    .split(|c: char| !c.is_ascii_alphabetic())
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>();
                conditional |= words.iter().any(|word| {
                    matches!(
                        *word,
                        "if" | "unless"
                            | "example"
                            | "hypothetical"
                            | "hypothetically"
                            | "cancel"
                            | "nevermind"
                    )
                }) || words
                    .windows(2)
                    .any(|pair| matches!(pair, ["never", "mind"] | ["scratch", "that"]))
                    || words
                        .windows(3)
                        .any(|triple| matches!(triple, ["do", "not", "proceed"]))
                    || words.windows(4).any(|w| {
                        matches!(
                            w,
                            ["do", "not", "apply" | "make" | "do", "this" | "that" | "it"]
                        )
                    });
                turn.requests
                    .extend(line.split(". ").filter_map(corrections::Request::parse));
            }
        }
        if conditional {
            turn.requests.clear();
            turn.dimensions = dimensions::Mentions::default();
            // A separate line may have parsed as a set, lock or law command.
            // Neither syntax can override a withdrawal in this same message.
            turn.directives.clear();
            turn.law_edits.clear();
        } else {
            turn.interface_intent = intent.selected();
        }
        turn
    }

    /// Clarifying questions can span messages before a first successful
    /// draft. Only explicit locks carry forward. Never replay a past permission
    /// to change an existing measurement. A fresh lock supersedes an older one.
    pub(crate) fn with_pending(mut self, messages: Vec<String>) -> Self {
        for message in messages {
            for (name, old) in Self::for_maker(&message).directives {
                if !matches!(
                    old,
                    Directive::Lock { .. } | Directive::Envelope { .. } | Directive::Extent { .. }
                ) {
                    continue;
                }
                self.directives.entry(name)
                    .and_modify(|current| {
                        if let Directive::Set { value, unit } = current {
                            *current = if matches!(&old, Directive::Lock { unit: prev, .. } if prev == unit) {
                                Directive::Lock { value: *value, unit: unit.clone() }
                            } else {
                                Directive::Ambiguous
                            };
                        }
                    })
                    .or_insert(old);
            }
        }
        self
    }

    pub(super) fn baseline(&self) -> Option<u32> {
        let number = self.saved.load(Ordering::Relaxed);
        (number != 0).then_some(number)
    }

    pub(super) fn remember(&self, number: u32, result: &EngineResult) {
        // A first draft with a missed interface may be saved for diagnosis.
        // Keep its goals for retries in this turn, even before a working CAD
        // revision exists. A new maker turn starts without this draft lock.
        if result.design_eligible()
            || self.baseline().is_some()
            || requirements(result).any(|r| mechanical(r) && r.data["met"] == false)
        {
            self.saved.store(number, Ordering::Relaxed);
        }
    }
}

/// Only an explicit set_parameter may change an adjusted (non-measured) slider.
#[derive(Clone, Copy)]
pub(super) struct Edit<'a> {
    pub design: &'a DesignTurn,
    pub parameter: Option<&'a str>,
}

fn mechanical(row: &CheckResult) -> bool {
    matches!(
        row.data["requirement_kind"].as_str(),
        Some("d_shaft" | "thread_pair" | "interface")
    )
}

fn pinned(provenance: &str) -> bool {
    matches!(provenance, "measured" | "standard" | "calibrated" | "web")
}

fn requirements(result: &EngineResult) -> impl Iterator<Item = &CheckResult> {
    result
        .checks
        .iter()
        .filter(|row| row.id == "contract" && row.data["kind"] == "requirement")
}

/// A contract names its reference, but the script can rebind ctx.thing to a
/// different parameter without changing that name or even the original parameter.
/// Compare the body in its own frame. Placement, pose and pocket offsets may change.
pub(crate) fn changed_reference(before: &EngineResult, after: &EngineResult) -> Option<String> {
    let mut protected: std::collections::BTreeSet<_> = requirements(before)
        .filter(|row| pinned(row.data["provenance"].as_str().unwrap_or_default()))
        .filter_map(|row| row.data["reference"].as_str())
        .collect();
    for old in &before.components {
        // The weakest body number decides the overall provenance. An unknown
        // edge radius can make it "guessed" even when all three axes are measured.
        let inputs = old
            .sources
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys())
            .filter(|name| {
                old.body["source"]["declared"] == true
                    && before
                        .param_specs
                        .get(*name)
                        .is_some_and(|spec| pinned(&spec.provenance))
            })
            .collect::<Vec<_>>();
        if !protected.contains(old.id.as_str()) && !pinned(&old.provenance) && inputs.is_empty() {
            continue;
        }
        protected.insert(old.id.as_str());
        if !after.components.iter().any(|new| {
            old.id == new.id
                && old.size == new.size
                && old.provenance == new.provenance
                && old.body["source"]["declared"] == new.body["source"]["declared"]
                && old.body["size"] == new.body["size"]
                && old.body["provenance"] == new.body["provenance"]
                && inputs
                    .iter()
                    .all(|key| old.sources[*key] == new.sources[*key])
        }) {
            return Some(format!(
                "Keep the original device {} at {:?} mm (width, height, depth) and its measurement sources.",
                quoted(&old.id),
                old.size
            ));
        }
    }
    for old in &before.references {
        let name = old["name"].as_str().unwrap_or_default();
        if protected.contains(name)
            && !after.references.iter().any(|new| {
                ["name", "kind", "size", "source", "provenance"]
                    .iter()
                    .all(|key| old[*key] == new[*key])
            })
        {
            return Some(format!(
                "Keep the original reference {} and its measurements.",
                quoted(name)
            ));
        }
    }
    for old in &before.checks {
        let a = &old.data;
        if old.id != "reference_fit" || !matches!(old.status, CheckStatus::Pass | CheckStatus::Warn)
        {
            continue;
        }
        let name = match a["kind"].as_str() {
            Some("pocket") => &a["reference"],
            Some("component") if a["placed"] == true => &a["component"],
            Some("provenance") if a["proven"] == true => &a["component"],
            _ => continue,
        };
        let Some(name) = name.as_str().filter(|name| protected.contains(*name)) else {
            continue;
        };
        let kept = after.checks.iter().any(|next| {
            let b = &next.data;
            next.id == old.id
                && (next.status == CheckStatus::Pass
                    || (old.status == CheckStatus::Warn && next.status == CheckStatus::Warn))
                && [
                    "kind",
                    "component",
                    "reference",
                    "reference_provenance",
                    "pocket",
                    "fit_class",
                ]
                .iter()
                .all(|key| a[*key] == b[*key])
                && (a["placed"] != true || b["placed"] == true)
                && (a["proven"] != true || b["proven"] == true)
                && (a["path_clear"] != true || b["path_clear"] == true)
                && a["used_features"].as_array().is_none_or(|features| {
                    features.iter().all(|feature| {
                        b["used_features"]
                            .as_array()
                            .is_some_and(|kept| kept.contains(feature))
                    })
                })
        });
        if !kept {
            return Some(format!(
                "Keep the verified {} check for {}. Move the device or reshape its holder if necessary.",
                quoted(a["pocket"].as_str().unwrap_or("provenance")),
                quoted(name)
            ));
        }
    }
    None
}

/// Never sort axes. More width cannot compensate for a loss of depth. Only a
/// target with known monotonic semantics can replace an existing target.
fn bound(old: &Value, new: &Value, minimum: bool) -> bool {
    match (old.as_f64(), new.as_f64()) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() && a > 0.0 && b > 0.0 => {
            if minimum {
                b >= a
            } else {
                b <= a
            }
        }
        _ => false,
    }
}

/// v0.1.1 included the device name in the target digest but did not also
/// expose it on the requirement row. Allow this one-way enrichment only.
pub(crate) fn same_reference(old: &Value, new: &Value) -> bool {
    old["reference"] == new["reference"]
        || (old.get("reference").is_none()
            && old["kind"] == "requirement"
            && matches!(
                old["requirement_kind"].as_str(),
                Some("reference_fit" | "stability")
            )
            && new["reference"]
                .as_str()
                .is_some_and(|name| !name.is_empty())
            && old["target_sha256"]
                .as_str()
                .is_some_and(|hash| !hash.is_empty())
            && old["target_sha256"] == new["target_sha256"])
}

/// A larger box at the same centre contains every point of the old
/// keep-out. Retain the original part bounds too: otherwise moving the
/// solid away could leave the old box entirely outside its envelope.
fn widens_clearance(
    before: &EngineResult,
    after: &EngineResult,
    old: &CheckResult,
    next: &CheckResult,
) -> bool {
    let (a, b) = (&old.data, &next.data);
    let (Some(name), Some(center), Some(from), Some(to)) = (
        old.part.as_deref(),
        a["center"].as_array(),
        a["size"].as_array(),
        b["size"].as_array(),
    ) else {
        return false;
    };
    old.status == CheckStatus::Pass
        && next.status == CheckStatus::Pass
        && a["met"] == true
        && b["met"] == true
        && center.len() == 3
        && center.iter().all(Value::is_number)
        && a["center"] == b["center"]
        && from.len() == 3
        && to.len() == 3
        && from.iter().zip(to).all(|(x, y)| bound(x, y, true))
        && before
            .parts
            .iter()
            .find(|p| p.name == name)
            .is_some_and(|part| {
                after
                    .parts
                    .iter()
                    .any(|p| p.name == name && p.bbox == part.bbox)
            })
}

fn preserves(
    before: &EngineResult,
    old: &CheckResult,
    next: &CheckResult,
    maker_edit: Option<&EngineResult>,
) -> bool {
    let a = &old.data;
    let b = &next.data;
    if old.part != next.part
        || a["parts"] != b["parts"]
        || a["requirement_kind"] != b["requirement_kind"]
        || a["provenance"] != b["provenance"]
        || !same_reference(a, b)
        || (old.status == CheckStatus::Pass && next.status != CheckStatus::Pass)
        || (a["met"] == true && b["met"] != true)
        || (a["met"].is_null() && b["met"] == false)
    {
        return false;
    }
    // Preserve links to measured inputs. Other inputs can be refactored when
    // rebuilding a cavity, e.g. by replacing an arbitrary style slider.
    if let Some(inputs) = a["params"].as_array() {
        for param in inputs {
            let spec = param.as_str().and_then(|key| before.param_specs.get(key));
            if spec.is_some_and(|spec| pinned(&spec.provenance))
                && !b["params"]
                    .as_array()
                    .is_some_and(|kept| kept.contains(param))
            {
                return false;
            }
        }
    }
    // The digest is generated from the parsed contract, outside the model script.
    let unchanged = a["target_sha256"].is_string() && a["target_sha256"] == b["target_sha256"];
    if a["met"].is_null() && unchanged {
        return true;
    }
    match a["requirement_kind"].as_str() {
        Some("cavity_min" | "outer_max") => {
            let (Some(from), Some(to)) = (a["size"].as_array(), b["size"].as_array()) else {
                return false;
            };
            from.len() == 3
                && to.len() == 3
                && from
                    .iter()
                    .zip(to)
                    .all(|(x, y)| bound(x, y, a["requirement_kind"] == "cavity_min"))
        }
        Some("cylinder_min") => {
            a["center"] == b["center"]
                && a["axis"] == b["axis"]
                && bound(&a["diameter"], &b["diameter"], true)
                && bound(&a["depth"], &b["depth"], true)
        }
        Some("keepout_box") => {
            unchanged || maker_edit.is_some_and(|after| widens_clearance(before, after, old, next))
        }
        Some("wall_min") => bound(&a["value"], &b["value"], true),
        // A change to e.g. the reference or fit class has no general ordering.
        _ => unchanged,
    }
}

pub(crate) fn target_summary(row: &CheckResult) -> String {
    let a = &row.data;
    let kind = a["requirement_kind"].as_str().unwrap_or("requirement");
    let size = match kind {
        "cavity_min" | "outer_max" => format!(" {} mm (X, Y, Z)", a["size"]),
        "cylinder_min" => format!(
            " diameter {} mm, depth {} mm at {}",
            a["diameter"], a["depth"], a["center"]
        ),
        "keepout_box" => format!(" {} mm at {}", a["size"], a["center"]),
        "through_bore" => format!(
            " dia {} length {} at {} axis {} +/-{} pos tol {} min wall {} mm",
            a["diameter"],
            a["length"],
            a["center"],
            a["axis"],
            a["tolerance"],
            a["position_tolerance"],
            a["min_wall"]
        ),
        "d_shaft" => format!(
            " dia {} flat {} at {} deg, length {} at {} axis {}, gap {}..{} mm, play <= {} deg",
            a["diameter"],
            a["flat"],
            a["flat_angle_deg"],
            a["length"],
            a["center"],
            a["axis"],
            a["min_gap"],
            a["max_gap"],
            a["max_play_deg"]
        ),
        "interface" => {
            let behavior = a["behavior"].as_str().unwrap_or_default();
            let mut summary = format!(
                " {behavior} {} axis {}",
                a["parts"],
                a["axis"].as_str().unwrap_or_default()
            );
            let keys: &[&str] = match behavior {
                "drive" => &["origin", "max_play_deg"],
                "free_rotation" => &["origin", "min_gap_mm", "max_gap_mm"],
                "slide" => &["travel_mm", "min_gap_mm", "max_gap_mm"],
                "retention" => &["travel_mm"],
                "seat" => &["seat_at", "gap_mm", "tolerance_mm"],
                _ => &[],
            };
            for &key in keys {
                if !a[key].is_null() {
                    summary.push_str(&format!(" {key}={}", a[key]));
                }
            }
            summary
        }
        "thread_pair" => format!(
            " {} at {} axis {}, length {} pitch {} starts {} hand {} phase {} deg gap {}..{} mm",
            a["parts"],
            a["centers"],
            a["axis"],
            a["length"],
            a["pitch"],
            a["starts"],
            a["hand"],
            a["phase_deg"],
            a["min_gap"],
            a["max_gap"]
        ),
        "wall_min" => format!(" {} mm", a["value"]),
        "position" if a["value"].is_number() && a["tolerance"].is_number() => {
            format!(
                " {} {} coordinate {} +/-{} mm",
                a["bound"], a["axis"], a["value"], a["tolerance"]
            )
        }
        "offset" if a["value"].is_number() && a["tolerance"].is_number() => {
            format!(
                " {} {} on {} axis {} +/-{} mm",
                a["parts"], a["bounds"], a["axis"], a["value"], a["tolerance"]
            )
        }
        // A named dimension is a target only. Older versions lack both fields.
        "dimension" if a["value"].is_number() && a["tolerance"].is_number() => {
            if let Some(axis) = a["axis"].as_str() {
                format!(" extent {axis} {} +/-{} mm", a["value"], a["tolerance"])
            } else {
                format!(
                    " target {} +/-{} mm (unverified)",
                    a["value"], a["tolerance"]
                )
            }
        }
        _ => String::new(),
    };
    quoted(&format!(
        "{} {kind}{size}",
        a["provenance"].as_str().unwrap_or_default()
    ))
}

#[cfg(test)]
fn validate(
    version: u32,
    before: &EngineResult,
    after: &EngineResult,
    parameter: Option<&str>,
) -> Result<(), ModelingError> {
    check(version, before, after, parameter, None).map(drop)
}

mod corrections;
mod dimensions;
mod interface_intent;
pub(super) use corrections::Corrections;
mod rules;

#[cfg(test)]
fn check(
    version: u32,
    before: &EngineResult,
    after: &EngineResult,
    parameter: Option<&str>,
    maker: Option<&DesignTurn>,
) -> Result<Corrections, ModelingError> {
    check_with_history(version, before, after, parameter, maker, &[])
}

/// Only on the first successful write of a new maker turn can previously
/// guessed dimensions be resolved or an explicitly named correction take effect.
fn check_with_history(
    version: u32,
    before: &EngineResult,
    after: &EngineResult,
    parameter: Option<&str>,
    maker: Option<&DesignTurn>,
    history: &[&str],
) -> Result<Corrections, ModelingError> {
    let conflict = |reason: String| {
        ModelingError::DesignConflict(format!(
            "No version was saved. {reason} Restore the saved targets and adjust the geometry. \
             Keep estimates editable. No new measurement is required."
        ))
    };
    rules::protect(version, before, after, maker)?;
    if let Some(turn) = maker
        && !turn.requests.is_empty()
        && turn.directives.iter().any(|(name, directive)| {
            matches!(directive, Directive::Set { .. } | Directive::Lock { .. })
                && before
                    .param_specs
                    .get(name)
                    .is_some_and(|s| s.provenance == "measured")
                && before.params.get(name) != after.params.get(name)
        })
    {
        return Err(ModelingError::DesignConflict(
            "No version was saved. Mixed measurement edits. Use one unambiguous correction.".into(),
        ));
    }
    let mut corrections = maker
        .map(|m| Corrections::resolve(m, before))
        .unwrap_or_default();
    if let Some(turn) = maker {
        corrections.derive_bore_wall(turn, before, history);
    }
    if let (Some(turn), Some(key)) = (maker, parameter) {
        corrections.direct_slider(turn, before, after, key);
    }
    if maker.is_none()
        && parameter.is_none()
        && let Some((_, reason)) = crate::review_cycle::lost_evidence(before, after, false)
    {
        return Err(conflict(format!(
            "Keep the working checks from version {version}. {reason}"
        )));
    }
    for old in requirements(before) {
        let a = &old.data;
        // A retry can improve the shape. It cannot redefine the task or turn
        // a demonstrated mechanical miss into an unmeasured success.
        if maker.is_none()
            && (mechanical(old) || !before.design_eligible())
            && !requirements(after).any(|new| {
                let b = &new.data;
                a["requirement"] == b["requirement"]
                    && a["target_sha256"].is_string()
                    && a["target_sha256"] == b["target_sha256"]
                    && a["provenance"] == b["provenance"]
                    && (a["met"] != true || b["met"] == true)
                    && (!mechanical(old) || a["met"] != false || b["met"].is_boolean())
            })
        {
            return Err(conflict(format!(
                "Keep and recheck the original target {} from version {version}.",
                quoted(a["requirement"].as_str().unwrap_or_default())
            )));
        }
        let source = a["provenance"].as_str().unwrap_or_default();
        // A guessed dimension is still a promise of space. Do not silently drop
        // the minimum to make an exploratory slider endpoint pass.
        let space = source == "guessed"
            && matches!(
                a["requirement_kind"].as_str(),
                Some(
                    "cavity_min"
                        | "outer_max"
                        | "cylinder_min"
                        | "keepout_box"
                        | "through_bore"
                        | "position"
                        | "offset"
                        | "d_shaft"
                        | "interface"
                        | "thread_pair"
                )
            );
        let id = &a["requirement"];
        // A fresh brief can revise an estimate. If the new solid demonstrably
        // blocks its own stated path, repair that mismatch before replacing a
        // working design. Unknown fit and direct slider exploration stay open.
        if space
            && maker.is_some()
            && parameter.is_none()
            && a["met"] == true
            && let Some(blocked) = requirements(after).find(|row| {
                row.data["requirement"] == *id
                    && row.data["requirement_kind"] == a["requirement_kind"]
                    && row.data["met"] == false
            })
        {
            return Err(ModelingError::DesignConflict(format!(
                "No version was saved. The new geometry misses its own space requirement {}. {} \
                 Adjust the geometry and its estimate together, then rebuild. No measurement is required.",
                quoted(id.as_str().unwrap_or_default()),
                quoted_to(&blocked.message, 400)
            )));
        }
        if !pinned(source) && (!space || maker.is_some()) {
            continue;
        }
        if let Some(checked) = corrections.check(before, old, after) {
            checked.map_err(|reason| {
                ModelingError::DesignConflict(format!("No version was saved. {reason}"))
            })?;
            continue;
        }
        if !requirements(after).any(|next| {
            next.data["requirement"] == *id
                && (preserves(before, old, next, maker.map(|_| after))
                    || maker.is_some_and(|m| m.replaces_requirement(old, next)))
        }) {
            return Err(conflict(format!(
                "Keep requirement {} from version {version} ({}) on {} with its original source, \
                 linked measurements and at least the same guarantee.",
                quoted(id.as_str().unwrap_or_default()),
                target_summary(old),
                old.part
                    .as_deref()
                    .map_or_else(|| "the same parts".into(), quoted),
            )));
        }
    }
    if let Some(reason) = changed_reference(before, after) {
        return Err(conflict(format!(
            "Preserve the device fit from version {version}. {reason}"
        )));
    }
    for (name, spec) in &before.param_specs {
        if maker.is_none()
            && spec.provenance == "guessed"
            && after
                .param_specs
                .get(name)
                .is_none_or(|new| new.provenance != "guessed")
        {
            return Err(conflict(format!(
                "Keep the unconfirmed parameter {} from version {version} marked guessed. \
                 A successful build does not confirm a measurement.",
                quoted(name)
            )));
        }
        let active = before.params.get(name).copied().unwrap_or(spec.default);
        // An intentional set_parameter can tune a style or guess. A subsequent
        // script rewrite may not silently reset that value to the default.
        if !pinned(&spec.provenance)
            && (parameter == Some(name.as_str())
                || active == spec.default
                || (maker.is_some() && spec.provenance == "guessed"))
        {
            continue;
        }
        if spec.provenance == "measured"
            && let Some(Directive::Set { value, unit }) = maker.and_then(|m| m.directives.get(name))
            && (unit != &spec.unit || after.params.get(name) != Some(value))
        {
            return Err(conflict(format!(
                "Apply the requested {} = {} {} using the original unit {}.",
                quoted(name),
                value,
                quoted(unit),
                quoted(&spec.unit)
            )));
        }
        let requested = corrections.parameter(name);
        if let Some(value) = requested
            && !after
                .params
                .get(name)
                .is_some_and(|&actual| corrections.same_parameter(name, value, actual))
        {
            return Err(ModelingError::DesignConflict(format!(
                "No version was saved. Apply the requested {} = {value} mm with its linked requirements.",
                quoted(name)
            )));
        }
        if !after.param_specs.get(name).is_some_and(|new| {
            new.unit == spec.unit
                && new.provenance == spec.provenance
                && new.source == spec.source
                && new.label == spec.label
                && ((new.default == spec.default && after.params.get(name) == Some(&active))
                    || requested.is_some_and(|value| {
                        new.default == spec.default
                            || corrections.same_parameter(name, value, new.default)
                    })
                    || (spec.provenance == "measured"
                        && maker.is_some_and(|m| {
                            m.allows_parameter(name, &spec.unit, new.default, spec.default, after)
                        })))
        }) {
            return Err(conflict(format!(
                "Keep parameter {} from version {version} at {} with its \
                 {} source, label and default {}.",
                quoted(name),
                quoted(&format!("{active} {}", spec.unit)),
                spec.provenance,
                spec.default
            )));
        }
    }
    Ok(corrections)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Directive {
    // A named maker measurement, mandatory even in a project's first version.
    Lock {
        value: f64,
        unit: String,
    },
    // A correction of this one existing measurement only.
    Set {
        value: f64,
        unit: String,
    },
    Extent {
        part: String,
        axis: String,
        value: f64,
        tolerance: f64,
    },
    // An independent three-axis envelope. The kind and part cannot drift.
    Envelope {
        kind: String,
        part: String,
        size: [f64; 3],
    },
    Ambiguous,
}

impl Directive {
    fn parse(line: &str) -> Option<(String, Self)> {
        if line.len() > 256 {
            return None;
        }
        let line = line.trim().trim_end_matches('.').to_ascii_lowercase();
        let line = line
            .strip_prefix("please ")
            .unwrap_or(&line)
            .replace('=', " = ");
        let line = line.replace(" the ", " ").replace('×', " x ");
        let mut fields: Vec<_> = line.split_whitespace().collect();
        if let Some(token) = fields.last().copied() {
            for suffix in ["mm", "deg", "g"] {
                if let Some(number) = token.strip_suffix(suffix)
                    && !number.is_empty()
                    && number.parse::<f64>().is_ok()
                {
                    fields.pop();
                    fields.extend([number, suffix]);
                    break;
                }
            }
        }
        let scalar = |number: &str| number.parse::<f64>().ok().filter(|v| v.is_finite());
        let (name, directive) = match fields.as_slice() {
            [
                verb @ ("lock" | "change" | "set"),
                name,
                "=" | "to",
                n,
                unit @ ("mm" | "g" | "deg" | "count" | "ratio"),
            ] => {
                let value = scalar(n)?;
                let unit = unit.to_string();
                (
                    *name,
                    if *verb == "lock" {
                        Self::Lock { value, unit }
                    } else {
                        Self::Set { value, unit }
                    },
                )
            }
            [
                "lock",
                "dimension",
                name,
                part,
                axis @ ("x" | "y" | "z"),
                "=",
                value,
                "+/-" | "±",
                tolerance,
                "mm",
            ] if super::is_model_name(part) => {
                let value = scalar(value)?;
                let tolerance = scalar(tolerance)?;
                if tolerance <= 0.0 || value <= 0.0 {
                    return None;
                }
                (
                    *name,
                    Self::Extent {
                        part: part.to_string(),
                        axis: axis.to_string(),
                        value,
                        tolerance,
                    },
                )
            }
            [
                "lock",
                kind @ ("cavity_min" | "outer_max"),
                name,
                part,
                "=",
                x,
                "x",
                y,
                "x",
                z,
                "mm",
            ] if super::is_model_name(part) => {
                let size = [scalar(x)?, scalar(y)?, scalar(z)?];
                if size.iter().any(|v| *v <= 0.0) {
                    return None;
                }
                (
                    *name,
                    Self::Envelope {
                        kind: kind.to_string(),
                        part: part.to_string(),
                        size,
                    },
                )
            }
            _ => return None,
        };
        super::is_model_name(name).then(|| (name.to_owned(), directive))
    }
}

impl DesignTurn {
    fn allows_parameter(
        &self,
        name: &str,
        unit: &str,
        default: f64,
        old_default: f64,
        after: &EngineResult,
    ) -> bool {
        let Some(
            Directive::Lock {
                value,
                unit: expected,
            }
            | Directive::Set {
                value,
                unit: expected,
            },
        ) = self.directives.get(name)
        else {
            return false;
        };
        expected == unit
            && after.params.get(name) == Some(value)
            && (default == old_default || default == *value)
    }

    fn replaces_requirement(&self, old: &CheckResult, next: &CheckResult) -> bool {
        let a = &old.data;
        let b = &next.data;
        let edit = self
            .directives
            .get(a["requirement"].as_str().unwrap_or_default());
        (matches!(edit, Some(Directive::Envelope { .. }))
            || (matches!(edit, Some(Directive::Extent { axis, .. }) if b["axis"] == *axis)
                && (a["axis"].is_null() || a["axis"] == b["axis"])))
            && a["provenance"] == "measured"
            && a["provenance"] == b["provenance"]
            && a["requirement_kind"] == b["requirement_kind"]
            && old.part == next.part
            && a["parts"] == b["parts"]
            && a["params"] == b["params"]
            && next.status == CheckStatus::Pass
            && b["met"] == true
    }

    fn explicit(&self, after: &EngineResult) -> Result<(), ModelingError> {
        self.match_locks(after, false)
    }

    pub(super) fn match_locks(
        &self,
        after: &EngineResult,
        numbers_only: bool,
    ) -> Result<(), ModelingError> {
        for (name, directive) in &self.directives {
            if numbers_only
                && matches!(
                    directive,
                    Directive::Extent { .. } | Directive::Envelope { .. }
                )
            {
                continue;
            }
            let why = match directive {
                Directive::Set { .. } => continue, // permission for one edit, never a blanket override
                Directive::Ambiguous => {
                    format!("Conflicting instructions for {name}. Ask for a single value.")
                }
                Directive::Lock { value, unit } => {
                    if after
                        .param_specs
                        .get(name)
                        .is_some_and(|p| p.provenance == "measured" && &p.unit == unit)
                        && after.params.get(name) == Some(value)
                    {
                        continue;
                    }
                    format!(
                        "The maker locked {name} at {value} {unit}. Keep its measured value and unit."
                    )
                }
                Directive::Extent {
                    part,
                    axis,
                    value,
                    tolerance,
                } => {
                    if requirements(after).any(|r| {
                        let number = |key: &str| r.data[key].as_str()?.parse::<f64>().ok();
                        r.status == CheckStatus::Pass
                            && r.part.as_ref() == Some(part)
                            && r.data["requirement_kind"] == "dimension"
                            && r.data["axis"] == *axis
                            && r.data["provenance"] == "measured"
                            && r.data["met"] == true
                            && r.data["requirement"] == *name
                            && number("value_decimal") == Some(*value)
                            && number("tolerance_decimal") == Some(*tolerance)
                            && number("actual_decimal").is_some_and(|x| {
                                (*value - *tolerance..=*value + *tolerance).contains(&x)
                            })
                    }) {
                        continue;
                    }
                    format!(
                        "The maker locked dimension {name} on {part} axis {axis} at {value} +/- {tolerance} mm. Keep that measured target and verify the whole part extent."
                    )
                }
                Directive::Envelope { kind, part, size } => {
                    if requirements(after).any(|r| {
                        r.status == CheckStatus::Pass
                            && r.part.as_ref() == Some(part)
                            && r.data["met"] == true
                            && r.data["provenance"] == "measured"
                            && r.data["requirement"].as_str() == Some(name.as_str())
                            && r.data["requirement_kind"].as_str() == Some(kind.as_str())
                            && r.data["size"].as_array().is_some_and(|dims| {
                                dims.len() == 3
                                    && dims.iter().zip(size).all(|(v, x)| v.as_f64() == Some(*x))
                            })
                    }) {
                        continue;
                    }
                    format!(
                        "The maker locked {kind} {name} on {part} at {size:?} mm. Declare it as measured and make the solid pass."
                    )
                }
            };
            return Err(ModelingError::DesignConflict(format!(
                "No version was saved. {why}"
            )));
        }
        Ok(())
    }
}

impl Modeler {
    /// Use version ancestry, never global version order. A fork, named snapshot or
    /// explicit revert therefore inherits the correct set of confirmed targets.
    pub(super) fn protect_design(
        &self,
        project_id: &str,
        parent: Option<u32>,
        after: &EngineResult,
        edit: Edit<'_>,
    ) -> Result<Corrections, ModelingError> {
        edit.design.explicit(after)?;
        if let Some(target) = edit.design.review_target {
            // Validate against the exact version inspected. This is shared by
            // read-only alternatives and all write tools under the build lock.
            if parent != Some(target.version) {
                return Err(ModelingError::DesignConflict(
                    "No edit saved. This review can only correct the original version once.".into(),
                ));
            }
            let saved = self.version_detail(project_id, target.version)?;
            let before = &saved.result;
            if !target.improved(before, after)
                || crate::review::selective::lost_probe(before, after)
            {
                return Err(ModelingError::DesignConflict(
                    "The selected measurement must pass on the same parts with the original limits and all earlier functional checks. No edit saved.".into(),
                ));
            }
            if let Some((_, why)) = crate::review_cycle::regression(before, after) {
                return Err(ModelingError::DesignConflict(format!(
                    "The repair would lose previous evidence. {why} No edit saved."
                )));
            }
            return check_with_history(target.version, before, after, edit.parameter, None, &[]);
        }
        let mut cursor = parent;
        while let Some(n) = cursor {
            let base = self.store.version(project_id, n)?;
            // A printer hold must not make a saved CAD revision lose its
            // protected parameters or let the next edit skip its requirements.
            let saved = self.version_detail(project_id, n)?;
            if saved.result.design_eligible() {
                if !after.design_eligible() {
                    let failures = after
                        .checks
                        .iter()
                        .filter(|r| r.blocks_design())
                        .take(3)
                        // A long part name can put the actual cause past the
                        // shorter limit used for a characteristic label.
                        .map(|r| quoted_to(&r.message, 400))
                        .collect::<Vec<_>>()
                        .join(" / ");
                    return Err(ModelingError::DesignConflict(format!(
                        "No version was saved. Version {n} is unchanged. Repair these failing checks before replacing it: {failures}"
                    )));
                }
                let maker = edit.design.baseline().is_none().then_some(edit.design);
                // Only a current, explicit bore edit can need provenance for a
                // calculated wall. Follow the saved revision across chat forks.
                let entries = if maker.is_some_and(|turn| {
                    matches!(
                        turn.requests.as_slice(),
                        [corrections::Request::BoreClearance { .. }]
                    )
                }) {
                    self.store.asked_entries(project_id, n)?
                } else {
                    Vec::new()
                };
                let history = entries
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>();
                return check_with_history(
                    n,
                    &saved.result,
                    after,
                    edit.parameter,
                    maker,
                    &history,
                );
            }
            if edit.design.baseline() == Some(n) {
                return check_with_history(n, &saved.result, after, edit.parameter, None, &[]);
            }
            if base.parent.is_some_and(|v| v >= n) {
                return Err(ModelingError::DesignConflict(
                    "Invalid version ancestry. No edit saved.".into(),
                ));
            }
            cursor = base.parent;
        }
        Ok(Corrections::default())
    }
}

/// An inspection record alongside each immutable version. The core reads the
/// underlying result for validation, so legacy projects need no migration.
/// Never retain free-form maker text, assistant code or review notes here.
pub(super) fn record(
    result: &EngineResult,
    parent: Option<u32>,
    run: Option<&str>,
    edit: Option<Edit<'_>>,
) -> Value {
    let params: BTreeMap<_, _> = result
        .param_specs
        .iter()
        .map(|(key, spec)| {
            (
                key,
                json!({
                    "value":result.params.get(key).copied().unwrap_or(spec.default),
                    "unit":spec.unit,"provenance":spec.provenance,"source":spec.source
                }),
            )
        })
        .collect();
    let rows: Vec<_> = requirements(result)
        .map(|row| {
            let mut item = serde_json::Map::new();
            for key in [
                "requirement",
                "requirement_kind",
                "provenance",
                "params",
                "parts",
                "reference",
                "target_sha256",
                "met",
                "size",
                "center",
                "diameter",
                "mating_shaft",
                "sloped_top",
                "depth",
                "axis",
                "length",
                "value",
                "tolerance",
                "position_tolerance",
                "bound",
                "min_wall",
                "flat",
                "flat_angle_deg",
                "min_gap",
                "max_gap",
                "max_play_deg",
                "behavior",
                "origin",
                "travel_mm",
                "seat_at",
                "gap_mm",
                "tolerance_mm",
                "min_gap_mm",
                "max_gap_mm",
                "centers",
                "pitch",
                "starts",
                "hand",
                "phase_deg",
            ] {
                if let Some(value) = row.data.get(key) {
                    item.insert(key.to_owned(), value.clone());
                }
            }
            Value::Object(item)
        })
        .collect();
    let laws: Vec<_> = result.checks.iter().filter(|c| c.id == "design_laws")
        .map(|c| json!({"law":c.data["law"], "target_sha256":c.data["target_sha256"],
            "params":c.data["params"], "current_met":c.data["current_met"], "range":c.data["range"]}))
        .collect();
    json!({"schema":1,"parent":parent,"run":run,"status":result.status.as_str(),"parameters":params,"requirements":rows, "dimension_rules":laws,
        "maker_instructions":edit.filter(|e|e.design.baseline().is_none()).map(|e|&e.design.directives)})
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
