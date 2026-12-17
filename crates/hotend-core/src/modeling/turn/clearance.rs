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

/// A successful through-bore check proves the entire requested annulus
/// contains material. The envelope and measured volume must also show that
/// this is the *whole* solid. A boss, internal lip, or shorter straight run
/// is not a plain sleeve, and cannot justify changing a wall guarantee.
pub(super) fn full_wall(model: &EngineResult, row: &CheckResult) -> Option<f64> {
    let host = row.part.as_deref()?;
    let part = unique(model.parts.iter().filter(|p| p.name == host))?;
    let a = &row.data;
    let axis = ["x", "y", "z"].iter().position(|k| a["axis"] == *k)?;
    let length = a["length"].as_f64()?;
    let inner = a["diameter"].as_f64()? / 2.;
    let wall = a["min_wall"].as_f64()?;
    let outer = inner + wall;
    let volume = std::f64::consts::PI * (outer * outer - inner * inner) * length;
    if part.solids != 1
        || !part.is_valid
        || !part.is_manifold
        || part.faces != 4
        || length <= 0.
        || wall <= 0.
        || shaft_diameter(model, row).is_none()
        || (part.volume - volume).abs() > 1e-6
    {
        return None;
    }
    for i in 0..3 {
        let half = if i == axis { length / 2. } else { outer };
        let center = a["center"][i].as_f64()?;
        if !equal(part.bbox.min[i], center - half) || !equal(part.bbox.max[i], center + half) {
            return None;
        }
    }
    Some(wall)
}

impl Corrections {
    pub(in crate::modeling::turn) fn wall_mentioned(text: &str) -> bool {
        let text = text.to_ascii_lowercase();
        text.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
            matches!(
                word,
                "wall" | "walls" | "web" | "rim" | "minimum" | "min" | "stock"
            )
        }) || [
            "at least",
            "no thinner",
            "no less than",
            "not less than",
            "never below",
            "no less material",
            "do not thin",
            "radial thickness",
            "keep the thickness",
        ]
        .iter()
        .any(|phrase| text.contains(phrase))
            || text.contains(['≥', '≤', '<', '>'])
    }

    /// Recover a dependent radial thickness only when the maker supplied
    /// the outside diameter and radial clearance, and no independent wall.
    /// Prior messages cannot select an edit, part, or requested value.
    pub(in crate::modeling::turn) fn derive_bore_wall(
        &mut self,
        maker: &super::DesignTurn,
        before: &EngineResult,
        history: &[&str],
    ) {
        let [super::Request::BoreClearance { part, .. }] = maker.requests.as_slice() else {
            return;
        };
        if history.is_empty() || maker.protect_bore_wall {
            return;
        }
        let Some(row) = unique(requirements(before).filter(|r| {
            r.part.as_ref() == Some(part) && r.data["requirement_kind"] == "through_bore"
        })) else {
            return;
        };
        let a = &row.data;
        let (Some(id), Some(old), Some(shaft), Some(wall)) = (
            a["requirement"].as_str(),
            a["diameter"].as_f64(),
            shaft_diameter(before, row),
            full_wall(before, row),
        ) else {
            return;
        };
        let Some(Target::BoreDiameter(new)) = self.requirements_mm.get(id) else {
            return;
        };
        // A separately controlled wall or a device reference is a source
        // in its own right even when it matches the entire radial stock.
        if !a["reference"].is_null()
            || links(row).any(|key| {
                before.param_specs.get(key).is_none_or(|spec| {
                    Self::wall_mentioned(key)
                        || Self::wall_mentioned(&spec.label)
                        || equal(
                            before.params.get(key).copied().unwrap_or(spec.default),
                            wall,
                        )
                })
            })
        {
            return;
        }
        let outside = old + 2. * wall;
        let gap = (old - shaft) / 2.;
        let derived = (outside - new) / 2.;
        if derived <= 0. || *new <= old {
            return;
        }
        let mut known_outer = false;
        let mut known_gap = false;
        let contains_number = |text: &str, size| {
            text.split(|c: char| !c.is_ascii_digit() && c != '.')
                .filter_map(|n| n.trim_end_matches('.').parse::<f64>().ok())
                .any(|n| equal(n, size))
        };
        for message in history {
            let text = message.to_ascii_lowercase();
            if Self::wall_mentioned(&text) || contains_number(&text, wall) {
                return;
            }
            // Bind each quantity to its own size phrase, not an unrelated
            // number in another part of a long design brief.
            for fragment in text.split([',', ';', '\n']).flat_map(|s| s.split(". ")) {
                if !fragment.contains("mm") {
                    continue;
                }
                let words = terms(fragment);
                let has_mm = |size| contains_number(fragment, size);
                known_outer |= has_mm(outside)
                    && (words.iter().any(|s| s == "outer") || words.iter().any(|s| s == "od"));
                known_gap |= has_mm(gap)
                    && (fragment.contains("radial clearance") || fragment.contains("radial gap"));
            }
        }
        if known_outer && known_gap {
            self.derived_bore_walls_mm.insert(id.to_owned(), derived);
        }
    }
}
