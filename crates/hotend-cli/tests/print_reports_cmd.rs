//! `hotend print history`, and what a person reports about prints from the command line.
//! The data folder is made here with the core's own store: an invented shell (100 x 60 x 10
//! mm, a guessed camera width of 60 mm under a slide fit), nothing built, nothing printed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn hotend(data: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hotend"));
    command.arg("--data-dir").arg(data).args(args);
    for name in ["HOTEND_DATA_DIR", "HOTEND_SECRETS", "HOTEND_BAMBU_STUDIO"] {
        command.env_remove(name);
    }
    command.output().expect("cannot run hotend")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn json(output: &Output) -> Value {
    assert!(output.status.success(), "{}", text(output));
    serde_json::from_slice(&output.stdout).unwrap()
}

const KEY: [&str; 6] = [
    "--printer",
    "bambu-x2d",
    "--plate",
    "textured-pei",
    "--material",
    "pla-generic",
];

/// The history is shown in fixed words and restarted; an id that is not plain is refused.
#[test]
fn the_sticking_history_is_shown_and_restarted() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let mut show = vec!["print", "history", "show"];
    show.extend(KEY);
    let shown = hotend(data, &show);
    assert!(shown.status.success(), "{}", text(&shown));
    let said = text(&shown);
    assert!(
        said.contains("Sticking history of bambu-x2d, textured-pei, pla-generic:")
            && said.contains("history sets no floor for the sticking level"),
        "{said}"
    );
    let mut reset = vec!["print", "history", "reset"];
    reset.extend(KEY);
    let restarted = hotend(data, &reset);
    assert!(restarted.status.success(), "{}", text(&restarted));
    assert!(
        text(&restarted).contains("starts again now"),
        "{}",
        text(&restarted)
    );
    show.push("--json");
    let history = json(&hotend(data, &show));
    assert_eq!(history["min_level"], 0);
    assert!(history["reset_day"].is_string(), "{history}");
    let refused = hotend(
        data,
        &[
            "print",
            "history",
            "show",
            "--printer",
            "Bambu X2D",
            "--plate",
            "textured-pei",
            "--material",
            "pla-generic",
        ],
    );
    assert!(!refused.status.success());
    assert!(text(&refused).contains("printer: "), "{}", text(&refused));
}

/// The invented shell's engine result: `cam_w` guessed under the slide fit `camera_fit`.
fn shell_result() -> Value {
    serde_json::json!({
        "protocol": 0, "op": "build", "status": "ok", "error": null,
        "params": {"cam_w": 60.0, "wall": 2.0},
        "param_specs": {
            "cam_w": {"default": 60.0, "min": 40.0, "max": 80.0, "unit": "mm",
                      "label": "Camera width", "provenance": "guessed"},
            "wall": {"default": 2.0, "min": 1.0, "max": 4.0, "unit": "mm",
                     "label": "Wall", "provenance": "style"}
        },
        "checks": [{
            "id": "contract", "status": "warn", "severity": "error", "message": "m",
            "part": "case",
            "data": {"requirement": "camera_fit", "requirement_kind": "reference_fit",
                     "fit_class": "slide", "params": ["cam_w"], "met": true,
                     "provenance": "guessed", "note": ""}
        }],
        "questions": [{"requirement": "camera_fit", "text": "Is the camera 60 mm wide?",
                       "guessed_params": ["cam_w"]}]
    })
}

/// A data folder with the shell as version 1 of a project, and one print job per status
/// given, each of a real printer, with a decision whose plan had an outer 5 mm brim at
/// level 1. Returns the job ids.
fn seeded(data: &Path, statuses: &[&str]) -> Vec<String> {
    use hotend_core::paths::DataDir;
    use hotend_core::store::{NewVersion, SliceRecord, Store, VersionStatus};
    let dir = DataDir::resolve(Some(data)).unwrap();
    let store = Store::open(&dir.db_path()).unwrap();
    let project = store.create_project("Shell").unwrap();
    let staged = dir.jobs_dir().join("staged-shell");
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::write(staged.join("model.py"), "shell").unwrap();
    std::fs::write(staged.join("result.json"), shell_result().to_string()).unwrap();
    std::fs::write(
        staged.join("built_for.json"),
        r#"{"printer_id": "bambu-x2d", "material_id": "pla-generic", "calibration_sha256": null}"#,
    )
    .unwrap();
    store
        .create_version(
            &dir,
            &project.id,
            &project.id,
            &staged,
            NewVersion {
                parent: None,
                origin: "write_model_code".into(),
                note: "shell".into(),
                status: VersionStatus::Ok,
                code_sha256: "00".into(),
                params: Default::default(),
            },
        )
        .unwrap();
    let sticking = serde_json::json!({
        "adhesion.level": 1, "adhesion.brim_kind": "outer", "adhesion.brim_width_mm": 5,
        "first_layer.wall_speed_mm_s": 20, "first_layer.infill_speed_mm_s": 30,
        "first_layer.bed_c": 65, "layers.bed_c": 60, "cooling.part_fan_off_layers": 3,
        "cooling.aux_fan_first_layers_pct": 0, "cooling.aux_fan_max_pct": 30,
        "shell.wall_loops": 3
    });
    let mut ids = Vec::new();
    for (index, status) in statuses.iter().enumerate() {
        let record = SliceRecord {
            project_id: project.id.clone(),
            version: 1,
            profile_hash: format!("{index:016}"),
            profile: "0.20mm".into(),
            summary: serde_json::json!({}),
            job: serde_json::json!({"plate": 1, "printer_id": "bambu-x2d",
                                    "material": {"id": "pla-generic", "family": "PLA"},
                                    "plate_type": "textured-pei", "nozzle_diameter_mm": 0.4}),
            created_at_ms: 1,
        };
        store.put_slice(&record).unwrap();
        let job = store.create_pending_print(&record, "ff", "").unwrap();
        if *status != "pending" {
            store
                .update_print_job(
                    &job.id,
                    &["pending"],
                    status,
                    Some("export_to_folder"),
                    &serde_json::json!({}),
                )
                .unwrap();
        }
        let decision = serde_json::json!({
            "schema": 1, "test_piece": null,
            "guesses": [{"key": "size", "name": "cam_w", "label": "Camera width", "value": 60.0,
                         "unit": "mm", "requirement": "camera_fit"}],
            "fits": [{"requirement": "camera_fit", "kind": "reference_fit", "fit_class": "slide",
                      "label": "camera fit (slide fit)",
                      "params": [{"name": "cam_w", "value": 60.0, "unit": "mm", "guessed": true}],
                      "params_sha256": "0000000000000000"}],
            "sticking": sticking
        });
        store
            .set_print_decision(&job.id, &decision.to_string())
            .unwrap();
        ids.push(job.id);
    }
    ids
}

