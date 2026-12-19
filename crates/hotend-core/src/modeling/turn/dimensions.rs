//! A second look at explicit lengths a script might never have declared.
//! Keep only numbers, never maker prose. A value match is not proof of intent,
//! so this can prompt inspection but cannot authorize edits or certify a design.

use super::{CheckStatus, EngineResult};

#[derive(Default, Debug)]
pub(super) struct Mentions(Vec<f64>);

impl Mentions {
    /// Decimal millimetres, including a shared suffix as in 60 x 40 x 8 mm.
    /// Do not reinterpret fractions, unit ratios, identifiers or ambiguous units.
    pub(super) fn observe(&mut self, line: &str) {
        if line.contains(['`', '"']) || line.trim_start().starts_with('>') {
            return;
        }
        let lower = line.to_ascii_lowercase();
        for (index, _) in lower.match_indices("mm") {
            let suffix = &lower[index + 2..];
            if suffix.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | '^')) {
                continue;
            }
            let mut end = lower[..index].trim_end();
            for _ in 0..3 {
                if self.0.len() >= 64 {
                    return;
                }
                let left = end.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
                let Ok(mm) = end[left.len()..].parse::<f64>() else {
                    break;
                };
                if !mm.is_finite() || !(0.000001..=1e6).contains(&mm) {
                    break;
                }
                let prefix = left.trim_end();
                let previous = prefix
                    .strip_suffix(['x', '×'])
                    .map(str::trim_end)
                    .filter(|s| s.ends_with(|c: char| c.is_ascii_digit()));
                if previous.is_none()
                    && (prefix.ends_with('/')
                        || left.ends_with(|c: char| {
                            c.is_alphanumeric() && c != 'ø' && c != 'Ø'
                                || matches!(c, '_' | ',' | '-' | '−')
                        }))
                {
                    break;
                }
                if !self.0.contains(&mm) {
                    self.0.push(mm);
                }
                let Some(before) = previous else { break };
                end = before;
            }
        }
    }

    pub(super) fn hint(&self, result: &EngineResult) -> Option<String> {
        if self.0.is_empty() || result.parts.is_empty() {
            return None;
        }
        let mut traced: Vec<f64> = Vec::new();
        for row in &result.checks {
            let d = &row.data;
            if row.id != "contract"
                || row.status != CheckStatus::Pass
                || d["kind"] != "requirement"
                || d["met"] != true
            {
                continue;
            }
            if matches!(
                d["requirement_kind"].as_str(),
                Some("dimension" | "position" | "offset")
            ) && let Some(target) = d["value_decimal"]
                .as_str()
                .and_then(|v| v.parse::<f64>().ok())
            {
                traced.push(target);
            }
            for name in d["params"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
            {
                if result.param_specs.get(name).is_some_and(|s| s.unit == "mm")
                    && let Some(value) = result.params.get(name)
                {
                    traced.push(*value);
                }
            }
        }
        let missing: Vec<_> = self
            .0
            .iter()
            .filter(|mm| !traced.iter().any(|x| (x - **mm).abs() < 1e-9))
            .take(8)
            .map(f64::to_string)
            .collect();
        if missing.is_empty() {
            return None;
        }
        Some(format!(
            "Dimension cross-check (mm): {}. No direct match in passing length targets or linked mm sliders. Reconcile relevant values with the requested features using measured geometry or a derivation. Ignore incidental values. No new input needed.\n",
            missing.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_decimal_lengths_with_shared_units_and_ignores_non_lengths() {
        let mut m = Mentions::default();
        for text in [
            "stock 55×20 x 4.5 mm, a .35mm gap and Ø8 MM.",
            "8 mm. 30 mm2 150 mm³ 6mm/s 1/2 mm 1,200mm M24mm 4mm^2",
            "> 15 mm",
            "`example 31mm`",
            "47mm_per_s",
        ] {
            m.observe(text);
        }
        assert_eq!(m.0, [4.5, 20., 55., 0.35, 8.]);
    }

    #[test]
    fn untrusted_lengths_are_bounded() {
        let mut m = Mentions::default();
        m.observe(&(1..=500).map(|i| format!("{i}mm ")).collect::<String>());
        assert_eq!(m.0.len(), 64);
    }
}
