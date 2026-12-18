//! Prefer an independently verified alternative only for meaningful improvements.
//! A pose is never a way around print settings proof, reach or a requested orientation.
use crate::slicer::{SliceSummary, ToolpathAssessment};

/// Score only independently verified output from the real backend.
pub fn evidence(summary: &SliceSummary) -> Option<Performance> {
    if !summary
        .warnings
        .iter()
        .any(|w| w.code == "print_settings_proven")
        || summary.warnings.iter().any(|w| w.code == "fake_slicer")
        || summary.layers == 0
        || summary.status != "ok"
    {
        return None;
    }
    Performance::from_paths(
        summary.toolpath.as_ref()?,
        summary
            .warnings
            .iter()
            .any(|w| w.code == "toolpath_dimensions"),
        summary.filament.iter().map(|f| f.grams).sum(),
        summary.time_s,
    )
}

#[derive(Debug, Clone, Copy)]
pub struct Performance {
    pub contact_mm2: f64,
    pub unsupported: u32,
    pub uncovered: u32,
    pub dimensions_flagged: bool,
    pub grams: f64,
    pub seconds: f64,
}

impl Performance {
    /// Missing coverage is not a zero. In particular, a failed reconstruction
    /// cannot win on a fast time, or on the absence of warnings.
    pub fn from_paths(
        paths: &ToolpathAssessment,
        dimensions_flagged: bool,
        grams: f64,
        seconds: f64,
    ) -> Option<Self> {
        let contact_mm2 = paths.first_layer_contact_mm2?;
        if ![contact_mm2, grams, seconds]
            .iter()
            .all(|n| n.is_finite() && *n > 0.)
            || paths.pieces_expected != 1
            || paths.pieces_compared != 1
            || paths.max_size_delta_mm.is_none()
            || paths.max_position_delta_mm.is_none()
        {
            return None;
        }
        Some(Self {
            contact_mm2,
            unsupported: paths.unsupported_islands?,
            // No brim is a valid plan. Only penalize a measured coverage gap.
            uncovered: paths.islands_without_brim.unwrap_or_default(),
            dimensions_flagged,
            grams,
            seconds,
        })
    }

    /// Both candidates must already have passed the same hard checks. Guard
    /// against a new defect before comparing stability or material costs.
    pub fn prefer_original(self, original: Self) -> Option<&'static str> {
        if original.unsupported > self.unsupported
            || (original.dimensions_flagged && !self.dimensions_flagged)
            || original.uncovered > self.uncovered
        {
            return None;
        }
        // Avoid trading away an order of magnitude in bearing area for speed.
        // The absolute floor is the orienter's minimum useful stand area.
        let small = |a: Self, b: Self| {
            a.contact_mm2 < 20. && b.contact_mm2 >= 20. || a.contact_mm2 * 4. < b.contact_mm2
        };
        if small(original, self) {
            return None;
        }
        if original.unsupported < self.unsupported {
            return Some("fewer unsupported wall islands");
        }
        if self.dimensions_flagged && !original.dimensions_flagged {
            return Some("closer agreement with the model dimensions");
        }
        if original.uncovered < self.uncovered {
            return Some("better brim coverage");
        }
        if small(self, original)
            && original.grams <= 1.1 * self.grams
            && original.seconds <= 1.1 * self.seconds
        {
            return Some("more first-layer contact");
        }
        // Ignore run-to-run estimator noise. Limit regressions on the other cost.
        if original.seconds < 0.95 * self.seconds && original.grams <= 1.02 * self.grams {
            return Some("a shorter estimated print");
        }
        if original.grams < 0.95 * self.grams && original.seconds <= 1.02 * self.seconds {
            return Some("less estimated filament");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Performance {
        Performance {
            contact_mm2: 125.,
            unsupported: 0,
            uncovered: 0,
            dimensions_flagged: false,
            grams: 100.,
            seconds: 2000.,
        }
    }
    #[test]
    fn faster_does_not_buy_a_new_defect() {
        let fast = Performance {
            seconds: 1000.,
            ..base()
        };
        assert!(base().prefer_original(fast).is_some());
        for problem in [
            Performance {
                unsupported: 1,
                ..fast
            },
            Performance {
                dimensions_flagged: true,
                ..fast
            },
            Performance {
                uncovered: 1,
                ..fast
            },
            Performance {
                contact_mm2: 15.,
                ..fast
            },
            Performance {
                grams: 120.,
                ..fast
            },
        ] {
            assert_eq!(base().prefer_original(problem), None);
        }
    }
    #[test]
    fn protect_contact_and_ignore_noise() {
        assert_eq!(
            base().prefer_original(Performance {
                seconds: 1980.,
                ..base()
            }),
            None
        );
        assert!(
            Performance {
                contact_mm2: 12.,
                ..base()
            }
            .prefer_original(base())
            .is_some()
        );
        assert!(Performance::from_paths(&ToolpathAssessment::default(), false, 1., 1.).is_none());
    }
}
