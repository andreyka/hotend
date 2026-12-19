//! Resolve explicit maker corrections against the last successful design only.
//! Never use candidate labels, agent text, or an old message to select a target.
use super::{CheckResult, CheckStatus, DesignTurn, Directive, EngineResult, requirements};
use serde_json::Value;
use std::collections::BTreeMap;

#[path = "clearance.rs"]
mod clearance;

#[derive(Debug)]
pub(super) enum Request {
    Size {
        terms: Vec<String>,
        slider: Option<Vec<String>>,
        mm: f64,
    },
    BoreClearance {
        part: Option<String>,
        mm: f64,
        widening: bool,
    },
    MinimumWall {
        part: String,
        mm: f64,
    },
}

fn terms(text: &str) -> Vec<String> {
    text.replace(['_', '-'], " ")
        .replace("tall end", "upper end")
        .replace("high end", "upper end")
        .replace("high side", "upper end")
        .replace("tall side", "upper end")
        .replace("higher end", "upper end")
        .replace("taller end", "upper end")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty() && *s != "the")
        .map(|s| {
            match s {
                "wide" => "width",
                "deep" => "depth",
                "long" => "length",
                "thick" => "thickness",
                "tall" | "high" => "height",
                "dia" => "diameter",
                "outside" => "outer",
                "maximum" => "max",
                "inside" => "inner",
                _ => s,
            }
            .to_owned()
        })
        .collect()
}

fn mm(text: &str) -> Option<f64> {
    let s = text.trim();
    if !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)
}

fn is_measure(word: &str) -> bool {
    matches!(
        word,
        "width" | "height" | "length" | "depth" | "diameter" | "thickness" | "clearance" | "radius"
    )
}

impl Request {
    pub(super) fn parse(line: &str) -> Option<Self> {
        let line = line.trim().trim_end_matches('.').to_ascii_lowercase();
        let line = line.strip_prefix("please ").unwrap_or(&line);
        if !line.contains("mm")
            || line.len() > 320
            || line.contains(['?', '"', '\'', '\x60', '>', '<', '/', ':', ';'])
            || line
                .split_whitespace()
                .any(|s| matches!(s, "not" | "never" | "if" | "or" | "unless" | "example"))
        {
            return None;
        }
        // A pocket depth is local. Only a request naming the part and its
        // minimum wall changes the guarantee over the whole part.
        if let Some((verb, rest)) = line.split_once(' ')
            && matches!(verb, "set" | "change" | "adjust")
            && let Some((target, value)) = rest.split_once(" to ")
            && target.contains("minimum wall")
        {
            let target = target
                .trim_start_matches("the ")
                .replace("minimum wall thickness", "minimum wall");
            let part = target
                .strip_prefix("minimum wall for ")
                .or_else(|| target.strip_prefix("minimum wall of "))
                .or_else(|| target.strip_suffix(" minimum wall"))?
                .trim_start_matches("the ")
                .replace(' ', "_");
            if !super::super::is_model_name(&part) {
                return None;
            }
            return Some(Self::MinimumWall {
                part,
                mm: mm(value.strip_suffix("mm")?)?,
            });
        }
        Self::widen_bore(line).or_else(|| Self::size(line))
    }

    fn size(line: &str) -> Option<Self> {
        let (line, slider) = if let Some((control, edit)) = line
            .strip_prefix("use the ")
            .and_then(|s| s.split_once(" slider to "))
        {
            (edit, Some(terms(control)))
        } else {
            (line, None)
        };
        let (target, number) = if let Some((target, value)) = line.split_once(" needs to be ") {
            (target.strip_prefix("the ")?, value)
        } else {
            let (verb, rest) = line.split_once(' ')?;
            match verb {
                "set" | "change" | "adjust" | "resize" => rest.split_once(" to ")?,
                "make" => {
                    // Keep the entire number, including any leading decimal point or sign.
                    let (prefix, _) = rest.split_once("mm")?;
                    let (target, _) = prefix.trim_end().rsplit_once(' ')?;
                    (target, &rest[target.len()..])
                }
                _ => return None,
            }
        };
        let (value, suffix) = number.split_once("mm")?;
        let mm = mm(value)?;
        let suffix = suffix.trim_end().trim_end_matches(" instead").trim();
        let qualifier = match suffix {
            "" | "wide" | "deep" | "long" | "high" | "tall" | "thick" | "in diameter" => {
                suffix.trim_start_matches("in ")
            }
            s if target.trim_start_matches("the ") == "radial clearance" && slider.is_none() => {
                let scope = s.strip_prefix("by ")?.trim_end_matches(" only");
                let (verb, part) = ["opening up ", "enlarging ", "widening ", "changing "]
                    .into_iter()
                    .find_map(|verb| Some((verb, scope.strip_prefix(verb)?)))?;
                return Self::bore(part, mm, verb != "changing ");
            }
            _ => return None,
        };
        let target = if target == "it" { "" } else { target };
        let (target, slider) = if let Some(control) = target.strip_suffix(" slider") {
            if slider.is_some() {
                return None;
            }
            (control, Some(terms(control)))
        } else {
            (target, slider)
        };
        Self::named_size(&format!("{target} {qualifier}"), mm, slider)
    }

