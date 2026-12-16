//! A radial gap changes the diameter twice as much. The fixed shaft must
//! come from the saved design, never from the proposed new diameter.
use super::{
    CheckResult, Corrections, EngineResult, Target, links, requirements, terms, unique, verified,
};

fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-8
}

fn shaft_diameter(model: &EngineResult, row: &CheckResult) -> Option<f64> {
    let a = &row.data;
    let host = row.part.as_deref()?;
    let shaft = a["mating_shaft"]["part"].as_str()?;
    let diameter = a["mating_shaft"]["diameter"].as_f64()?;
    (shaft != host
        && diameter > 0.0
        && diameter < a["diameter"].as_f64()?
        && model.parts.iter().any(|p| p.name == shaft)
        && model.parts.iter().any(|p| p.name == host)
        && a["through"] == true
        && a["wall_complete"] == true
        && a["center"].is_array()
        && a["center"] == a["measured_center"]
        && equal(a["diameter"].as_f64()?, a["measured_diameter"].as_f64()?))
    .then_some(diameter)
}

pub(super) fn linked_target(
    before: &EngineResult,
    old: &CheckResult,
    name: &str,
    current: f64,
    value: f64,
) -> Option<f64> {
    // Never propagate a clearance change to a different bore via a shared input.
    unique(
        requirements(before).filter(|r| {
            r.data["requirement_kind"] == "through_bore" && links(r).any(|k| k == name)
        }),
    )?;
    let diameter = old.data["diameter"].as_f64()?;
    let matches = |d: f64| equal(diameter, d + 2.0 * current);
    let shaft = if old.data["mating_shaft"].is_object() {
        shaft_diameter(before, old).filter(|d| matches(*d))?
    } else {
        // A declared, measured shaft and gap can also define a nominal fit,
        // for example when only the sleeve is printed.
        unique(links(old).filter_map(|key| {
            let spec = before.param_specs.get(key)?;
            let d = *before.params.get(key)?;
            (spec.unit == "mm"
                && spec.provenance == "measured"
                && key.ends_with("diameter")
                && matches(d))
            .then_some(d)
        }))?
    };
    Some(shaft + 2.0 * value)
}

impl Corrections {
    pub(super) fn bore_clearance(
        &mut self,
        before: &EngineResult,
        part: &str,
        mm: f64,
        widening: bool,
    ) -> Option<()> {
        let row = unique(requirements(before).filter(|r| {
            r.part.as_deref() == Some(part) && r.data["requirement_kind"] == "through_bore"
        }))?;
        let a = &row.data;
        let id = a["requirement"].as_str()?;
        let old = a["diameter"].as_f64()?;
        if !verified(row) {
            return None;
        }

        // Resolve a single saved driver. A measured shaft diameter or an
        // outside diameter is never permission to resize that measurement.
        let mut drivers = links(row).filter_map(|key| {
            let spec = before.param_specs.get(key)?;
            let names = terms(&format!("{key} {}", spec.label.to_ascii_lowercase()));
            let has = |word: &str| names.iter().any(|name| name == word);
            let gap = has("radial") && has("clearance");
            let bore = has("diameter")
                && (has("bore") || has("hole") || has("inner"))
                && !has("outer")
                && !has("shaft");
            (gap || bore).then_some((key, spec, gap))
        });
        let driver = drivers.next();
        if drivers.next().is_some() {
            return None;
        }
        let diameter = if let Some((key, spec, gap)) = driver {
            if spec.unit != "mm"
                || spec.provenance != "measured"
                || requirements(before)
                    .any(|r| r.data["requirement"] != id && links(r).any(|k| k == key))
            {
                return None;
            }
            let current = *before.params.get(key)?;
            if gap {
                linked_target(before, row, key, current, mm)?
            } else {
                if !equal(current, old) {
                    return None;
                }
                shaft_diameter(before, row)? + 2.0 * mm
            }
        } else {
            shaft_diameter(before, row)? + 2.0 * mm
        };
        if !diameter.is_finite() || (widening && diameter <= old) {
            return None;
        }
        if let Some((key, _, gap)) = driver {
            if !gap {
                self.derived_diameter = Some(key.to_owned());
            }
            self.parameters_mm
                .insert(key.to_owned(), if gap { mm } else { diameter });
        }
        self.requirements_mm
            .insert(id.to_owned(), Target::BoreDiameter(diameter));
        Some(())
    }
}

pub(super) fn preserved(
    before: &EngineResult,
    old: &CheckResult,
    after: &EngineResult,
    next: &CheckResult,
) -> bool {
    let a = &old.data;
    let b = &next.data;
    if a["mating_shaft"].is_object()
        && (a["mating_shaft"] != b["mating_shaft"] || shaft_diameter(after, next).is_none())
    {
        return false;
    }
    // A bore-only correction leaves the host envelope and every other
    // printed piece, including the measured mating part, in place.
    before.parts.len() == after.parts.len()
        && before.parts.iter().all(|p| {
            after.parts.iter().any(|q| {
                if old.part.as_ref() == Some(&p.name) {
                    p.name == q.name && p.bbox == q.bbox
                } else {
                    p == q
                }
            })
        })
}
