//! Older builds could report a wall requirement as met despite finding a thin
//! patch. Correct the in-memory evidence used for display and printing. Keep
//! the original version files and database entries intact for inspection.

use crate::engine::{CheckSeverity, CheckStatus, EngineResult, EngineStatus};
use crate::store::{Version, VersionStatus};

pub(super) fn correct(version: &mut Version, result: &mut EngineResult) {
    for row in &mut result.checks {
        let data = &row.data;
        if row.id != "contract"
            || !matches!(row.status, CheckStatus::Pass | CheckStatus::Warn)
            || data["kind"] != "requirement"
            || data["requirement_kind"] != "wall_min"
            || data["met"] != true
        {
            continue;
        }
        let (Some(id), Some(thickness), Some(minimum), Some(area)) = (
            data["requirement"]
                .as_str()
                .filter(|id| crate::util::is_model_name(id)),
            data["thinnest"].as_f64(),
            data["min_wall"].as_f64(),
            data["thin_area"].as_f64(),
        ) else {
            continue;
        };
        // A positive thin area already accounts for the sampler's tolerance.
        // The stored area can itself round to zero, so also catch a clear
        // shortfall allowing 0.001 mm tolerance plus four-decimal rounding.
        if thickness >= minimum || (area <= 0.0 && thickness >= minimum - 0.0011) {
            continue;
        }
        let estimate = data["provenance"] == "guessed" || data["question"].is_object();
        let action = if estimate {
            "Rebuild after adjusting the wall or its estimated minimum."
        } else {
            "Correct the wall and rebuild before printing."
        };
        row.message = format!(
            "Requirement '{id}' is not met. An earlier check accepted a {thickness} mm wall \
             below the {minimum} mm minimum. {action}"
        );
        if let Some(brief) = &mut result.use_brief {
            for item in &mut brief.characteristics {
                if item.proof.as_ref().is_some_and(|proof| {
                    proof.kind == "requirement" && proof.reference.as_deref() == Some(id)
                }) {
                    item.state = "not_met".into();
                    item.next = Some(action.into());
                }
            }
        }
        row.data["met"] = false.into();
        row.severity = CheckSeverity::Error;
        if estimate {
            row.status = CheckStatus::Warn;
        } else {
            row.status = CheckStatus::Fail;
            result.status = EngineStatus::CheckError;
            version.status = VersionStatus::CheckError;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};

    use super::*;
    use crate::slicing::{SliceFailure, Slicing};
    use crate::testutil::offline_version;

    fn old_result() -> Value {
        let mut result = super::super::use_source_tests::result();
        result["checks"] = json!([{
            "id": "contract", "status": "pass", "severity": "error", "part": "plate",
            "message": "Requirement 'target' (measured) is met: a wall is only 1.00 mm thick.",
            "data": {
                "kind": "requirement", "requirement_kind": "wall_min", "requirement": "target",
                "provenance": "measured", "question": null, "met": true,
                "min_wall": 1.5, "value": 1.5, "thinnest": 1.0, "thin_area": 0.64
            }
        }]);
        result["use_brief"]["characteristics"] = json!([{
            "id": "floor", "what": "A 1.5 mm floor", "what_cut": false,
            "feature": "floor", "feature_cut": false, "part": "plate",
            "proof": {"kind": "requirement", "ref": "target", "aspect": null,
                      "why": null, "why_cut": false},
            "state": "checked", "by": "contract:target", "next": null
        }]);
        result
    }

    #[tokio::test]
    async fn corrected_wall_blocks_slicing_without_rewriting_history() {
        let saved = old_result();
        let (_tmp, modeler, project) = offline_version(&saved);
        let detail = modeler.version_detail(&project, 1).unwrap();
        let check = &detail.result.checks[0];
        assert_eq!(detail.version.status, VersionStatus::CheckError);
        assert_eq!(detail.result.status, EngineStatus::CheckError);
        assert_eq!(check.status, CheckStatus::Fail);
        assert_eq!(check.data["met"], false);
        assert!(check.message.contains("rebuild"));
        let brief = detail.result.use_brief.unwrap();
        assert_eq!(brief.characteristics[0].state, "not_met");
        assert_eq!(
            modeler.store().version(&project, 1).unwrap().status,
            VersionStatus::Ok
        );
        assert_eq!(
            std::fs::read_to_string(detail.dir.join("result.json")).unwrap(),
            saved.to_string()
        );
        let slicing = Slicing::new(modeler);
        assert!(matches!(
            slicing
                .slice_current(
                    &crate::jobs::JobScope::default(),
                    &project,
                    1,
                    "test",
                    None,
                    None
                )
                .await,
            Err(SliceFailure::FailedChecks { version: 1 })
        ));
    }

    #[test]
    fn a_guessed_wall_or_input_is_still_advisory() {
        for guessed_target in [true, false] {
            let mut saved = old_result();
            let check = &mut saved["checks"][0];
            check["status"] = json!("warn");
            if guessed_target {
                check["data"]["provenance"] = json!("guessed");
            } else {
                check["data"]["question"] = json!({"guessed_params": ["floor"]});
            }
            let (_tmp, modeler, project) = offline_version(&saved);
            let detail = Slicing::new(modeler)
                .printable_version(&project, 1)
                .unwrap();
            assert_eq!(detail.result.status, EngineStatus::Ok);
            assert_eq!(detail.result.checks[0].status, CheckStatus::Warn);
            assert_eq!(detail.result.checks[0].data["met"], false);
            assert_eq!(
                detail.result.use_brief.unwrap().characteristics[0].state,
                "not_met"
            );
        }
    }

    #[test]
    fn a_tolerance_pass_or_unrelated_check_stays_as_recorded() {
        let mut saved = old_result();
        let mut other = saved["checks"][0].clone();
        other["data"]["requirement_kind"] = json!("through_bore");
        saved["checks"][0]["data"]["thinnest"] = json!(1.4995);
        saved["checks"][0]["data"]["thin_area"] = json!(0.0);
        saved["checks"].as_array_mut().unwrap().push(other);
        let (_tmp, modeler, project) = offline_version(&saved);
        let detail = Slicing::new(modeler)
            .printable_version(&project, 1)
            .unwrap();
        assert_eq!(detail.result.status, EngineStatus::Ok);
        assert_eq!(
            serde_json::to_value(detail.result.checks).unwrap(),
            saved["checks"]
        );
        assert_eq!(
            detail.result.use_brief.unwrap().characteristics[0].state,
            "checked"
        );
    }
}
