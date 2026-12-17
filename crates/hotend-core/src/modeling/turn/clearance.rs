//! A radial gap changes the diameter twice as much. The fixed shaft must
//! come from the saved design, never from the proposed new diameter.
use super::{
    CheckResult, Corrections, EngineResult, Request, Target, links, mm, requirements, terms,
    unique, verified,
};

impl Request {
    pub(super) fn widen_bore(line: &str) -> Option<Self> {
        // The number must specify the resulting radial gap, never an increment
        // or the hole diameter. Do not extract a command from arbitrary prose.
        let rest = ["widen ", "enlarge ", "open up "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))?;
        let (scope, value) = [" for ", " to give ", " to allow "]
            .iter()
            .find_map(|sep| rest.split_once(sep))?;
        let value = value.strip_prefix("me ").unwrap_or(value);
        let amount = value.strip_suffix(" radial clearance")?;
        let amount = amount.strip_suffix(" of").unwrap_or(amount);
        Self::bore(scope, mm(amount.strip_suffix("mm")?)?, true)
    }

    pub(super) fn bore(scope: &str, mm: f64, widening: bool) -> Option<Self> {
        let scope = scope.strip_prefix("the ").unwrap_or(scope);
        let part = match scope {
            "hole" | "bore" => None,
            _ => {
                let part = scope
                    .strip_suffix(" bore")
                    .or_else(|| scope.strip_suffix(" hole"))?
                    .replace(' ', "_");
                if !crate::modeling::is_model_name(&part) {
                    return None;
                }
                Some(part)
            }
        };
        Some(Self::BoreClearance { part, mm, widening })
    }
}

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

fn selected_bore<'a>(model: &'a EngineResult, part: Option<&str>) -> Option<&'a CheckResult> {
    // Count all possible targets before checking provenance or geometry. A
    // second, unverified hole also makes an unqualified request ambiguous.
    let row = unique(requirements(model).filter(|r| {
        r.data["requirement_kind"] == "through_bore"
            && part.is_none_or(|name| r.part.as_deref() == Some(name))
    }))?;
    if part.is_none() {
        // A nominal diameter from an unassembled reference is insufficient.
        shaft_diameter(model, row)?;
    }
    Some(row)
}

impl Corrections {
    pub(super) fn bore_clearance(
        &mut self,
        before: &EngineResult,
        part: Option<&str>,
        mm: f64,
        widening: bool,
    ) -> Option<()> {
        let row = selected_bore(before, part)?;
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
        if !diameter.is_finite() || (widening && (diameter <= old || equal(diameter, old))) {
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

/// A gap correction may update a second declaration of that same gap.
/// Tie the station to the measured through bore, so two coaxial features
/// on the same pair of parts cannot silently exchange targets.
fn same_journal(bore: &CheckResult, mate: &CheckResult) -> Option<f64> {
    let d = &bore.data;
    let m = &mate.data;
    let shaft = &d["mating_shaft"];
    let axis = ["x", "y", "z"].iter().position(|k| d["axis"] == *k)?;
    let center = d["center"].as_array()?;
    let point = m["pin_at"].as_array()?;
    let diameter = d["diameter"].as_f64()?;
    let pin = shaft["diameter"].as_f64()?;
    if m["parts"][0].as_str()? != shaft["part"].as_str()?
        || m["parts"][1].as_str()? != bore.part.as_deref()?
        || !equal(m["pin_diameter_mm"].as_f64()?, pin)
        || !equal(m["bore_diameter_mm"].as_f64()?, diameter)
        || center.len() != 3
        || point.len() != 3
    {
        return None;
    }
    for (i, (a, b)) in center.iter().zip(point).enumerate() {
        let delta = (a.as_f64()? - b.as_f64()?).abs();
        if i == axis {
            if delta >= d["length"].as_f64()? / 2. {
                return None;
            }
        } else if delta > m["tolerance_mm"].as_f64()? + 1e-6 {
            return None;
        }
    }
    Some((diameter - pin) / 2.)
}

fn preserved_mate(
    old: &CheckResult,
    next: &CheckResult,
    from: &CheckResult,
    to: &CheckResult,
) -> bool {
    let (a, b) = (&from.data, &to.data);
    let Some(original) = a["target_sha256"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    let unchanged = b["target_sha256"] == original;
    let had_gap = a["expected_radial_gap_mm"].is_number();
    // Unrelated seats and journals still need their complete original targets.
    // For the edited bore, even a sub-tolerance change must carry the new value.
    if (!had_gap && unchanged) || same_journal(old, from).is_none() {
        return unchanged;
    }
    let placement = match (a.get("expected_radial_gap_mm"), a.get("placement_sha256")) {
        // Older builds hashed the entire placement before radial targets existed.
        (None, None) => original,
        (Some(_), Some(hash)) if had_gap => hash.as_str().unwrap_or_default(),
        _ => return false,
    };
    !placement.is_empty()
        && b["placement_sha256"] == placement
        && same_journal(next, to)
            .zip(b["expected_radial_gap_mm"].as_f64())
            .is_some_and(|(gap, target)| equal(gap, target))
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
    // The clearance can change. A seated joint must still meet the original
    // contact and engagement targets, even if the part envelopes match.
    for target in before
        .checks
        .iter()
        .filter(|c| c.data["kind"] == "assembly" && c.status == super::CheckStatus::Pass)
    {
        if !after.checks.iter().any(|c| {
            c.status == super::CheckStatus::Pass
                && c.data["kind"] == "assembly"
                && c.data["parts"] == target.data["parts"]
                && preserved_mate(old, next, target, c)
        }) {
            return false;
        }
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
        let Some(row) = selected_bore(before, part.as_deref()) else {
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
