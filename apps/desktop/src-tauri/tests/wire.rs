//! The TypeScript types the window is given are generated from the mirrors in
//! `hotend_desktop::wire`, while the values it is sent are the core's own. This test
//! runs the commands on a real core (scripted agent, stand-in slicer, simulated printer)
//! and checks, for every answer and every event, that the mirror reads exactly what was
//! sent and writes it back unchanged: no field missing, none extra, none of another type.
//! Arguments are checked the other way round: they are written from the mirrors and the
//! core accepts them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test stops at the first surprise"
)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hotend_core::{ApiError, CoreEvent};
use hotend_desktop::confirm::{Answer, ConfirmationPrompt, ConfirmationText};
use hotend_desktop::events::ShellEvent;
use hotend_desktop::grants::Pickers;
use hotend_desktop::ipc::{self, DispatchError};
use hotend_desktop::links::LinkOpener;
use hotend_desktop::shell::{Desktop, Shell};
use hotend_desktop::wire as w;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use url::Url;

struct Confirms;

impl ConfirmationPrompt for Confirms {
    fn ask(&self, _text: &ConfirmationText) -> Answer {
        Answer::Confirm
    }
}

struct PicksFolder(PathBuf);

impl Pickers for PicksFolder {
    fn pick_folder(&self, _title: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn pick_file(&self, _title: &str) -> Option<PathBuf> {
        None
    }

    fn pick_picture(&self, title: &str) -> Option<PathBuf> {
        assert!(
            [
                hotend_desktop::shell::PICTURE_TITLE,
                hotend_desktop::shell::CHAT_PICTURE_TITLE
            ]
            .contains(&title),
            "{title}"
        );
        None
    }
}

struct OpensNothing;

impl LinkOpener for OpensNothing {
    fn open(&self, _url: &Url) -> Result<(), String> {
        Ok(())
    }
}

/// Runs commands and keeps a list of the ones whose answer was checked against a mirror.
struct Checker<'a> {
    shell: &'a Shell,
    checked: Mutex<BTreeSet<String>>,
}

/// Where two JSON values first differ, as a path with both sides.
fn first_difference(sent: &Value, written: &Value, path: &str) -> Option<String> {
    match (sent, written) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                match b.get(key) {
                    None => {
                        return Some(format!(
                            "{path}/{key}: sent, but the mirror has no such field"
                        ));
                    }
                    Some(other) => {
                        if let Some(found) =
                            first_difference(value, other, &format!("{path}/{key}"))
                        {
                            return Some(found);
                        }
                    }
                }
            }
            b.keys()
                .find(|key| !a.contains_key(*key))
                .map(|key| format!("{path}/{key}: written by the mirror, but never sent"))
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(index, (x, y))| first_difference(x, y, &format!("{path}/{index}"))),
        (a, b) if a == b => None,
        (a, b) => Some(format!("{path}: sent {a}, the mirror writes {b}")),
    }
}

/// `sent` read by the mirror `W` and written again must be `sent`.
fn same_through<W: Serialize + DeserializeOwned>(what: &str, sent: &Value) {
    let read: W = serde_json::from_value(sent.clone()).unwrap_or_else(|error| {
        panic!("{what}: the mirror cannot read what is sent: {error}\n{sent}")
    });
    let written = serde_json::to_value(&read).unwrap();
    if let Some(difference) = first_difference(sent, &written, "") {
        panic!("{what}: the mirror and the value that is sent differ at {difference}");
    }
}

impl Checker<'_> {
    /// Runs `command` and checks its answer against the mirror `W`.
    async fn ok<W: Serialize + DeserializeOwned>(&self, command: &str, args: Value) -> Value {
        // The dispatcher's future on the heap: it is as large as its largest command's, and
        // the walk holds one per call.
        let answer = match Box::pin(ipc::dispatch(self.shell, command, args)).await {
            Ok(answer) => answer,
            Err(error) => panic!("{command} failed: {error:?}"),
        };
        same_through::<W>(command, &answer);
        self.checked.lock().unwrap().insert(command.to_owned());
        answer
    }

    /// Runs `command`, which must fail, and checks the error against its mirror.
    async fn refused(&self, command: &str, args: Value) -> ApiError {
        match Box::pin(ipc::dispatch(self.shell, command, args)).await {
            Err(DispatchError::Failed(error)) => {
                same_through::<w::ApiError>(command, &serde_json::to_value(&error).unwrap());
                error
            }
            other => panic!("{command} should have failed in the shell, got {other:?}"),
        }
    }
}

/// Writes a version's file, which the store keeps read-only, and keeps it read-only.
fn put_read_only(path: &std::path::Path, bytes: &[u8]) {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(path, permissions).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// Through the window's commands: the assistant's build and a size set leave a version with
/// no picture and no `views/`; a picture is rendered on request; and a version built before,
/// which kept its picture, still opens and shows as it did.
async fn pictures_are_rendered_on_request(c: &Checker<'_>, id: &str, built: u64, rebuilt: &Value) {
    let set = rebuilt["version"]["number"].as_u64().unwrap();
    assert!(
        rebuilt["result"]["artifacts"].get("views").is_none(),
        "{rebuilt}"
    );
    for number in [built, set] {
        let detail = c
            .ok::<w::VersionDetail>("version_get", json!({"projectId": id, "number": number}))
            .await;
        assert!(
            detail["result"]["artifacts"].get("views").is_none(),
            "{number}"
        );
        let dir = PathBuf::from(detail["dir"].as_str().unwrap());
        assert!(
            !dir.join("views").exists(),
            "version {number} has a views folder"
        );
    }
    let rendered = c
        .ok::<Vec<w::RenderedView>>(
            "views_render",
            json!({"projectId": id, "chatId": id, "views": ["iso", "top"], "size": [320, 240], "section": null}),
        )
        .await;
    assert_eq!(rendered.as_array().unwrap().len(), 2);

    // The assistant's version as one built before: its picture stored and named.
    let before = c
        .ok::<w::VersionDetail>("version_get", json!({"projectId": id, "number": built}))
        .await;
    let dir = PathBuf::from(before["dir"].as_str().unwrap());
    std::fs::create_dir(dir.join("views")).unwrap();
    put_read_only(&dir.join("views/iso.png"), b"\x89PNG\r\n\x1a\n");
    let mut result: Value =
        serde_json::from_slice(&std::fs::read(dir.join("result.json")).unwrap()).unwrap();
    result["artifacts"]["views"] = json!({"iso": "views/iso.png"});
    put_read_only(
        &dir.join("result.json"),
        &serde_json::to_vec(&result).unwrap(),
    );
    let old = c
        .ok::<w::VersionDetail>("version_get", json!({"projectId": id, "number": built}))
        .await;
    assert_eq!(old["result"]["artifacts"]["views"]["iso"], "views/iso.png");
    assert_eq!(old["print_rows"], before["print_rows"]);
    assert_eq!(old["result"]["parts"], before["result"]["parts"]);
    c.ok::<w::ProjectDetail>("project_get", json!({"projectId": id, "chatId": id}))
        .await;
}

/// An argument written from its mirror, as the generated TypeScript type would write it.
fn arg<W: Serialize>(mirror: W) -> Value {
    serde_json::to_value(mirror).unwrap()
}

/// A result with every field the engine may write (generated and kept current by the core's
/// `engine_result_contract` test), so a field the core accepts and the mirror does not know
/// is noticed without a build that produces it. Sweep samples and candidate
/// feature edits are private tool results. The job reader rejects a feature
/// payload on a build before a version or its desktop response can exist.
#[test]
fn the_mirror_of_the_engine_s_result_has_every_field_of_it() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/hotend-core/tests/fixtures/engine_result_example.json");
    let mut example: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    for field in ["sweep", "features"] {
        assert!(
            example.as_object_mut().unwrap().remove(field).is_some(),
            "{field}"
        );
    }
    let typed: hotend_core::EngineResult = serde_json::from_value(example).unwrap();
    same_through::<w::EngineResult>("the example", &serde_json::to_value(typed).unwrap());
}

