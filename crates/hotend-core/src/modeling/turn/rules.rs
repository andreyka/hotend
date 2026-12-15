//! Preserve the scope of a saved dimension rule. Tell the designer exactly
//! which input to restore, without quoting model code or source notes.
use super::{DesignTurn, EngineResult, LawEdit, ModelingError, pinned, quoted};
use serde_json::Value;

fn changed_input(
    before: &EngineResult,
    after: &EngineResult,
    names: &Value,
    fresh_turn: bool,
) -> Option<String> {
    let invalid = || Some("restore original inputs".to_owned());
    let Some(names) = names.as_array() else {
        return invalid();
    };
    for name in names {
        let Some(key) = name.as_str() else {
            return invalid();
        };
        let Some(a) = before.param_specs.get(key) else {
            return invalid();
        };
        let Some(b) = after.param_specs.get(key) else {
            return Some(format!("restore missing input {}", quoted(key)));
        };
        if a.unit != b.unit
            || !(a.provenance == b.provenance
                || (fresh_turn && a.provenance == "guessed" && pinned(&b.provenance)))
        {
            return Some(format!(
                "keep {} as {} in {}",
                quoted(key),
                quoted(&a.provenance),
                quoted(&a.unit)
            ));
        }
        if a.provenance == "style" && (a.min != b.min || a.max != b.max) {
            let range = match (a.min, a.max) {
                (Some(lo), Some(hi)) => format!("{lo}..{hi} {}", quoted(&a.unit)),
                _ => "original bounds".to_owned(),
            };
            return Some(format!("restore {} to {range}", quoted(key)));
        }
    }
    None
}

pub(super) fn protect(
    version: u32,
    before: &EngineResult,
    after: &EngineResult,
    maker: Option<&DesignTurn>,
) -> Result<(), ModelingError> {
    let mut conflicts = Vec::new();
    for old in before.checks.iter().filter(|c| c.id == "design_laws") {
        let name = old.data["law"].as_str().unwrap_or_default();
        let edit = maker.and_then(|turn| turn.law_edits.get(name));
        let next = after
            .checks
            .iter()
            .find(|c| c.id == old.id && c.data["law"] == name);
        let reason = match next {
            None if edit == Some(&LawEdit::Remove) => continue,
            None => "restore missing rule".to_owned(),
            Some(row) if row.data["current_met"] != true => "restore a satisfying value".to_owned(),
            Some(_) if edit == Some(&LawEdit::Change) => continue,
            Some(row) => {
                if let Some(reason) =
                    changed_input(before, after, &old.data["params"], maker.is_some())
                {
                    reason
                } else if row.data["target_sha256"] != old.data["target_sha256"] {
                    "restore the original formula, derivations and tolerances".to_owned()
                } else {
                    continue;
                }
            }
        };
        conflicts.push(format!("{} ({reason})", quoted(name)));
        if conflicts.len() == 4 {
            break;
        }
    }
    if conflicts.is_empty() {
        return Ok(());
    }
    Err(ModelingError::DesignConflict(format!(
        "No version was saved. Preserve dimension rules from version {version}: {}. \
         Keep the rules and their input ranges. Adjust the geometry or choose values within those ranges.",
        conflicts.join(", ")
    )))
}