/// `hotend baseline keep --job` keeps the sticking settings of a print reported fine, and
/// refuses a print with no fine report, naming the field.
#[test]
fn a_baseline_is_kept_from_a_print_reported_fine() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let jobs = seeded(data, &["exported", "exported"]);
    {
        use hotend_core::paths::DataDir;
        use hotend_core::store::{NewPrintOutcome, Store};
        let dir = DataDir::resolve(Some(data)).unwrap();
        let store = Store::open(&dir.db_path()).unwrap();
        let job = store.print_job(&jobs[0]).unwrap();
        store
            .insert_print_outcome(&NewPrintOutcome {
                job_id: job.id.clone(),
                project_id: job.project_id.clone(),
                version: 1,
                slice_sha256: job.slice_sha256.clone(),
                test_piece: None,
                printer_id: "bambu-x2d".into(),
                plate_type: Some("textured-pei".into()),
                material_id: "pla-generic".into(),
                nozzle_mm: 0.4,
                calibration_sha256: None,
                delivery: "export_to_folder".into(),
                simulated: false,
                outcome: "fine".into(),
                defects: Vec::new(),
                rows: Vec::new(),
                words: String::new(),
            })
            .unwrap();
    }
    let kept = json(&hotend(
        data,
        &["baseline", "keep", "--job", &jobs[0], "--json"],
    ));
    assert_eq!(
        kept["kept"]["source"],
        "kept from a print reported good in Hotend"
    );
    assert_eq!(kept["kept"]["values"]["adhesion.brim_width_mm"], 5);
    assert_eq!(kept["replaced"], Value::Null);
    let shown = hotend(data, &["baseline", "show"]);
    assert!(
        text(&shown).contains("bambu-x2d / textured-pei / pla-generic"),
        "{}",
        text(&shown)
    );
    let refused = hotend(data, &["baseline", "keep", "--job", &jobs[1]]);
    assert!(!refused.status.success());
    assert!(text(&refused).contains("job: "), "{}", text(&refused));
}

/// `hotend print outcome` takes a report with its defects, its answers (dashes allowed) and
/// the person's words, and says what follows a fit reported too tight; a pending job is
/// refused; `hotend print outcomes` lists the reports, the words in quotes.
#[test]
fn a_print_is_reported_from_the_command_line() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let jobs = seeded(data, &["exported", "pending"]);
    let args = [
        "print",
        "outcome",
        &jobs[0],
        "--outcome",
        "defects",
        "--defect",
        "lifted",
        "--defect",
        "wrong-size",
        "--row",
        "fit:camera_fit=too-tight",
        "--row",
        "size:cam_w=too-tight@59.5",
        "--words",
        "lid is \"stiff\"",
    ];
    let said = hotend(data, &args);
    assert!(said.status.success(), "{}", text(&said));
    let said = text(&said);
    assert!(said.contains("Report kept for print"), "{said}");
    assert!(
        said.contains("a corner or edge lifted off the plate (warping); wrong size"),
        "{said}"
    );
    assert!(
        said.contains("camera fit (slide fit) was too tight:"),
        "{said}"
    );
    assert!(
        said.contains("measure Camera width (printed at 60 mm, you measured 59.5)"),
        "{said}"
    );
    assert!(said.contains("your words: \"lid is 'stiff'\""), "{said}");
    // The JSON of the job carries the report and its follow-up.
    let mut again = args.to_vec();
    again[4] = "fine";
    again.truncate(5);
    again.push("--json");
    let job = json(&hotend(data, &again));
    assert_eq!(job["outcome"]["outcome"], "fine");
    assert_eq!(job["outcomes_count"], 2);
    let listed = json(&hotend(data, &["print", "outcomes", &jobs[0], "--json"]));
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert_eq!(
        listed[1]["defects"],
        serde_json::json!(["lifted", "wrong_size"])
    );
    assert_eq!(listed[1]["rows"][1]["measured"], 59.5);
    let shown = text(&hotend(data, &["print", "outcomes", &jobs[0]]));
    assert!(
        shown.contains("printed fine") && shown.contains("printed with defects"),
        "{shown}"
    );
    // A pending job takes no report; a row without an answer is refused before anything.
    let refused = hotend(data, &["print", "outcome", &jobs[1], "--outcome", "fine"]);
    assert!(!refused.status.success());
    assert!(text(&refused).contains("job: "), "{}", text(&refused));
    let malformed = hotend(
        data,
        &[
            "print",
            "outcome",
            &jobs[0],
            "--outcome",
            "fine",
            "--row",
            "fit:camera_fit",
        ],
    );
    assert!(!malformed.status.success());
    assert!(text(&malformed).contains("rows: "), "{}", text(&malformed));
}