#[test]
fn review_quota_notice_round_trips_in_the_desktop_summary() {
    for fix_provider_quota in [false, true] {
        let summary = hotend_core::review_cycle::Summary {
            end: "fix_failed".to_owned(),
            fix_provider_quota,
            ..Default::default()
        };
        same_through::<w::CycleSummary>("review limit", &serde_json::to_value(summary).unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_typescript_types_describe_what_the_core_sends() {
    // The walk below is one large future; on the heap it does not depend on the size of the
    // test thread's stack (it outgrew the default 2 MiB in a debug build).
    Box::pin(typescript_types_walk()).await;
}

/// The window only selects a saved version. It cannot substitute a path or start a job.
async fn split_copy(c: &Checker<'_>) {
    let source = c
        .ok::<w::Project>("project_create", json!({"name": "Wide panel"}))
        .await;
    let id = source["id"].as_str().unwrap();
    let code =
        "from build123d import *\nPARAMS = {}\ndef build(p, ctx):\n    return Box(380, 40, 8)\n";
    let built = c
        .ok::<w::BuildReport>(
            "model_build",
            json!({"projectId": id, "chatId": id, "code": code, "params": {}, "note": "Panel"}),
        )
        .await;
    assert_eq!(built["version"]["number"], 1, "{built}");
    let command = "project_split_for_print";
    let extra = json!({"projectId": id, "version": 1, "path": "/other.step"});
    assert!(matches!(
        Box::pin(ipc::dispatch(c.shell, command, extra)).await,
        Err(DispatchError::BadArguments { .. })
    ));
    let copy = c
        .ok::<w::Project>(command, json!({"projectId": id, "version": 1}))
        .await;
    assert_ne!(copy["id"], id);
    assert_eq!(copy["current_version"], 1);
    let variant = c
        .ok::<w::VersionDetail>("version_get", json!({"projectId": copy["id"], "number": 1}))
        .await;
    assert_eq!(variant["version"]["origin"], "print_variant");
    let original = c
        .ok::<Vec<w::Version>>("versions_list", json!({"projectId": id}))
        .await;
    assert_eq!(original, json!([built["version"]]));
    for project in [source, copy] {
        let jobs = c
            .ok::<Vec<w::PrintJob>>("print_jobs", json!({"projectId": project["id"]}))
            .await;
        assert_eq!(jobs, json!([]));
    }
}

/// Rechecking a printed version keeps its design but starts with no slice.
async fn recheck_printed_version(c: &Checker<'_>, id: &str, printed: &Value) {
    let args = json!({"projectId": id, "chatId": id, "version": printed["number"]});
    let report = c
        .ok::<w::BuildReport>("version_rebuild", args.clone())
        .await;
    let fresh = &report["version"];
    assert_eq!(fresh["origin"], "rebuild");
    assert_eq!(fresh["parent"], printed["number"]);
    assert_ne!(fresh["number"], printed["number"]);
    assert_eq!(fresh["code_sha256"], printed["code_sha256"]);
    assert_eq!(fresh["params"], printed["params"]);
    let slice = c
        .ok::<Option<w::SliceOutcome>>(
            "slice_get",
            json!({"projectId": id, "version": fresh["number"]}),
        )
        .await;
    assert!(slice.is_null());
    // A delayed second request still names the old version.
    let stale = c.refused("version_rebuild", args).await;
    assert!(matches!(stale, ApiError::InvalidInput { .. }), "{stale:?}");
}

async fn typescript_types_walk() {
    let data = tempfile::tempdir().unwrap();
    let exports = tempfile::tempdir().unwrap();
    let core = support::open_scripted_core(data.path(), "builtin:cable_box_demo").await;
    // The stand-in slicer draws no plate preview, and a Bambu Connect review of a file
    // without one is refused: the slice below carries Hotend-made previews.
    let mut core_settings = core.settings_get().await.unwrap();
    core_settings.previews = hotend_core::PreviewsMode::HotendMade;
    core.settings_set(core_settings).await.unwrap();
    let shell = Shell::new(
        Ok(core.clone()),
        Desktop {
            prompt: Arc::new(Confirms),
            can_confirm: true,
            pickers: Arc::new(PicksFolder(exports.path().to_path_buf())),
            links: Arc::new(OpensNothing),
        },
    );
    let c = Checker {
        shell: &shell,
        checked: Mutex::default(),
    };

    split_copy(&c).await;

    // Every event the core reports from here on, as the shell forwards it.
    let events = Arc::new(Mutex::new(Vec::<CoreEvent>::new()));
    let collector = {
        let events = events.clone();
        let mut stream = core.events();
        tokio::spawn(async move {
            while let Ok(event) = stream.recv().await {
                events.lock().unwrap().push(event);
            }
        })
    };

    // ---- before anything is built ----
    c.ok::<Vec<w::Project>>("projects_list", json!({})).await;
    let project = c
        .ok::<w::Project>("project_create", json!({"name": "Cable box"}))
        .await;
    let id = project["id"].as_str().unwrap();
    assert_eq!(
        c.ok::<Option<w::Project>>("project_import_step", json!({}))
            .await,
        Value::Null
    );
    let settings = c.ok::<w::Settings>("settings_get", json!({})).await;
    let slicers = c
        .ok::<Vec<w::SlicerInstallation>>("slicers_list", json!({}))
        .await;
    c.ok::<Vec<w::PrinterInfo>>("printers_list", json!({}))
        .await;
    c.ok::<w::Calibration>("calibration_get", json!({})).await;
    c.ok::<w::DoctorReport>("doctor_report", json!({"skipSelfTests": true}))
        .await;
    c.refused(
        "project_get",
        json!({"projectId": "no-such-project", "chatId": "no-such-project"}),
    )
    .await;
    // The printer's status setup. No address yet: the certificate check and the watch are
    // refused before anything is looked at or connected to (and no check is made later,
    // once an address is set: that would reach the network).
    c.ok::<w::PrinterLanSetup>("printer_lan_get", json!({}))
        .await;
    c.refused("printer_certificate_check", json!({})).await;
    c.refused("printer_watch_start", json!({})).await;
    c.ok::<Option<w::LanPrinterStatus>>("printer_watch_latest", json!({}))
        .await;
    c_plain(&shell, "printer_lan_key_set", json!({"code": "Zq12345678"})).await;
    c.ok::<w::PrinterLanSetup>(
        "printer_lan_set",
        json!({"ip": "192.168.1.50", "serial": "01P00A000000001"}),
    )
    .await;
    c.ok::<w::PrinterLanSetup>("printer_lan_get", json!({}))
        .await;
    c.refused(
        "slice_run",
        json!({"projectId": id, "version": 1, "profile": "demo-0.20mm", "plate": null}),
    )
    .await;

    // ---- one run of the scripted agent: two versions, the second passes its checks ----
    let started = c
        .ok::<w::MessageStarted>(
            "message_send",
            json!({"projectId": id, "chatId": id, "text": "A cable box, please.", "attachments": null}),
        )
        .await;
    let run_id = started["run_id"].as_str().unwrap().to_owned();
    // The project's first chat has the project's id.
    assert_eq!(started["chat_id"], id);
    let finished = |events: &[CoreEvent]| {
        events.iter().any(|event| {
            let json = serde_json::to_value(event).unwrap();
            json["run_id"] == run_id.as_str() && json["event"]["kind"] == "finished"
        })
    };
    for _ in 0..1200 {
        if finished(&events.lock().unwrap()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(finished(&events.lock().unwrap()), "the scripted run ended");

    let detail = c
        .ok::<w::ProjectDetail>("project_get", json!({"projectId": id, "chatId": id}))
        .await;
    assert!(detail["transcript"].as_array().unwrap().len() >= 2);
    let current = detail["project"]["current_version"].as_u64().unwrap();
    assert!(current >= 1, "the scripted run built a version");
    c.ok::<Vec<w::Version>>("versions_list", json!({"projectId": id}))
        .await;
    // The first version and the current one (in the shipped script the first fails a
    // check and a later one passes: both shapes of a result).
    c.ok::<w::VersionDetail>("version_get", json!({"projectId": id, "number": 1}))
        .await;
    let version = c
        .ok::<w::VersionDetail>("version_get", json!({"projectId": id, "number": current}))
        .await;
    c.ok::<Vec<w::Question>>(
        "questions_list",
        json!({"projectId": id, "version": current}),
    )
    .await;
    c.ok::<w::EngineResult>(
        "checks_run",
        json!({"projectId": id, "chatId": id, "checks": null, "sampleRanges": false}),
    )
    .await;
    c.ok::<Vec<w::RenderedView>>(
        "views_render",
        json!({
            "projectId": id, "chatId": id, "views": ["iso"], "size": [320, 240],
            "section": arg(w::Section { plane: w::SectionPlane::XZ, offset: w::Num(0.0) }),
        }),
    )
    .await;

    // A size changed inside its range, and a model that does not build.
    let (name, spec) = version["result"]["param_specs"]
        .as_object()
        .and_then(|specs| {
            specs
                .iter()
                .find(|(_, spec)| spec["min"].is_number() && spec["max"].is_number())
        })
        .expect("the cable box has a size with a range");
    let middle = (spec["min"].as_f64().unwrap() + spec["max"].as_f64().unwrap()) / 2.0;
    let rebuilt = c
        .ok::<w::BuildReport>(
            "parameter_set",
            json!({"projectId": id, "chatId": id, "name": name, "value": arg(w::Num(middle))}),
        )
        .await;
    assert!(rebuilt["version"].is_object(), "{rebuilt}");
    pictures_are_rendered_on_request(&c, id, current, &rebuilt).await;
    let broken = c
        .ok::<w::BuildReport>(
            "model_build",
            json!({
                "projectId": id, "chatId": id,
                "code": "raise RuntimeError('not a model')", "note": "broken",
                "params": arg(BTreeMap::from([("wall".to_owned(), w::Num(2.0))])),
            }),
        )
        .await;
    assert!(broken["version"].is_null(), "{broken}");

    // ---- layout, files, gauges, calibration ----
    let folder = c_plain(&shell, "folder_pick", json!({"title": "Export to"})).await;
    let folder = folder.as_str().unwrap();
    let latest = rebuilt["version"]["number"].as_u64().unwrap();
    c.ok::<w::Preparation>(
        "prepare_run",
        json!({
            "projectId": id, "version": latest,
            "options": arg(w::PrepareOptions {
                copies: BTreeMap::from([("lid".to_owned(), 2)]),
                orientations: BTreeMap::new(),
                test_piece: None,
            }),
        }),
    )
    .await;
    let stored = c
        .ok::<Option<w::Preparation>>(
            "preparation_get",
            json!({"projectId": id, "version": latest}),
        )
        .await;
    assert!(stored.is_object());
    c.ok::<Option<w::Preparation>>("preparation_get", json!({"projectId": id, "version": 1}))
        .await;
    let files = c
        .ok::<Vec<w::ExportedFile>>(
            "export_run",
            json!({
                "projectId": id, "version": latest, "parts": null, "destination": folder,
                "formats": arg(vec![w::ExportFormat::Step, w::ExportFormat::ThreeMf, w::ExportFormat::Stl]),
            }),
        )
        .await;
    assert!(files.as_array().unwrap().len() >= 3);
    // A snapshot of a version that was never printed: no printed file.
    let snapshot_folder = c_plain(
        &shell,
        "folder_pick",
        json!({"title": "Save snapshot files"}),
    )
    .await;
    c.ok::<w::Snapshot>(
        "snapshot_create",
        json!({"projectId": id, "name": "First box", "version": 1, "note": "the first"}),
    )
    .await;
    c.ok::<Vec<w::Snapshot>>("snapshots_list", json!({"projectId": id}))
        .await;
    let exported = c
        .ok::<w::SnapshotExport>(
            "snapshot_export",
            json!({"projectId": id, "name": "First box", "folder": snapshot_folder}),
        )
        .await;
    assert!(exported["printed"].is_null(), "{exported}");
    c.ok::<w::GaugeExport>(
        "gauge_export",
        json!({"projectId": id, "version": latest, "cards": null, "nozzleId": null, "destination": folder}),
    )
    .await;
    c.ok::<w::CalibrationUpdate>(
        "calibration_record",
        json!({
            "nozzleId": null,
            "readings": arg(vec![
                w::GaugeReading { feature: w::GaugeFeature::Hole, drawn: w::Num(5.0), measured: w::Num(4.85) },
                w::GaugeReading { feature: w::GaugeFeature::Peg, drawn: w::Num(5.0), measured: w::Num(5.05) },
            ]),
        }),
    )
    .await;
    c.ok::<w::Calibration>("calibration_get", json!({})).await;

    // ---- slicing ----
    c.ok::<Option<w::SliceOutcome>>("slice_get", json!({"projectId": id, "version": latest}))
        .await;
    c.ok::<w::SliceOutcome>(
        "slice_run",
        json!({"projectId": id, "version": latest, "profile": "demo-0.20mm", "plate": null}),
    )
    .await;
    let slice = c
        .ok::<Option<w::SliceOutcome>>("slice_get", json!({"projectId": id, "version": latest}))
        .await;
    assert!(slice.is_object());
    let kind = slicers[0]["kind"].as_str().unwrap();
    match ipc::dispatch(
        &shell,
        "slicer_choose",
        json!({"kind": kind, "executable": null}),
    )
    .await
    {
        Ok(answer) => same_through::<w::Settings>("slicer_choose", &answer),
        Err(DispatchError::Failed(error)) => {
            same_through::<w::ApiError>("slicer_choose", &serde_json::to_value(&error).unwrap());
        }
        Err(other) => panic!("slicer_choose: {other:?}"),
    }
    c.checked.lock().unwrap().insert("slicer_choose".to_owned());
    // What settings_get answers can be written back as it is.
    assert_eq!(
        c_plain(&shell, "settings_set", json!({"settings": settings})).await,
        Value::Null
    );

    // ---- printing: one job cancelled, one confirmed and run on the simulated printer ----
    // On the heap, as the research commands below: the run's future is too large for the
    // test thread's stack otherwise.
    Box::pin(async {
        let first = c
            .ok::<w::PrintJob>(
                "print_propose",
                json!({"projectId": id, "version": latest, "note": "first"}),
            )
            .await;
        c.ok::<w::PrintJob>("print_cancel", json!({"jobId": first["id"]}))
            .await;
        let job = c
            .ok::<w::PrintJob>(
                "print_propose",
                json!({"projectId": id, "version": latest, "note": "second"}),
            )
            .await;
        let job_id = job["id"].as_str().unwrap();
        for delivery in [
            w::DeliveryChoice::BambuConnect,
            w::DeliveryChoice::ExportToFolder {
                folder: folder.to_owned(),
            },
            w::DeliveryChoice::SimulatedPrinter,
        ] {
            c.ok::<w::PrintReview>(
                "print_review",
                json!({"jobId": job_id, "delivery": arg(delivery)}),
            )
            .await;
        }
        let confirmed = c
            .ok::<w::PrintConfirmation>(
                "print_confirm",
                json!({"jobId": job_id, "delivery": arg(w::DeliveryChoice::SimulatedPrinter)}),
            )
            .await;
        assert_eq!(confirmed["confirmed"], true);
        let mut last = String::new();
        for _ in 0..600 {
            let status = c
                .ok::<w::PrintJob>("print_status", json!({"jobId": job_id}))
                .await;
            c.ok::<Vec<w::PrinterInfo>>("printers_list", json!({}))
                .await;
            last = status["status"].as_str().unwrap().to_owned();
            if last == "finished" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(last, "finished", "the simulated print ends");
        // The finished simulated print takes a report; keeping its sticking settings is refused
        // (a simulated print proves none), with the core's words.
        let reported = c
            .ok::<w::PrintJob>(
                "print_outcome_record",
                json!({"jobId": job_id, "report": {"outcome": "fine", "words": "a test report"}}),
            )
            .await;
        assert_eq!(reported["outcome"]["outcome"], "fine");
        Box::pin(picture_commands(&c, &reported["outcome"]["id"])).await;
        let stills = c
            .ok::<w::PrintCameraPictures>("print_camera_pictures", json!({"jobId": job_id}))
            .await;
        assert_eq!(stills["stills"], json!([]));
        c.ok::<w::PrintCameraPictures>("print_camera_pictures_delete", json!({"jobId": job_id}))
            .await;
        let refused = c.refused("baseline_keep", json!({"jobId": job_id})).await;
        assert!(
            refused.message().starts_with("job: "),
            "{}",
            refused.message()
        );
        c.ok::<Vec<w::PrintJob>>("print_jobs", json!({"projectId": id}))
            .await;
    })
    .await;
    // A snapshot of the printed version keeps the printed file, and its export has it.
    let printed = c
        .ok::<w::Snapshot>(
            "snapshot_create",
            json!({"projectId": id, "name": "Printed box", "version": latest, "note": ""}),
        )
        .await;
    assert!(printed["printed_job_id"].is_string(), "{printed}");
    let exported = c
        .ok::<w::SnapshotExport>(
            "snapshot_export",
            json!({"projectId": id, "name": "Printed box", "folder": snapshot_folder}),
        )
        .await;
    assert!(
        exported["printed"].is_object() || exported["printed_missing"].is_object(),
        "{exported}"
    );
    Box::pin(recheck_printed_version(&c, id, &rebuilt["version"])).await;
    c.ok::<w::Version>(
        "snapshot_restore",
        json!({"projectId": id, "chatId": id, "name": "First box"}),
    )
    .await;
    c.ok::<w::Snapshot>(
        "snapshot_delete",
        json!({"projectId": id, "name": "Printed box"}),
    )
    .await;

    // ---- the hand-off and editable projects ----
    // ---- the camera ----
    let decoder = c
        .ok::<w::CameraDecoder>("camera_decoder_status", json!({}))
        .await;
    assert_ne!(decoder["status"], "ready");
    assert_eq!(decoder["notice"], hotend_core::camera::CISCO_NOTICE);
    // Nothing fetched: no licence in the record. The fetch itself reaches Cisco, so the wire
    // test does not click it; the core's tests fetch from a loopback server.
    assert!(decoder["licence"].is_null(), "{decoder}");
    c.ok::<w::CameraDecoder>("camera_decoder_remove", json!({}))
        .await;
    for watch in [false, true] {
        let off = c
            .refused("camera_take_picture", json!({"watch": watch}))
            .await;
        assert!(
            off.message().contains("Switch the camera on"),
            "{}",
            off.message()
        );
    }

    c.ok::<w::HandOffStatus>("handoff_status", json!({})).await;
    c.ok::<Vec<w::EditableProject>>("print_projects", json!({"projectId": id}))
        .await;
    // The stand-in slicer makes no project, so these three are refused here; their answers
    // are checked on the core's own values in the test below.
    c.refused(
        "print_project_make",
        json!({"projectId": id, "version": latest, "plate": null}),
    )
    .await;
    for command in ["print_project_review", "print_project_confirm"] {
        for destination in [
            w::ProjectDestination::BambuStudio,
            w::ProjectDestination::Folder {
                folder: folder.to_owned(),
            },
        ] {
            c.refused(
                command,
                json!({"projectExportId": "no-such-project", "destination": arg(destination)}),
            )
            .await;
        }
    }
    // On the heap: the whole run in one future is too large for the test thread's stack.
    Box::pin(research_commands(&c)).await;
    Box::pin(review_commands(&c, id)).await;
    Box::pin(attachment_commands(&c, id)).await;
    c.ok::<Vec<w::AuditEntry>>("audit_log", json!({"projectId": null, "limit": 500}))
        .await;
    c.ok::<Vec<w::AuditEntry>>("audit_log", json!({"projectId": id, "limit": 5}))
        .await;
    c.ok::<w::Version>(
        "version_revert",
        json!({"projectId": id, "chatId": id, "number": 2}),
    )
    .await;
    c.ok::<w::ProjectDetail>("project_get", json!({"projectId": id, "chatId": id}))
        .await;
    c.ok::<Vec<w::Project>>("projects_list", json!({})).await;

    // ---- chats: a new one from version 1, renamed, shown, refused off its line, archived
    // and brought back ----
    let side = c
        .ok::<w::Chat>(
            "chat_create",
            json!({"projectId": id, "fromVersion": 1, "name": null}),
        )
        .await;
    let side_id = side["id"].as_str().unwrap();
    assert_eq!(side["start_version"], 1);
    c.ok::<w::Chat>(
        "chat_rename",
        json!({"projectId": id, "chatId": side_id, "name": "Taller box"}),
    )
    .await;
    let shown = c
        .ok::<w::ProjectDetail>("project_get", json!({"projectId": id, "chatId": side_id}))
        .await;
    assert_eq!(shown["chat"]["name"], "Taller box");
    assert_eq!(shown["line"], json!([1]));
    let off = c
        .refused(
            "version_revert",
            json!({"projectId": id, "chatId": side_id, "number": latest}),
        )
        .await;
    assert!(
        matches!(off, ApiError::NotOnLine { version, .. } if u64::from(version) == latest),
        "{off:?}"
    );
    c.ok::<w::Chat>(
        "chat_archive",
        json!({"projectId": id, "chatId": side_id, "archived": true}),
    )
    .await;
    c.ok::<w::Chat>(
        "chat_archive",
        json!({"projectId": id, "chatId": side_id, "archived": false}),
    )
    .await;

    // ---- the events of all of that ----
    collector.abort();
    let events = events.lock().unwrap().clone();
    let mut seen = BTreeSet::new();
    for event in events {
        let sent = serde_json::to_value(ShellEvent::from_core(event)).unwrap();
        same_through::<w::ShellEvent>("an event", &sent);
        // Every event of a run names the run's chat: the window shows it in that chat only.
        if sent["channel"] == "run" {
            assert_eq!(sent["chat_id"], id, "{sent}");
        }
        let inner = &sent["event"];
        let detail = inner["event"]["type"]
            .as_str()
            .or(inner["type"].as_str())
            .unwrap_or("");
        seen.insert(format!(
            "{}/{}/{detail}",
            sent["channel"].as_str().unwrap(),
            inner["kind"].as_str().unwrap_or("")
        ));
    }
    for expected in [
        "run/agent/text_delta",
        "run/agent/tool_start",
        "run/agent/tool_end",
        "run/agent/usage",
        "run/finished/",
        "print//status",
        "print//progress",
    ] {
        assert!(
            seen.contains(expected),
            "no `{expected}` event among {seen:?}"
        );
    }

    // ---- every command with a typed answer was checked ----
    let plain = [
        "version_mesh",                // text
        "measure_run",                 // the engine's own JSON, passed through
        "settings_set",                // nothing
        "provider_key_set",            // nothing
        "provider_key_delete",         // nothing
        "provider_key_status",         // a boolean
        "run_cancel",                  // a boolean
        "folder_pick",                 // a path or nothing
        "file_pick",                   // a path or nothing
        "open_link",                   // nothing
        "events_subscribe",            // the stream itself, checked above
        "printer_lan_clear",           // nothing
        "printer_lan_key_set",         // nothing
        "printer_lan_key_delete",      // nothing
        "printer_certificate_forget",  // nothing
        "printer_watch_start",         // nothing (refused here: no address)
        "printer_watch_stop",          // a boolean
        "research_consent_withdraw",   // nothing
        "review_consent_withdraw",     // nothing
        "attachment_consent_withdraw", // nothing
        // Refused above (no such picture); its answer is a list of attachments, checked on
        // the core's values below (`the_attachment_mirror_describes_what_the_core_sends`).
        "chat_attachment_remove",
        // Refused here (the scripted agent makes no model request); its answer is checked
        // on the core's values below (`the_design_review_mirrors_describe_what_the_core_sends`).
        "review_run",
        "search_key_set",         // nothing
        "search_key_delete",      // nothing
        "search_key_status",      // a boolean
        "research_limits_notice", // a line or nothing
        // Needs a printer to look at; checked on the core's values below
        // (`the_printer_mirrors_describe_what_the_core_sends`).
        "printer_certificate_check",
        // Refused with the stand-in slicer; checked on the core's values below
        // (`the_project_mirrors_describe_what_the_core_sends`).
        "print_project_make",
        "print_project_review",
        "print_project_confirm",
        // Refused for the simulated print above; its answer is checked on the core's values
        // below (`the_baseline_mirror_describes_what_the_core_sends`).
        "baseline_keep",
        // Refused above (no such picture); its answer is a list of pictures, checked on the
        // core's values below (`the_picture_mirror_describes_what_the_core_sends`).
        "print_picture_remove",
        // Refused here (the camera is off); its answer is checked on the core's values
        // below (`the_camera_mirrors_describe_what_the_core_sends`).
        "camera_take_picture",
        // Reaches Cisco, so not clicked here; its answer is the decoder record, checked on
        // the core's values below (`the_camera_mirrors_describe_what_the_core_sends`).
        "camera_decoder_fetch",
    ];
    let mut covered: BTreeSet<String> = c.checked.lock().unwrap().clone();
    covered.extend(plain.iter().map(|name| (*name).to_owned()));
    let all: BTreeSet<String> = ipc::command_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        covered, all,
        "a command was added without a check of its answer here"
    );
}

/// The answers of the project commands, which need the real Bambu Studio to be made: the
/// core's own values, with every optional field filled and empty, through the mirrors; and
/// a destination written from its mirror, read by the core.
#[test]
fn the_project_mirrors_describe_what_the_core_sends() {
    use hotend_core::{
        EditableProject, HandOffTarget, PrintJobDetail, ProjectDestination, ProjectKeys,
        ProjectReview,
    };
    use hotend_desktop::confirm::ProjectConfirmation;

    let sha = "c0ffee0000000000000000000000000000000000000000000000000000001234";
    let test_slice: hotend_core::SliceSummary = serde_json::from_value(json!({
        "status": "ok", "output": "test/plate_1.gcode.3mf", "sha256": "d".repeat(64),
        "time_s": 600.5, "layers": 20,
        "filament": [{"slot": 1, "grams": 3.5, "metres": 1.1, "nozzle_id": 1}],
        "bed": {"id": "textured-pei", "plate_type": "Textured PEI Plate", "temperature_c": 65.0},
        "warnings": [{"code": "w", "message": "m"}],
        "slicer": {"name": "BambuStudio", "version": "02.05.00.66"}
    }))
    .unwrap();
    let made = EditableProject {
        id: "export-1".to_owned(),
        project_id: "p".to_owned(),
        version: 3,
        plate: 2,
        plan_sha256: "a".repeat(64),
        slice_sha256: "b".repeat(64),
        path: PathBuf::from("/data/projects/p/versions/3/slicer-project/2-aaaa/box.3mf"),
        sha256: sha.to_owned(),
        keys: ProjectKeys {
            process: vec!["wall_loops".to_owned()],
            filament: vec![],
            printer: vec!["nozzle_diameter".to_owned()],
        },
        test_slice,
        proof: "passed".to_owned(),
        notice: hotend_core::PROJECT_OUTSIDE_CHECK.to_owned(),
        delivery: None,
        detail: PrintJobDetail::default(),
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_001,
    };
    let handed = EditableProject {
        delivery: Some("bambu_studio".to_owned()),
        detail: PrintJobDetail {
            message: Some("Saved.".to_owned()),
            path: Some(PathBuf::from("/mnt/d/Models/Hotend/box.3mf")),
            windows_path: Some(r"D:\Models\Hotend\box.3mf".to_owned()),
            opened: Some(true),
            opener: Some("Windows explorer, from WSL".to_owned()),
            link: Some("bambu-connect://import-file?path=x".to_owned()),
            ..PrintJobDetail::default()
        },
        ..made.clone()
    };
    fn value<T: Serialize>(of: &T) -> Value {
        serde_json::to_value(of).unwrap()
    }
    for project in [&made, &handed] {
        same_through::<w::EditableProject>("an editable project", &value(project));
    }
    same_through::<Vec<w::EditableProject>>(
        "print_projects",
        &serde_json::to_value([&made, &handed]).unwrap(),
    );

    let finding: hotend_core::LintFinding = serde_json::from_value(json!({
        "severity": "warning", "code": "position_unknown", "line": 3,
        "message": "a move starts before the position is known", "excerpt": "G1 X1"
    }))
    .unwrap();
    for (destination, handoff) in [
        (
            ProjectDestination::BambuStudio,
            Some(HandOffTarget {
                folder: PathBuf::from("/mnt/d/Models/Hotend"),
                windows_folder: Some(r"D:\Models\Hotend".to_owned()),
                opener: "Windows explorer, from WSL".to_owned(),
                opens: true,
            }),
        ),
        (
            ProjectDestination::Folder {
                folder: PathBuf::from("/home/me/projects"),
            },
            None,
        ),
    ] {
        let review = ProjectReview {
            project: made.clone(),
            destination,
            file_name: format!("Cable_box-v3-{}.3mf", &sha[..32]),
            handoff,
            review_text: "Bambu Studio project.\nWhere it goes: there.".to_owned(),
            warnings: vec![finding.clone()],
            notice: hotend_core::PROJECT_OUTSIDE_CHECK.to_owned(),
        };
        same_through::<w::ProjectReview>("print_project_review", &value(&review));
    }
    for (confirmed, project) in [(false, &made), (true, &handed)] {
        let answer = ProjectConfirmation {
            confirmed,
            project: project.clone(),
        };
        same_through::<w::ProjectConfirmation>("print_project_confirm", &value(&answer));
    }

    // The destination as the window writes it is the core's.
    for (mirror, core) in [
        (
            w::ProjectDestination::BambuStudio,
            ProjectDestination::BambuStudio,
        ),
        (
            w::ProjectDestination::Folder {
                folder: "/home/me/projects".to_owned(),
            },
            ProjectDestination::Folder {
                folder: PathBuf::from("/home/me/projects"),
            },
        ),
    ] {
        let read: ProjectDestination = serde_json::from_value(arg(mirror)).unwrap();
        assert_eq!(read, core);
    }
}

/// A printer's report, as a command's answer and as an event, and the certificate dialog's
/// answer with every optional field filled and empty, on the core's own values.
#[test]
fn the_printer_mirrors_describe_what_the_core_sends() {
    use hotend_core::{CertificatePin, LanPrinterStatus, PrinterLanAddress, PrinterLanSetup};
    use hotend_desktop::confirm::CertificateConfirmation;
    use hotend_desktop::shell::LanSetup;

    let status: LanPrinterStatus = serde_json::from_value(json!({
        "state": {
            "phase": "printing", "headline": "Printing", "progress_percent": 40,
            "remaining_minutes": 12, "layer": 8, "total_layers": 20, "job_name": "box",
            "bed_c": 60.0, "problems": [], "ams": []
        },
        "nozzles": [
            {"id": 0, "current_c": 219.5, "target_c": 220.0},
            {"id": 1, "current_c": null, "target_c": null}
        ],
        "bed": {"current_c": 60.0, "target_c": 60.0},
        "chamber": {"current_c": null, "target_c": null},
        "reports": 3, "job_id": "job-1", "matched_name": "box", "connected": true, "ended": null
    }))
    .unwrap();
    let ended = LanPrinterStatus {
        job_id: None,
        matched_name: None,
        connected: false,
        ended: Some("the printer closed the connection".to_owned()),
        ..status.clone()
    };
    for status in [&status, &ended] {
        same_through::<Option<w::LanPrinterStatus>>(
            "printer_watch_latest",
            &serde_json::to_value(Some(status)).unwrap(),
        );
        let event = ShellEvent::from_core(CoreEvent::Printer {
            status: Box::new(status.clone()),
        });
        same_through::<w::ShellEvent>("a printer event", &serde_json::to_value(event).unwrap());
    }

    let empty = PrinterLanSetup {
        address: None,
        trust: "unconfirmed".to_owned(),
        ca_file: None,
        pin: None,
        access_code: "missing".to_owned(),
        access_code_store: hotend_core::SecretStoreKind::Environment,
        watching: false,
        linked: false,
        link: None,
    };
    let full = PrinterLanSetup {
        address: Some(PrinterLanAddress {
            ip: "192.168.1.50".to_owned(),
            serial: "01P00A000000001".to_owned(),
        }),
        trust: "pinned".to_owned(),
        ca_file: Some(PathBuf::from("/home/me/.config/hotend/bambu-ca.pem")),
        pin: Some(CertificatePin {
            ip: "192.168.1.50".to_owned(),
            serial: "01P00A000000001".to_owned(),
            sha256: "ab".repeat(32),
            subject: "CN=01P00A000000001".to_owned(),
            confirmed_at_ms: 1_700_000_000_000,
        }),
        access_code: "secret_store".to_owned(),
        access_code_store: hotend_core::SecretStoreKind::File,
        watching: true,
        linked: true,
        link: Some(hotend_core::PrinterLink {
            state: "not_connected".to_owned(),
            reason: Some("the printer cannot be reached".to_owned()),
            retry_in_s: Some(20),
        }),
    };
    for state in ["connecting", "connected", "not_connected", "stopped"] {
        let event = ShellEvent::from_core(CoreEvent::PrinterLink {
            link: hotend_core::PrinterLink {
                state: state.to_owned(),
                reason: None,
                retry_in_s: None,
            },
        });
        same_through::<w::ShellEvent>("a link event", &serde_json::to_value(event).unwrap());
    }
    for (confirmed, setup) in [(false, empty), (true, full)] {
        let setup = LanSetup::from_core(setup);
        same_through::<w::PrinterLanSetup>(
            "printer_lan_get",
            &serde_json::to_value(&setup).unwrap(),
        );
        let answer = CertificateConfirmation { confirmed, setup };
        same_through::<w::CertificateConfirmation>(
            "printer_certificate_check",
            &serde_json::to_value(&answer).unwrap(),
        );
    }
}

/// A snapshot export whose recorded printed file was found nowhere, on the core's own
/// values: the one shape the run above does not reach.
#[test]
fn the_snapshot_mirrors_describe_what_the_core_sends() {
    use hotend_core::{MissingPrinted, Snapshot, SnapshotExport, SnapshotFile};

    let snapshot = Snapshot {
        id: "s1".to_owned(),
        project_id: "p".to_owned(),
        name: "Printed box".to_owned(),
        version: 3,
        note: String::new(),
        created_at_ms: 1_700_000_000_000,
        printed_job_id: Some("job-1".to_owned()),
        printed_sha256: Some("e".repeat(64)),
    };
    let export = SnapshotExport {
        snapshot: snapshot.clone(),
        folder: PathBuf::from("/home/me/snapshots/Printed box"),
        files: vec![SnapshotFile {
            kind: "manifest".to_owned(),
            source: "written".to_owned(),
            path: PathBuf::from("/home/me/snapshots/Printed box/snapshot.json"),
            bytes: 420,
            sha256: "f".repeat(64),
        }],
        printed: None,
        printed_missing: Some(MissingPrinted {
            job_id: "job-1".to_owned(),
            sha256: "e".repeat(64),
            message: "printed file missing: no copy with that hash".to_owned(),
        }),
    };
    same_through::<w::Snapshot>("a snapshot", &serde_json::to_value(&snapshot).unwrap());
    same_through::<w::SnapshotExport>("snapshot_export", &serde_json::to_value(&export).unwrap());
}

/// The design review's commands: whether reviews are on, and a review that the scripted agent
/// refuses before any model request.
async fn review_commands(c: &Checker<'_>, id: &str) {
    // A provider that takes pictures; the settings as they were afterwards.
    let before = c_plain(c.shell, "settings_get", json!({})).await;
    let mut settings = before.clone();
    settings["review"]["automatic"] = json!(true);
    settings["provider"] = json!({"kind": "anthropic", "model": "scripted"});
    c_plain(c.shell, "settings_set", json!({"settings": settings})).await;
    let at = json!({"projectId": id, "version": 1});
    let answer = c
        .ok::<w::ReviewConsentAnswer>("review_consent_ask", at.clone())
        .await;
    assert_eq!(answer["agreed"], true, "{answer}");
    let mut run = at.clone();
    run["runId"] = json!("0190a8a0-0000-7000-8000-000000000001");
    c.refused("review_run", run).await;
    c_plain(c.shell, "review_consent_withdraw", json!({})).await;
    c_plain(c.shell, "settings_set", json!({"settings": before})).await;
}

/// What `review_run` answers and what the Print review carries of it, built from the core's
/// own types: every outcome, a doubt with a place and one without, and the offer.
#[test]
fn the_design_review_mirrors_describe_what_the_core_sends() {
    use hotend_core::review::{DesignReview, ReviewOffer, ReviewRecord};
    for outcome in ["ok", "refused", "cut", "unreadable", "provider_error"] {
        let record: ReviewRecord = serde_json::from_value(json!({
            "version": 2, "provider": "anthropic", "model": "claude-fable-5-2",
            "views": ["iso"], "input_sha256": "h", "outcome": outcome, "at_ms": 5, "verdict": "fix",
            "findings": [
                {"row": "grips", "kind": "unproven", "doubt": "Short lip", "where": "section XZ",
                 "why": "The section shows it", "again": 1},
                {"row": "general", "kind": "missing", "doubt": "No vent", "where": null}
            ]
        }))
        .unwrap();
        let design = DesignReview::of(&record, None);
        same_through::<w::DesignReview>(outcome, &serde_json::to_value(&design).unwrap());
    }
    let none: ReviewRecord = serde_json::from_value(json!({
        "version": 2, "provider": "anthropic", "model": "m", "views": [],
        "input_sha256": "h", "outcome": "ok"
    }))
    .unwrap();
    same_through::<w::DesignReview>(
        "no doubts",
        &serde_json::to_value(DesignReview::of(&none, None)).unwrap(),
    );
    for consented in [true, false] {
        let offer = ReviewOffer {
            consented,
            model: "claude-fable-5-2".to_owned(),
        };
        same_through::<w::ReviewOffer>("the offer", &serde_json::to_value(&offer).unwrap());
    }
}

/// Where web research comes from: the answers of its commands through their mirrors.
async fn research_commands(c: &Checker<'_>) {
    c.ok::<Vec<w::SearchSourceOption>>("research_source_options", json!({}))
        .await;
    c.refused(
        "research_consent_ask",
        json!({"source": arg(w::SearchSource::Tavily)}),
    )
    .await;
    c.ok::<w::Settings>(
        "research_source_set",
        json!({"source": arg(w::SearchSource::Keenable)}),
    )
    .await;
    c_plain(
        c.shell,
        "search_key_set",
        json!({"service": arg(w::SearchService::Keenable), "key": "kn-test-key"}),
    )
    .await;
    let answer = c
        .ok::<w::ResearchConsentAnswer>(
            "research_consent_ask",
            json!({"source": arg(w::SearchSource::Keenable)}),
        )
        .await;
    assert_eq!(answer["agreed"], true, "{answer}");
    c.ok::<Vec<w::SearchSourceOption>>("research_source_options", json!({}))
        .await;
    c_plain(c.shell, "research_consent_withdraw", json!({})).await;
    let project = c_plain(c.shell, "project_create", json!({"name": "Research caps"})).await;
    let project_id = project["id"].as_str().unwrap().to_owned();
    c.ok::<w::ResearchStatus>("research_status", json!({"projectId": project_id}))
        .await;
    let caps = w::ResearchCaps {
        searches_per_message: None,
        fetches_per_message: None,
        searches_per_project: Some(30),
        fetches_per_project: Some(3),
        room_kb: None,
    };
    let answer = c
        .ok::<w::ResearchCapsAnswer>(
            "research_caps_set",
            json!({"projectId": project_id, "caps": arg(caps)}),
        )
        .await;
    assert_eq!(answer["changed"], true, "{answer}");
    c_plain(
        c.shell,
        "search_key_status",
        json!({"service": arg(w::SearchService::Keenable)}),
    )
    .await;
    c_plain(
        c.shell,
        "search_key_delete",
        json!({"service": arg(w::SearchService::Keenable)}),
    )
    .await;
}

async fn c_plain(shell: &Shell, command: &str, args: Value) -> Value {
    match Box::pin(ipc::dispatch(shell, command, args)).await {
        Ok(answer) => answer,
        Err(error) => panic!("{command} failed: {error:?}"),
    }
}

/// What `baseline_keep` answers, built from the core's own types: the mirror reads it whole,
/// with and without a baseline it replaced.
#[test]
fn the_baseline_mirror_describes_what_the_core_sends() {
    let entry = hotend_core::ProvenBaseline {
        printer_id: "bambu-x2d".to_owned(),
        plate_type: "textured-pei".to_owned(),
        material_id: "pla-generic".to_owned(),
        printed_on: "2026-12-01".to_owned(),
        source: "kept from a print reported good in Hotend".to_owned(),
        values: hotend_core::BaselineFields {
            level: 1,
            brim_kind: "outer".to_owned(),
            brim_width_mm: 5,
            first_layer_wall_speed_mm_s: 20,
            first_layer_infill_speed_mm_s: 30,
            first_layer_bed_c: 65,
            layers_bed_c: 60,
            part_fan_off_layers: 3,
            aux_fan_first_layers_pct: 0,
            aux_fan_max_pct: 30,
            wall_loops: 3,
        },
        recorded_at_ms: 1_700_000_000_000,
    };
    for replaced in [None, Some(entry.clone())] {
        let kept = hotend_core::BaselineKept {
            kept: entry.clone(),
            replaced,
        };
        same_through::<w::BaselineKept>("baseline_keep", &serde_json::to_value(&kept).unwrap());
    }
}

/// The window names the chat and the version in every call that acts on one: a call without
/// them is refused before anything runs, and a project's gauges need their version.
#[tokio::test]
async fn a_call_without_its_chat_or_version_is_refused() {
    let shell = Shell::new(
        Err(ApiError::Internal {
            message: "no core in this test".to_owned(),
            next_step: "none".to_owned(),
        }),
        Desktop {
            prompt: Arc::new(Confirms),
            can_confirm: true,
            pickers: Arc::new(PicksFolder(PathBuf::from("/nowhere"))),
            links: Arc::new(OpensNothing),
        },
    );
    let p = "0123456789abcdef0123456789abcdef";
    let options = arg(w::PrepareOptions {
        copies: BTreeMap::new(),
        orientations: BTreeMap::new(),
        test_piece: None,
    });
    let formats = arg(vec![w::ExportFormat::Step]);
    let calls = [
        ("project_get", "chatId", json!({"projectId": p})),
        (
            "project_split_for_print",
            "version",
            json!({"projectId": p}),
        ),
        (
            "message_send",
            "chatId",
            json!({"projectId": p, "text": "hi", "answers": null, "attachments": null}),
        ),
        (
            "parameter_set",
            "chatId",
            json!({"projectId": p, "name": "w", "value": 1.0}),
        ),
        (
            "model_build",
            "chatId",
            json!({"projectId": p, "code": "x", "params": {}, "note": ""}),
        ),
        (
            "version_rebuild",
            "chatId",
            json!({"projectId": p, "version": 1}),
        ),
        (
            "version_rebuild",
            "version",
            json!({"projectId": p, "chatId": p}),
        ),
        (
            "version_revert",
            "chatId",
            json!({"projectId": p, "number": 1}),
        ),
        (
            "snapshot_restore",
            "chatId",
            json!({"projectId": p, "name": "s"}),
        ),
        (
            "measure_run",
            "chatId",
            json!({"projectId": p, "queries": []}),
        ),
        (
            "checks_run",
            "chatId",
            json!({"projectId": p, "checks": null, "sampleRanges": false}),
        ),
        (
            "views_render",
            "chatId",
            json!({"projectId": p, "views": [], "section": null, "size": [1, 1]}),
        ),
        (
            "slice_run",
            "version",
            json!({"projectId": p, "profile": "x", "plate": null, "testPiece": null}),
        ),
        ("slice_get", "version", json!({"projectId": p})),
        (
            "prepare_run",
            "version",
            json!({"projectId": p, "options": options}),
        ),
        (
            "export_run",
            "version",
            json!({"projectId": p, "formats": formats, "parts": null, "destination": "/x"}),
        ),
        ("questions_list", "version", json!({"projectId": p})),
        (
            "snapshot_create",
            "version",
            json!({"projectId": p, "name": "s", "note": ""}),
        ),
        (
            "print_project_make",
            "version",
            json!({"projectId": p, "plate": null}),
        ),
        (
            "print_propose",
            "version",
            json!({"projectId": p, "note": "", "testPiece": null}),
        ),
    ];
    for (command, missing, args) in calls {
        match ipc::dispatch(&shell, command, args.clone()).await {
            Err(DispatchError::BadArguments { reason, .. }) => assert!(
                reason.contains(&format!("missing field `{missing}`")),
                "{command}: {reason}"
            ),
            other => panic!("{command} without `{missing}` was not refused: {other:?}"),
        }
        // A null is no chat and no version either.
        let mut null = args;
        null[missing] = Value::Null;
        assert!(
            matches!(
                ipc::dispatch(&shell, command, null).await,
                Err(DispatchError::BadArguments { .. })
            ),
            "{command} with a null `{missing}` was not refused"
        );
    }
    for args in [
        json!({"projectId": p, "version": null, "cards": null, "nozzleId": null, "destination": "/x"}),
        json!({"projectId": null, "version": 1, "cards": null, "nozzleId": null, "destination": "/x"}),
    ] {
        match ipc::dispatch(&shell, "gauge_export", args).await {
            Err(DispatchError::Failed(ApiError::InvalidInput { message, .. })) => {
                assert!(message.contains("version"), "{message}");
            }
            other => panic!("gauge_export: {other:?}"),
        }
    }
}

/// The other chat's run is refused with a kind of its own, which the mirror describes.
#[test]
fn the_chat_busy_refusal_has_its_mirror() {
    let busy = serde_json::to_value(ApiError::from(hotend_core::CoreError::ChatBusy)).unwrap();
    assert_eq!(busy["kind"], "chat_busy");
    same_through::<w::ApiError>("chat_busy", &busy);
}

/// The picture commands on a report without pictures: the list is empty, the picker here
/// offers none (read as cancelled), and removing a picture it does not have is refused.
async fn picture_commands(c: &Checker<'_>, report_id: &Value) {
    let report = json!({"reportId": report_id});
    let none = c
        .ok::<Vec<w::PersonPicture>>("print_picture_list", report.clone())
        .await;
    assert_eq!(none, json!([]));
    let cancelled = c
        .ok::<Option<Vec<w::PersonPicture>>>("print_picture_add", report.clone())
        .await;
    assert!(cancelled.is_null());
    let mut unknown = report;
    unknown["sha256"] = json!("a".repeat(64));
    let refused = c.refused("print_picture_remove", unknown).await;
    assert!(
        refused.message().contains("not with this report"),
        "{}",
        refused.message()
    );
}

/// A person's picture of a print, as the core sends it in the answers of `print_picture_add`,
/// `print_picture_list` and `print_picture_remove`.
#[test]
fn the_picture_mirror_describes_what_the_core_sends() {
    let picture = hotend_core::PersonPicture {
        sha256: "b".repeat(64),
        width: 1568,
        height: 1045,
        name: "corner of the case.jpg".to_owned(),
        added_at_ms: 1_700_000_000_000,
        preview_png_base64: "iVBORw0KGgo=".to_owned(),
    };
    let list = serde_json::to_value(vec![picture.clone(), picture]).unwrap();
    same_through::<Vec<w::PersonPicture>>("print_picture_list", &list);
    same_through::<Option<Vec<w::PersonPicture>>>("print_picture_add", &list);
    same_through::<Vec<w::PersonPicture>>("print_picture_remove", &json!([]));
}

/// The camera's decoder in each state and a picture taken, as the core sends them.
#[test]
fn the_camera_mirrors_describe_what_the_core_sends() {
    use hotend_core::camera::{CameraDecoder, CameraPicture, DecoderStatus};
    for status in [
        DecoderStatus::NotFetched,
        DecoderStatus::Ready,
        DecoderStatus::Differs,
        DecoderStatus::NotAvailable,
    ] {
        let decoder = CameraDecoder {
            status,
            file: hotend_core::camera::OPENH264_FILE.to_owned(),
            notice: hotend_core::camera::CISCO_NOTICE.to_owned(),
            helper_found: true,
            look_cost: (status == DecoderStatus::Ready)
                .then(|| "One look costs at most about 2 cents.".to_owned()),
            licence: (status == DecoderStatus::Ready)
                .then(|| "Invented words, nobody's licence.".to_owned()),
        };
        same_through::<w::CameraDecoder>(
            "camera_decoder_status",
            &serde_json::to_value(decoder).unwrap(),
        );
    }
    let picture = CameraPicture {
        width: 1568,
        height: 882,
        preview_png_base64: "iVBORw0KGgo=".to_owned(),
        taken_at_ms: 1_700_000_000_000,
        key_pictures_only: true,
    };
    same_through::<w::CameraPicture>(
        "camera_take_picture",
        &serde_json::to_value(picture).unwrap(),
    );
    use hotend_core::camera_stills::{CameraStill, Moment, PrintCameraPictures};
    let stills = PrintCameraPictures {
        job_id: "job-1".to_owned(),
        stills: [
            Moment::FirstLayer,
            Moment::Interval,
            Moment::LastLayer,
            Moment::End,
        ]
        .into_iter()
        .map(|moment| CameraStill {
            sha256: "ab".repeat(32),
            width: 1568,
            height: 882,
            moment,
            layer: Some(2),
            total_layers: None,
            taken_at_ms: 1_700_000_000_000,
            preview_png_base64: "iVBORw0KGgo=".to_owned(),
            look: (moment == Moment::End).then(|| hotend_core::camera_stills::Look {
                outcome: "ok".to_owned(),
                reading: Some(hotend_core::camera_check::Reading {
                    reading: "worth_a_look".to_owned(),
                    kind: "stringing".to_owned(),
                    sentence: "Fine strings run between the parts.".to_owned(),
                }),
                model: "claude-fable-5-2".to_owned(),
                overview_stills: 9,
                at_ms: 1_700_000_000_001,
            }),
        })
        .collect(),
        rested: true,
    };
    let look = stills.stills[3].look.clone().unwrap();
    same_through::<w::PrintCameraPictures>(
        "print_camera_pictures",
        &serde_json::to_value(stills).unwrap(),
    );
    let event = ShellEvent::from_core(CoreEvent::Print {
        job_id: "job-1".to_owned(),
        project_id: "project-1".to_owned(),
        simulated: false,
        event: hotend_core::printing::PrintEvent::CameraLook {
            sha256: "ab".repeat(32),
            look,
        },
    });
    same_through::<w::ShellEvent>("a camera look", &serde_json::to_value(event).unwrap());
}

/// A chat's attachment commands: an empty list, a cancelled pick, a report's picture that
/// is not there refused before any dialog, a refused removal, and the agreement through the
/// native dialog's yes for the chosen provider, then withdrawn.
async fn attachment_commands(c: &Checker<'_>, id: &str) {
    let chat = json!({"projectId": id, "chatId": id});
    let none = c
        .ok::<Vec<w::Attachment>>("chat_attachment_list", chat.clone())
        .await;
    assert_eq!(none, json!([]));
    let mut add = chat.clone();
    add["source"] = Value::Null;
    let cancelled = c
        .ok::<Option<Vec<w::Attachment>>>("chat_attachment_add", add.clone())
        .await;
    assert!(cancelled.is_null());
    add["source"] = json!({
        "report_id": "00000000-0000-4000-8000-0000000000ee",
        "sha256": "a".repeat(64),
    });
    let refused = c.refused("chat_attachment_add", add).await;
    assert!(
        refused.message().contains("not known"),
        "{}",
        refused.message()
    );
    let mut remove = chat;
    remove["sha256"] = json!("a".repeat(64));
    c.refused("chat_attachment_remove", remove).await;

    let before = c_plain(c.shell, "settings_get", json!({})).await;
    let mut settings = before.clone();
    settings["provider"] = json!({"kind": "anthropic", "model": "scripted"});
    c_plain(c.shell, "settings_set", json!({"settings": settings})).await;
    let other = c
        .refused("attachment_consent_ask", json!({"provider": "openai"}))
        .await;
    assert!(other.message().contains("nothing was agreed to"));
    let answer = c
        .ok::<w::AttachmentConsentAnswer>(
            "attachment_consent_ask",
            json!({"provider": "anthropic"}),
        )
        .await;
    assert_eq!(answer["agreed"], true, "{answer}");
    let agreed = c_plain(c.shell, "settings_get", json!({})).await;
    assert_eq!(agreed["pictures"]["consents"][0]["provider"], "anthropic");
    c_plain(
        c.shell,
        "attachment_consent_withdraw",
        json!({"provider": "anthropic"}),
    )
    .await;
    let withdrawn = c_plain(c.shell, "settings_get", json!({})).await;
    assert_eq!(withdrawn["pictures"]["consents"], json!([]));
    c_plain(c.shell, "settings_set", json!({"settings": before})).await;
}

/// A chat's attachment as the core sends it in the answers of `chat_attachment_add`,
/// `chat_attachment_list` and `chat_attachment_remove`, waiting and sent, in each form.
#[test]
fn the_attachment_mirror_describes_what_the_core_sends() {
    use hotend_core::attachments::{AttachmentKind, Detail};
    let one = |detail, waiting, sent| hotend_core::Attachment {
        sha256: "c".repeat(64),
        kind: AttachmentKind::Picture,
        width: 1568,
        height: 1176,
        fine_width: 2576,
        fine_height: 1932,
        name: "lid corner.jpg".to_owned(),
        animated: false,
        detail,
        added_at_ms: 1_700_000_000_000,
        waiting,
        sent,
        preview_png_base64: "iVBORw0KGgo=".to_owned(),
    };
    let list = serde_json::to_value(vec![
        one(Detail::Normal, true, false),
        one(Detail::Fine, false, true),
    ])
    .unwrap();
    same_through::<Vec<w::Attachment>>("chat_attachment_list", &list);
    same_through::<Option<Vec<w::Attachment>>>("chat_attachment_add", &list);
    same_through::<Vec<w::Attachment>>("chat_attachment_remove", &json!([]));
    // What the window sends: a chosen picture and a report's picture read whole.
    let chosen = serde_json::to_value(hotend_core::Chosen {
        sha256: "c".repeat(64),
        detail: Detail::Fine,
    })
    .unwrap();
    same_through::<w::ChosenPicture>("message_send attachments", &chosen);
    let source = serde_json::to_value(hotend_core::ReportPicture {
        report_id: "00000000-0000-4000-8000-0000000000ee".to_owned(),
        sha256: "c".repeat(64),
    })
    .unwrap();
    same_through::<w::ReportPicture>("chat_attachment_add source", &source);
}
