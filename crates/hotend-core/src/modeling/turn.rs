//! Constraints already accepted during one maker message.
//!
//! The first successful design can incorporate the maker's new measurements. Subsequent
//! agent writes must preserve them. A sweep, a failed edit or a rejected candidate cannot
//! replace the baseline. A new message starts a fresh turn. Automatic review separately
//! compares the whole correction against its starting version in `review_cycle`.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

use super::ModelingError;
use crate::engine::{CheckResult, CheckStatus, EngineResult};
use crate::purpose::quoted;

/// A version number is enough. The immutable result belongs to the core, and the
/// modeler reads and advances this number under the project's build lock.
#[derive(Default, Debug)]
pub(crate) struct DesignTurn(AtomicU32);

impl DesignTurn {
    pub(super) fn baseline(&self) -> Option<u32> {
        let number = self.0.load(Ordering::Relaxed);
        (number != 0).then_some(number)
    }

    pub(super) fn remember(&self, number: u32) {
        self.0.store(number, Ordering::Relaxed);
    }
}

/// Only an explicit set_parameter may change an adjusted (non-measured) slider.
#[derive(Clone, Copy)]
pub(super) struct Edit<'a> {
    pub design: &'a DesignTurn,
    pub parameter: Option<&'a str>,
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

fn preserves(before: &EngineResult, old: &CheckResult, next: &CheckResult) -> bool {
    let a = &old.data;
    let b = &next.data;
    if old.part != next.part
        || a["parts"] != b["parts"]
        || a["requirement_kind"] != b["requirement_kind"]
        || a["provenance"] != b["provenance"]
        || a["reference"] != b["reference"]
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
        Some("wall_min") => bound(&a["value"], &b["value"], true),
        // A change to e.g. the reference or fit class has no general ordering.
        _ => unchanged,
    }
}

fn requested(row: &CheckResult) -> String {
    let a = &row.data;
    let kind = a["requirement_kind"].as_str().unwrap_or("requirement");
    let size = match kind {
        "cavity_min" | "outer_max" => format!(" {} mm (X, Y, Z)", a["size"]),
        "cylinder_min" => format!(
            " diameter {} mm, depth {} mm at {}",
            a["diameter"], a["depth"], a["center"]
        ),
        "keepout_box" => format!(" {} mm at {}", a["size"], a["center"]),
        "wall_min" => format!(" {} mm", a["value"]),
        _ => String::new(),
    };
    quoted(&format!(
        "{} {kind}{size}",
        a["provenance"].as_str().unwrap_or_default()
    ))
}

/// Return an actionable tool failure while the preceding version is still current.
pub(super) fn validate(
    version: u32,
    before: &EngineResult,
    after: &EngineResult,
    parameter: Option<&str>,
) -> Result<(), ModelingError> {
    let conflict = |reason: String| {
        ModelingError::DesignConflict(format!(
            "No version was saved. {reason} Fix the geometry or narrow the slider range. \
         If the target itself must change, ask the maker first."
        ))
    };
    for old in requirements(before) {
        let a = &old.data;
        let source = a["provenance"].as_str().unwrap_or_default();
        // A guessed dimension is still a promise of space. Do not silently drop
        // the minimum to make an exploratory slider endpoint pass.
        let space = source == "guessed"
            && matches!(
                a["requirement_kind"].as_str(),
                Some("cavity_min" | "outer_max" | "cylinder_min" | "keepout_box")
            );
        if !pinned(source) && !space {
            continue;
        }
        let id = &a["requirement"];
        if !requirements(after)
            .any(|next| next.data["requirement"] == *id && preserves(before, old, next))
        {
            return Err(conflict(format!(
                "Keep requirement {} from version {version} ({}) on the same part, \
                 with its original source and at least the same guarantee.",
                quoted(id.as_str().unwrap_or_default()),
                requested(old),
            )));
        }
    }
    if let Some(reason) = changed_reference(before, after) {
        return Err(conflict(format!(
            "Preserve the device fit from version {version}. {reason}"
        )));
    }
    for (name, spec) in &before.param_specs {
        if spec.provenance == "guessed"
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
        if !pinned(&spec.provenance) && (parameter == Some(name.as_str()) || active == spec.default)
        {
            continue;
        }
        if !after.param_specs.get(name).is_some_and(|new| {
            new.unit == spec.unit
                && new.provenance == spec.provenance
                && new.source == spec.source
                && new.label == spec.label
                && new.default == spec.default
                && after.params.get(name) == Some(&active)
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
    Ok(())
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
