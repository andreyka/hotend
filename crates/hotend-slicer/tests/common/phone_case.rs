//! The sample phone case in Generic TPU through the core's facade, as the app makes it: settings,
//! build, prepare, plan and slice. Shared by the test with the stand-in slicer and the one
//! with the real Bambu Studio.

use std::sync::Arc;

use hotend_core::{
    Core, CoreConfig, MemorySecretStore, PreviewsMode, PrintPlanView, SecretBackend, Settings,
    SliceOutcome,
};
use hotend_slicer::Programs;

const MODEL: &str =
    include_str!("../../../../python/tests/models/scenarios/sample-phone-case/model.py");

/// A core with an empty data folder of its own and the settings of a Generic TPU print: the
/// Bambu Lab X2D, the Textured PEI plate, the spool in the outside holder of the main nozzle.
/// `None` after printing why, only where a skip is allowed.
pub async fn tpu_core(
    test: &str,
    programs: Programs,
    change: impl FnOnce(&mut Settings),
) -> Option<(tempfile::TempDir, Core)> {
    if !super::sandbox_ready(test) {
        return None;
    }
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => {
            let problem = format!("no Python environment ({error})");
            if std::env::var_os("HOTEND_TEST_ALLOW_SKIP").is_some_and(|v| v == "1") {
                println!("SKIPPED {test}: {problem}");
                return None;
            }
            panic!("{test} cannot run: {problem} (set HOTEND_TEST_ALLOW_SKIP=1 to skip instead)");
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, programs).unwrap();
    let mut settings = Settings {
        printer_id: "bambu-x2d".to_owned(),
        plate_type: Some("textured-pei".to_owned()),
        previews: PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings.material.id = "tpu-generic".to_owned();
    settings.material.family = "TPU".to_owned();
    settings.material.density_g_cm3 = Some(1.24);
    settings.spool.slot = "external_main".to_owned();
    change(&mut settings);
    core.settings_set(settings).await.unwrap();
    Some((tmp, core))
}

/// The phone case, sliced.
pub struct PhoneCase {
    pub project: String,
    pub plan: PrintPlanView,
    pub slice: SliceOutcome,
}

/// Builds, prepares and slices the case, and checks the plan on the way: what the app shows a
/// person before they slice.
pub async fn phone_case(core: &Core) -> PhoneCase {
    let project = core.project_create("Phone case").await.unwrap().id;
    let built = core
        .model_build(&project, None, MODEL, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let prepared = core
        .prepare_run(&project, None, Default::default())
        .await
        .unwrap();
    assert_eq!(prepared.material_id, "tpu-generic");

    let plan = core.print_plan_get(&project, None, None).await.unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    let decision = |field: &str| {
        plan.decisions
            .iter()
            .find(|decision| serde_json::json!(decision)["field"] == field)
            .map(|decision| serde_json::json!(decision)["value"].clone())
            .unwrap_or_else(|| panic!("no decision on {field}"))
    };
    assert_eq!(decision("setup.plate_type"), "textured-pei");
    assert_eq!(decision("filament.spool"), "external_main");
    assert_eq!(decision("filament.nozzle_id"), 1);
    assert_eq!(decision("motion.outer_wall_speed_cap_mm_s"), 30);
    assert_eq!(decision("first_layer.bed_c"), 40);
    // The before-you-print list names the plate, the filament and where the spool sits.
    let list = serde_json::to_string(&plan.checklist).unwrap();
    for text in [
        "Textured PEI plate",
        "Put your grey TPU on the outside holder of the main nozzle and set that holder to TPU",
        "choose the outside spool, not an AMS slot",
    ] {
        assert!(list.contains(text), "`{text}` is missing in: {list}");
    }

    let slice = core
        .slice_run(&project, None, "demo-0.20mm", None, None)
        .await
        .unwrap_or_else(|error| panic!("the case was not sliced: {error}"));
    // Sliced with that plan, for that plate, with one filament on the main nozzle.
    assert_eq!(slice.record.job["plan_sha256"], plan.sha256.as_str());
    assert_eq!(slice.record.job["plate_type"], "textured-pei");
    assert_eq!(slice.summary.bed.as_ref().unwrap().id, "textured-pei");
    assert_eq!(slice.summary.filament.len(), 1);
    PhoneCase {
        project,
        plan,
        slice,
    }
}