    fn named_size(name: &str, mm: f64, slider: Option<Vec<String>>) -> Option<Self> {
        let mut terms = terms(&name.replace(" of ", " "));
        // "Make the taller end 12 mm" already names height. An unqualified
        // "upper end" may instead mean a coordinate, so leave it ambiguous.
        if !terms.iter().any(|t| is_measure(t))
            && terms.iter().any(|t| t == "upper")
            && terms.iter().any(|t| t == "end")
            && name
                .split_whitespace()
                .any(|t| matches!(t, "tall" | "taller" | "high" | "higher"))
        {
            terms.push("height".to_owned());
        }
        let measure = terms.iter().find(|word| is_measure(word))?;
        let conflicting = |word: &String| is_measure(word) && word != measure;
        if terms.iter().any(conflicting)
            || slider.as_ref().is_some_and(|control| {
                !control.contains(measure) || control.iter().any(conflicting)
            })
        {
            return None;
        }
        Some(Self::Size { terms, slider, mm })
    }
}

#[derive(Default, Debug, serde::Serialize)]
pub(in crate::modeling) struct Corrections {
    parameters_mm: BTreeMap<String, f64>,
    requirements_mm: BTreeMap<String, Target>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    derived_bore_walls_mm: BTreeMap<String, f64>,
    #[serde(skip)]
    maker_turn: bool,
    #[serde(skip)]
    derived_diameter: Option<String>,
    #[serde(skip)]
    high_end: bool,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Target {
    Extent(f64),
    Position(f64),
    Offset(f64),
    BoreDiameter(f64),
    MinimumWall(f64),
}

fn verified(row: &CheckResult) -> bool {
    row.status == CheckStatus::Pass
        && row.data["met"] == true
        && row.data["provenance"] == "measured"
}

fn decimal(row: &Value, field: &str) -> Option<f64> {
    row[field]
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
}

fn links(row: &CheckResult) -> impl Iterator<Item = &str> {
    row.data["params"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn contains_all(names: &[String], selector: &[String]) -> bool {
    selector.iter().all(|term| names.contains(term))
}

fn matches_extent(row: &CheckResult, selector: &[String]) -> bool {
    let a = &row.data;
    if a["requirement_kind"] != "dimension" || !matches!(a["axis"].as_str(), Some("x" | "y" | "z"))
    {
        return false;
    }
    let mut names = terms(&format!(
        "{} {}",
        row.part.as_deref().unwrap_or_default(),
        a["requirement"].as_str().unwrap_or_default()
    ));
    let has = |word: &str| selector.iter().any(|t| t == word);
    if has("height") && selector.iter().any(|t| t != "height") {
        if a["axis"] != "z" {
            return false;
        }
        // The saved geometry can identify the high end even when the
        // measurement has an arbitrary name. Never infer it from Z alone.
        let named = |word: &str| names.iter().any(|t| t == word);
        if has("upper")
            && has("end")
            && ((named("max") && (named("height") || named("z"))) || a["sloped_top"].is_object())
        {
            names.extend(["upper".to_owned(), "end".to_owned()]);
        }
        names.push("height".to_owned());
    }
    contains_all(&names, selector)
}

impl DesignTurn {
    /// Preview only targets the existing resolver identifies on the saved design.
    /// No candidate data or old chat text here. Publication still rechecks the full edit.
    pub(crate) fn linked_targets(&self, before: &EngineResult) -> Option<String> {
        if self.baseline().is_some()
            || !before.design_eligible()
            // Resolve one kind of edit only. Mixed instructions can conflict.
            || self.requests.is_empty() == self.directives.is_empty()
            || self.directives.values().any(|d| matches!(d, Directive::Ambiguous))
        {
            return None;
        }
        let edits = Corrections::resolve(self, before);
        if edits.requirements_mm.is_empty() {
            return None;
        }
        // Never truncate a numeric target or show a partial set of linked edits.
        let data = serde_json::to_string(&edits).ok()?;
        (data.len() <= 1_200).then_some(data)
    }
}

impl Corrections {
    pub(in crate::modeling) fn is_empty(&self) -> bool {
        self.parameters_mm.is_empty() && self.requirements_mm.is_empty()
    }

    pub(super) fn resolve(maker: &DesignTurn, before: &EngineResult) -> Self {
        let mut edits = Self {
            maker_turn: true,
            ..Self::default()
        };
        for (name, instruction) in &maker.directives {
            if let Directive::Set { value, unit } | Directive::Lock { value, unit } = instruction
                && unit == "mm"
                && before
                    .param_specs
                    .get(name)
                    .is_some_and(|spec| spec.unit == "mm" && spec.provenance == "measured")
            {
                edits.parameters_mm.insert(name.clone(), *value);
            }
        }
        if maker.requests.is_empty()
            && let Some((name, Directive::Set { value, unit })) = unique(maker.directives.iter())
            && unit == "mm"
            && !before.param_specs.contains_key(name)
            && let Some(Request::Size { terms, mm, .. }) = Request::named_size(name, *value, None)
        {
            edits.resize(before, &terms, mm, None);
        }
        if let [request] = maker.requests.as_slice()
            && maker.directives.is_empty()
        {
            match request {
                Request::Size { terms, slider, mm } => {
                    edits.resize(before, terms, *mm, slider.as_deref())
                }
                Request::BoreClearance { part, mm, widening } => {
                    edits.bore_clearance(before, part.as_deref(), *mm, *widening);
                }
                Request::MinimumWall { part, mm } => {
                    if let Some(row) = unique(requirements(before).filter(|r| {
                        r.part.as_ref() == Some(part) && r.data["requirement_kind"] == "wall_min"
                    })) && verified(row)
                        && let Some(id) = row.data["requirement"].as_str()
                    {
                        edits
                            .requirements_mm
                            .insert(id.to_owned(), Target::MinimumWall(*mm));
                    }
                }
            }
        }
        for old in requirements(before).filter(|r| verified(r)) {
            if let Some(id) = old.data["requirement"].as_str()
                && !matches!(maker.directives.get(id), Some(Directive::Extent { .. }))
                && let Some(target) = edits.dependent(maker, before, old)
            {
                edits.requirements_mm.insert(id.to_owned(), target);
            }
        }
        edits
    }

    fn resize(
        &mut self,
        before: &EngineResult,
        selector: &[String],
        mm: f64,
        slider: Option<&[String]>,
    ) {
        // "The high end" must pick one measured maximum, even when
        // multiple parts happen to share a control or the same value.
        let high_end = ["upper", "end", "height"]
            .iter()
            .all(|word| selector.iter().any(|t| t == word));
        self.high_end = high_end;
        if high_end
            && requirements(before)
                .filter(|row| matches_extent(row, selector))
                .nth(1)
                .is_some()
        {
            return;
        }
        // The named control must identify a saved input. A matching dimension
        // alone cannot turn a request to use a slider into a contract rewrite.
        let inputs = before.param_specs.iter().filter(|(name, spec)| {
            let own = terms(&format!("{name} {}", spec.label.to_ascii_lowercase()));
            if slider.is_some_and(|control| !contains_all(&own, control)) {
                return false;
            }
            if contains_all(&own, selector) {
                return true;
            }
            requirements(before).any(|row| {
                if !links(row).any(|key| key == *name) {
                    return false;
                }
                let mut scoped = own.clone();
                scoped.extend(terms(row.part.as_deref().unwrap_or_default()));
                contains_all(&scoped, selector)
                    || (links(row).count() == 1
                        && !own
                            .iter()
                            .any(|word| is_measure(word) && !selector.contains(word))
                        && matches_extent(row, selector)
                        && verified(row)
                        && before
                            .params
                            .get(*name)
                            .copied()
                            .is_some_and(|v| decimal(&row.data, "value_decimal") == Some(v)))
            })
        });
        let dimensions = requirements(before)
            .filter(|row| links(row).next().is_none() && matches_extent(row, selector));
        let mut inputs = inputs.peekable();
        let mut dimensions = dimensions.peekable();
        if inputs.peek().is_none() && slider.is_none() {
            if let Some(row) = unique(dimensions)
                && verified(row)
                && let Some(id) = row.data["requirement"].as_str()
            {
                self.requirements_mm
                    .insert(id.to_owned(), Target::Extent(mm));
            }
        } else if dimensions.peek().is_none()
            && let Some((name, spec)) = unique(inputs)
            && spec.provenance == "measured"
            && spec.unit == "mm"
            && !(high_end
                && requirements(before).any(|r| {
                    r.data["requirement_kind"] == "dimension"
                        && r.data["axis"] != "z"
                        && links(r).any(|key| key == name)
                }))
        {
            self.parameters_mm.insert(name.clone(), mm);
        }
    }

    /// A direct slider operation runs the saved source. Some older designs
    /// have no declared dependency for the outside size. Require the named
    /// control and part, one matching span before, and its actual movement
    /// after. A rewritten program cannot supply evidence for this path.
    pub(super) fn direct_slider(
        &mut self,
        maker: &DesignTurn,
        before: &EngineResult,
        after: &EngineResult,
        parameter: &str,
    ) -> Option<()> {
        let [
            Request::Size {
                terms: target,
                slider: Some(control),
                mm,
            },
        ] = maker.requests.as_slice()
        else {
            return None;
        };
        if !self.is_empty()
            || !maker.directives.is_empty()
            || control.is_empty()
            || requirements(before).any(|r| links(r).any(|name| name == parameter))
        {
            return None;
        }
        let (name, spec) = unique(before.param_specs.iter().filter(|(name, spec)| {
            let own = terms(&format!("{name} {}", spec.label.to_ascii_lowercase()));
            contains_all(&own, control)
        }))?;
        if name != parameter
            || spec.unit != "mm"
            || spec.provenance != "measured"
            || after.params.get(name) != Some(mm)
            || before.parts.len() != after.parts.len()
        {
            return None;
        }
        // Qualifiers such as "rear" belong to the named part, even when
        // they also occur in the label of the selected control.
        let scope: Vec<_> = target.iter().filter(|t| !is_measure(t)).cloned().collect();
        if scope.is_empty()
            || !target.iter().any(|word| {
                matches!(
                    word.as_str(),
                    "width" | "height" | "depth" | "length" | "thickness"
                )
            })
        {
            return None;
        }
        let old = unique(before.parts.iter().filter(|p| terms(&p.name) == scope))?;
        let new = unique(after.parts.iter().filter(|p| p.name == old.name))?;
        if ![old, new]
            .iter()
            .all(|p| p.is_valid && p.is_manifold && p.solids == 1)
        {
            return None;
        }
        let current = *before.params.get(name)?;
        let span = |i: usize| old.bbox.max[i] - old.bbox.min[i];
        let axis = unique((0..3).filter(|&i| (span(i) - current).abs() <= 1e-6))?;
        for i in 0..3 {
            let expected = if i == axis { *mm } else { span(i) };
            if (new.bbox.max[i] - new.bbox.min[i] - expected).abs() > 1e-6 {
                return None;
            }
        }
        self.parameters_mm.insert(name.clone(), *mm);
        Some(())
    }

    fn dependent(
        &self,
        maker: &DesignTurn,
        before: &EngineResult,
        old: &CheckResult,
    ) -> Option<Target> {
        let a = &old.data;
        let name = unique(links(old).filter(|key| self.parameters_mm.contains_key(*key)))?;
        let current = *before.params.get(name)?;
        let value = self.parameters_mm[name];
        if current == value {
            return None;
        }
        match a["requirement_kind"].as_str()? {
            "dimension"
                if links(old).count() == 1
                    && a["axis"].is_string()
                    && decimal(a, "value_decimal") == Some(current) =>
            {
                Some(Target::Extent(value))
            }
            // A size inferred from prose must never move a datum. The maker must
            // name the sole measured input that already equals this coordinate.
            "position" | "offset"
                if matches!(
                    maker.directives.get(name),
                    Some(Directive::Set { .. } | Directive::Lock { .. })
                ) && a["params"].as_array()?.len() == 1
                    && matches!(a["axis"].as_str(), Some("x" | "y" | "z"))
                    && decimal(a, "value_decimal") == Some(current) =>
            {
                match a["requirement_kind"].as_str()? {
                    "position" if matches!(a["bound"].as_str(), Some("min" | "max")) => {
                        Some(Target::Position(value))
                    }
                    "offset"
                        if matches!(a["parts"].as_array()?.as_slice(), [a,b] if a.is_string() && b.is_string() && a!=b)
                            && a["bounds"].as_array().is_some_and(|v| {
                                v.len() == 2
                                    && v.iter().all(|b| {
                                        matches!(b.as_str(), Some("min" | "max" | "center"))
                                    })
                            }) =>
                    {
                        Some(Target::Offset(value))
                    }
                    _ => None,
                }
            }
            "through_bore" if name.ends_with("radial_clearance") => {
                clearance::linked_target(before, old, name, current, value)
                    .map(Target::BoreDiameter)
            }
            _ => None,
        }
    }

    /// A decimal shaft size plus two gaps can round differently from the
    /// literal diameter. Permit only machine roundoff on the derived input.
    pub(super) fn same_parameter(&self, name: &str, expected: f64, actual: f64) -> bool {
        expected == actual
            || (self.derived_diameter.as_deref() == Some(name)
                && actual.is_finite()
                && actual > 0.
                && expected.to_bits().abs_diff(actual.to_bits()) <= 2)
    }

    pub(super) fn parameter(&self, name: &str) -> Option<f64> {
        self.parameters_mm.get(name).copied()
    }

    pub(super) fn check(
        &self,
        before: &EngineResult,
        old: &CheckResult,
        after: &EngineResult,
    ) -> Option<Result<(), String>> {
        let a = &old.data;
        let id = a["requirement"].as_str()?;
        let target = self.requirements_mm.get(id);
        if self.maker_turn
            && target.is_none()
            && verified(old)
            && a["requirement_kind"] == "wall_min"
            && let Some(part) = &old.part
            && let Some(limit) = a["value"].as_f64()
            && requirements(after).any(|row| {
                row.data["requirement"] == id
                    && row.data["value"]
                        .as_f64()
                        .is_some_and(|value| value < limit)
            })
        {
            return Some(Err(format!(
                "Keep {id} at {limit} mm across the whole {part}. A local cut does not change the part-wide minimum. Preserve that floor or use a shallower cut. Only the maker can set a new minimum wall for {part}."
            )));
        }
        let target = target?;
        let valid = requirements(after).any(|next| {
            let b = &next.data;
            if !verified(next)
                || old.part != next.part
                || ![
                    "requirement",
                    "requirement_kind",
                    "parts",
                    "params",
                    "reference",
                    "axis",
                    "tolerance",
                ]
                .iter()
                .all(|key| a[*key] == b[*key])
            {
                return false;
            }
            match target {
                Target::Extent(value) | Target::Position(value) | Target::Offset(value) => {
                    // The witness excludes the upper height. All other
                    // coordinates and the direction of rise must survive.
                    if self.high_end
                        && a["sloped_top"].is_object()
                        && a["sloped_top"] != b["sloped_top"]
                    {
                        return false;
                    }
                    let Some(tol) = decimal(a, "tolerance_decimal") else {
                        return false;
                    };
                    (!matches!(target, Target::Position(_))
                        || (tol > 0.0 && a["bound"] == b["bound"]))
                        && (!matches!(target, Target::Offset(_))
                            || (tol > 0.0 && a["bounds"] == b["bounds"]))
                        && decimal(b, "value_decimal") == Some(*value)
                        && decimal(b, "tolerance_decimal") == Some(tol)
                        && decimal(b, "actual_decimal")
                            .is_some_and(|v| (*value - tol..=*value + tol).contains(&v))
                }
                Target::BoreDiameter(d) => {
                    ["length", "center", "measured_center", "position_tolerance"]
                        .iter()
                        .all(|key| a[*key] == b[*key])
                        && b["diameter"].as_f64().is_some_and(|v| (v - d).abs() < 1e-8)
                        && b["through"] == true
                        && b["wall_complete"] == true
                        && clearance::preserved(before, old, after, next)
                        && match self.derived_bore_walls_mm.get(id) {
                            Some(wall) => clearance::full_wall(after, next)
                                .is_some_and(|actual| (actual - wall).abs() < 1e-8),
                            None => a["min_wall"] == b["min_wall"],
                        }
                }
                Target::MinimumWall(w) => {
                    b["min_wall"] == b["value"]
                        && b["value"].as_f64() == Some(*w)
                        && b["measured"].as_u64().is_some_and(|n| n > 0)
                        && b["thinnest"].as_f64().is_some_and(|v| v >= *w)
                }
            }
        });
        let (field, value) = match target {
            Target::Extent(v) => ("extent", v),
            Target::Position(v) => ("coordinate", v),
            Target::Offset(v) => ("signed offset", v),
            Target::BoreDiameter(v) => ("bore diameter", v),
            Target::MinimumWall(v) => ("part-wide minimum wall", v),
        };
        Some(if valid {
            Ok(())
        } else {
            Err(format!(
                "Apply the maker's edit to {id} ({field} {value} mm). Update the slider, contract and geometry together. Keep its links, part, axis and tolerances and verify the result."
            ))
        })
    }
}
