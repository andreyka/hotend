//! Decisions about a CAD revision. The worker and stored version status continue
//! to include *all* blocking checks. Only design operations use this policy.
use super::{CheckResult, CheckSeverity, CheckStatus, EngineResult, EngineStatus, SweepSample};

fn print_id(id: &str) -> bool {
    matches!(
        id,
        "fits_build_volume" | "min_wall" | "bed_contact" | "overhangs" | "small_features"
    )
}

impl SweepSample {
    /// A sweep records failures but lacks the per-part evidence of a full
    /// build. This label cannot promote the sample to a verified design.
    pub(crate) fn only_print_findings(&self) -> bool {
        self.status == "check_error"
            && !self.failed.is_empty()
            && self.failed.iter().all(|f| print_id(&f.check))
            && self
                .requirements
                .iter()
                .all(|r| r.status != CheckStatus::Fail && r.met != Some(false))
    }
}

impl CheckResult {
    /// Only process checks go here. A user-specified wall or envelope stays
    /// a contract row and belongs to the design.
    pub fn is_print_check(&self) -> bool {
        print_id(&self.id)
    }

    /// Whole-version comparison only. A byte-bound export of a subset cannot
    /// establish anything about the rest of a version.
    fn version_files(&self) -> bool {
        self.id == crate::modeling::readback::CHECK_ID
            && self.part.is_none()
            && self.severity == CheckSeverity::Error
            && self.data.is_object()
            && self.data.get("sha256").is_none()
    }

    /// Evidence for CAD review only. A pass from before per-format reporting
    /// covered both files. New rows must agree with the combined verdict.
    pub fn step_verified(&self) -> bool {
        if self.status != CheckStatus::Pass {
            return self.viewer_only_failure();
        }
        self.version_files()
            && self
                .data
                .get("could_not_run")
                .is_none_or(|flag| flag == false)
            && self
                .data
                .get("formats")
                .is_none_or(|formats| formats["step"] == "pass" && formats["threemf"] == "pass")
    }

    /// A failed comparison that *explicitly* verified the STEP alone. This
    /// never clears the 3MF, the combined result, or a manufacturing check.
    pub fn viewer_only_failure(&self) -> bool {
        let formats = &self.data["formats"];
        self.version_files()
            && self.status == CheckStatus::Fail
            && formats["step"] == "pass"
            && match formats["threemf"].as_str() {
                Some("fail") => self
                    .data
                    .get("could_not_run")
                    .is_none_or(|flag| flag == false),
                Some("unverified") => self.data["could_not_run"] == true,
                _ => false,
            }
    }

    /// A crashed check cannot establish a printer limitation.
    pub(crate) fn blocks_design(&self) -> bool {
        self.status == CheckStatus::Fail
            && !self.viewer_only_failure()
            && (!self.is_print_check() || self.data["could_not_run"] == true)
    }
}

impl EngineResult {
    /// Only suggest a split for a single verified body whose own reach
    /// measurement failed. An export and a prepared orientation still have
    /// to demonstrate that the cut is useful on the selected printer.
    pub fn is_split_candidate(&self) -> bool {
        let [part] = self.parts.as_slice() else {
            return false;
        };
        self.status == EngineStatus::CheckError
            && self.design_eligible()
            && self
                .checks
                .iter()
                .filter(|c| c.status == CheckStatus::Fail)
                .all(|c| c.id == "fits_build_volume" && c.part.as_ref() == Some(&part.name))
    }

    /// May a built design go on to review, editing or comparison? This says
    /// nothing about user intent, export integrity or permission to print.
    /// Do not promote a partial, malformed or unexplained check_error.
    pub fn design_eligible(&self) -> bool {
        if self.error.is_some() || self.checks.iter().any(CheckResult::blocks_design) {
            return false;
        }
        match self.status {
            EngineStatus::Ok => !self
                .checks
                .iter()
                .any(|c| c.status == CheckStatus::Fail && !c.viewer_only_failure()),
            EngineStatus::CheckError => {
                self.checks.iter().any(|c| {
                    c.is_print_check()
                        && c.status == CheckStatus::Fail
                        && c.severity == CheckSeverity::Error
                }) && !self.parts.is_empty()
                    && self.parts.iter().all(|part| {
                        part.solids == 1
                            && part.is_valid
                            && part.is_manifold
                            && part.volume > 0.0
                            && ["valid_solid", "manifold", "single_solid_per_part"]
                                .iter()
                                .all(|id| {
                                    self.checks.iter().any(|c| {
                                        c.id == *id
                                            && c.part.as_ref() == Some(&part.name)
                                            && c.status == CheckStatus::Pass
                                            && c.data["could_not_run"] != true
                                    })
                                })
                    })
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_profile_limit_does_not_hide_a_failed_sweep_target() -> Result<(), serde_json::Error> {
        let sample: SweepSample = serde_json::from_value(json!({
            "params":{"width":400.0}, "status":"check_error",
            "failed":[{"check":"fits_build_volume","message":"reach"}]
        }))?;
        assert!(sample.only_print_findings());
        let mut mixed = sample.clone();
        mixed.requirements = serde_json::from_value(json!([{
            "id":"width","status":"warn","met":false,"message":"target missed"
        }]))?;
        assert!(!mixed.only_print_findings());
        let mut other = sample;
        other.failed[0].check = "unknown".into();
        assert!(!other.only_print_findings());
        Ok(())
    }
}
