//! From a built model to a finished job on the simulated printer, through the core's
//! facade with the stand-in slicer: prepare, slice the plate, lint, propose, review,
//! confirm, deliver, watch. Nothing here talks to a real printer or to the network.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use common::*;
use hotend_core::{
    ConfirmationAuthority, Core, CoreConfig, CoreError, CoreEvent, DeliveryChoice,
    MemorySecretStore, PrintEvent, PrintJob, PrintReview, PrinterOptions, SecretBackend, Settings,
};
use hotend_slicer::Programs;

const MODEL: &str = include_str!("../../../python/tests/models/cable_box.py");
/// A synthetic case with an opening whose width is a guess (TEST_PIECES written in).
const REGION_CASE: &str = include_str!("../../../python/tests/models/region_case.py");

/// The process's only confirmation authority, shared by the tests of this file.
fn authority() -> &'static ConfirmationAuthority {
    static AUTHORITY: OnceLock<ConfirmationAuthority> = OnceLock::new();
    AUTHORITY.get_or_init(|| ConfirmationAuthority::take().expect("taken once"))
}

struct Fixture {
    _tmp: tempfile::TempDir,
    core: Core,
    project: String,
}

/// The plate the person of these tests has on the printer, as the settings name it.
const PLATE: &str = "textured-pei";

/// What a dialog shows for a review: lines of its own around the review text of the
/// checked file, which it shows as it is.
fn dialog(review: &PrintReview) -> String {
    format!(
        "Start this print?\n\n{}\n\nPress Start to print.",
        review.review_text
    )
}

/// A core with the stand-in slicer and a built cable box, sliced for [`PLATE`].
///
/// Without a usable sandbox or without Hotend's Python environment these tests prove
/// nothing, so that fails the test. Only with `HOTEND_TEST_ALLOW_SKIP=1` it is skipped
/// instead (`None` after printing why).
async fn sliced(test: &str, printer: PrinterOptions) -> Option<Fixture> {
    sliced_for(test, printer, Some(PLATE)).await
}

/// As [`sliced`], for the plate the settings name, or for none.
async fn sliced_for(test: &str, printer: PrinterOptions, plate: Option<&str>) -> Option<Fixture> {
    let (tmp, core) = opened(test, printer).await?;
    core.settings_set(Settings {
        plate_type: plate.map(str::to_owned),
        // The stand-in slicer draws no plate preview; a Bambu Connect review needs one.
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("Cable box").await.unwrap();
    let built = core
        .model_build(&project.id, None, MODEL, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let outcome = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    // The slice is recorded with the plate the settings name and with the nozzle sizes of
    // the printer profile; the stand-in sliced for that plate, or for its own when the
    // settings name none.
    assert_eq!(outcome.record.job["plate_type"], serde_json::json!(plate));
    assert_eq!(
        outcome.record.job["nozzles"],
        serde_json::json!([{"id": 1, "diameter_mm": 0.4}, {"id": 0, "diameter_mm": 0.4}])
    );
    let bed = outcome.summary.bed.as_ref().unwrap();
    assert_eq!(bed.id, plate.unwrap_or("textured-pei"));
    // The slicer read the prepared plate, with the lid turned over.
    assert!(outcome.preparation.dir.join("plates/1/plate.3mf").is_file());
    assert!(
        outcome
            .output_path
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("input/plate.3mf")
            .is_file()
    );
    let lid = &outcome.preparation.orientations[1];
    assert_eq!(
        (lid.part.as_str(), lid.turned.as_str()),
        ("lid", "upside down")
    );
    Some(Fixture {
        _tmp: tmp,
        core,
        project: project.id,
    })
}

/// A core with the stand-in slicer and nothing in it.
async fn opened(test: &str, printer: PrinterOptions) -> Option<(tempfile::TempDir, Core)> {
    if !sandbox_ready(test) {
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
        printer,
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, Programs::StandIn).unwrap();
    Some((tmp, core))
}

fn fast() -> PrinterOptions {
    PrinterOptions {
        time_scale: 20_000.0,
        poll_interval: Duration::from_millis(10),
        ..PrinterOptions::default()
    }
}

/// The print events of one job until it reaches a state that is not `starting` or
/// `printing`.
async fn follow(
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    job_id: &str,
) -> (Vec<PrintEvent>, PrintJob) {
    let mut seen = Vec::new();
    let watch = async {
        loop {
            let Ok(CoreEvent::Print {
                job_id: id,
                simulated,
                event,
                ..
            }) = events.recv().await
            else {
                continue;
            };
            assert!(simulated);
            if id != job_id {
                continue;
            }
            seen.push(event.clone());
            if let PrintEvent::Status { job } = event
                && !["starting", "printing"].contains(&job.status.as_str())
            {
                return *job;
            }
        }
    };
    let last = tokio::time::timeout(Duration::from_secs(60), watch)
        .await
        .expect("the job ended");
    (seen, last)
}

#[tokio::test]
async fn a_confirmed_job_runs_on_the_simulated_printer_to_the_end() {
    let test = "a_confirmed_job_runs_on_the_simulated_printer_to_the_end";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;

    let printers = core.printers_list().await.unwrap();
    assert_eq!(printers.len(), 1);
    assert!(printers[0].printer.simulated);
    assert_eq!(printers[0].state.phase, "idle");
    // Only the ways this build can deliver are listed: direct control of a real printer is
    // not built and has no entry.
    let deliveries = &printers[0].deliveries;
    let enabled: Vec<(&str, bool)> = deliveries
        .iter()
        .map(|d| (d.kind.as_str(), d.enabled))
        .collect();
    assert_eq!(
        enabled,
        [
            ("simulated_printer", true),
            ("bambu_connect", true),
            ("export_to_folder", true)
        ]
    );
    assert!(deliveries.iter().all(|d| d.disabled_reason.is_none()));
    // The simulated printer is described as a simulation, in its own sentences: nothing
    // about a real printer's cloud, USB drive or pause, and no sentence shared with
    // another way.
    let simulated = &deliveries[0];
    assert_eq!(simulated.name, "Simulated printer");
    assert!(
        simulated.can.iter().any(|line| line.contains("simulated")),
        "{:?}",
        simulated.can
    );
    assert!(
        simulated
            .cannot
            .iter()
            .any(|line| line.contains("nothing is heated, moved or printed")),
        "{:?}",
        simulated.cannot
    );
    assert!(simulated.needs.is_empty(), "{:?}", simulated.needs);
    let said = [&simulated.can, &simulated.cannot, &simulated.needs]
        .into_iter()
        .flatten()
        .map(|line| line.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    for real in ["bambu cloud", "usb", "pause", "developer mode", "upload"] {
        assert!(
            !said.contains(real),
            "`{real}` on the simulated printer: {said}"
        );
    }
    for other in &deliveries[1..] {
        assert_ne!(other.can, simulated.can, "{}", other.kind);
        assert_ne!(other.cannot, simulated.cannot, "{}", other.kind);
    }

    let job = core
        .print_propose(&fixture.project, None, "first print", None)
        .await
        .unwrap();
    // The stand-in slicer's file passes the linter, and the summary is read from the file.
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert!(review.simulated);
    assert_eq!(review.summary.sha256, job.slice_sha256);
    // The cable box's guessed sizes, each with what to measure: the power strip's room (one
    // requirement) first, then the cable slot. Nothing stops the print for them.
    let guessed: Vec<(Option<String>, Option<&str>)> = review
        .guesses
        .iter()
        .map(|g| (g.words(), g.requirement.as_deref()))
        .collect();
    assert_eq!(
        guessed,
        [
            (
                Some("Inside width 120 mm".to_owned()),
                Some("holds_power_strip")
            ),
            (
                Some("Inside depth 60 mm".to_owned()),
                Some("holds_power_strip")
            ),
            (Some("Cable slot 12 mm".to_owned()), Some("cables_pass")),
        ],
        "{:?}",
        review.guesses
    );
    assert_eq!(review.summary.plate, 1);
    assert_eq!(review.summary.filaments.len(), 1);
    assert_eq!(review.summary.filaments[0].nozzle_id, Some(1));
    // The stand-in's file passes on what it is: a file for this printer, this plate and
    // this nozzle size that prints nothing, and says so.
    let codes: Vec<&str> = review.warnings.iter().map(|w| w.code.as_str()).collect();
    // The nozzle size is assumed (there is no setting for the fitted nozzle yet), and the
    // review says so. The slice carries Hotend-made plate previews (the fixture's setting):
    // a fact of the review, not a warning.
    assert_eq!(codes, ["no_moves", "nozzle_size_assumed"]);
    assert!(review.plate_previews_by_hotend);
    assert!(review.warnings[1].message.contains("0.4 mm nozzle"));
    assert_eq!(
        (review.summary.estimated_seconds, review.summary.layers),
        (Some(0), None)
    );
    assert_eq!(
        (
            review.summary.filaments[0].grams,
            review.summary.filaments[0].metres
        ),
        (Some(0.0), Some(0.0))
    );
    // The review text is the printer layer's, written from the checked file: it names
    // the declared plate and nozzle size, says that nothing is printed, and ends with
    // the file's hash.
    let text = &review.review_text;
    for line in [
        "checked for the Bambu Lab X2D.",
        "The file says it was sliced for: Bambu Lab X2D.",
        "Layers: the commands lay no plastic.",
        "Filament 1: PLA on the main nozzle (id 1), 0.4 mm nozzle. The commands push 0 m of it.",
        "Build plate: Textured PEI Plate, as chosen for this job; the file was sliced for it.",
        "Printed area: the file prints nothing.",
    ] {
        assert!(text.contains(line), "`{line}` is missing in:\n{text}");
    }
    assert!(
        text.ends_with(&format!("SHA-256 of the file: {}.", job.slice_sha256)),
        "{text}"
    );
    // The PLA spool of the AMS that feeds the main nozzle was picked.
    assert_eq!(review.spools.len(), 1);
    assert_eq!(
        (review.spools[0].nozzle_id, review.spools[0].ams_unit),
        (1, 0)
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
    assert!(core.simulated_printer_wire_log().is_empty());

    // A confirmation is given for the text the person was shown. Anything that does not
    // contain the review text word for word is refused, and the review is spent: the job
    // must be put before the person again. The hash alone was enough once; it is not now.
    let mut one_word_changed = dialog(&review);
    one_word_changed = one_word_changed.replacen("Textured PEI Plate", "Cool Plate", 1);
    let all_but_the_last_line = review
        .review_text
        .rsplit_once('\n')
        .map(|(head, _)| head.to_owned())
        .unwrap();
    for not_shown in [
        "0".repeat(64),
        job.slice_sha256.clone(),
        String::new(),
        one_word_changed,
        all_but_the_last_line,
        // Every line is there, but not in one piece.
        review.review_text.replace('\n', "\n  "),
    ] {
        let wrong = core
            .print_confirm(authority(), &job.id, &not_shown)
            .await
            .unwrap_err();
        assert!(
            matches!(&wrong, CoreError::Print(e) if e.code() == "summary_mismatch"),
            "{wrong} for {not_shown:?}"
        );
        let spent = core
            .print_confirm(authority(), &job.id, &dialog(&review))
            .await
            .unwrap_err();
        assert!(matches!(&spent, CoreError::Print(e) if e.code() == "not_reviewed"));
        assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
        assert!(core.simulated_printer_wire_log().is_empty());
        core.print_review(&job.id, DeliveryChoice::SimulatedPrinter)
            .await
            .unwrap();
    }

    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    let mut events = core.events();
    let started = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap();
    assert_eq!(started.status, "starting");
    assert_eq!(started.delivery.as_deref(), Some("simulated_printer"));
    assert!(started.detail.simulated);
    let (seen, last) = follow(&mut events, &job.id).await;
    assert_eq!(last.status, "finished", "{last:?}");
    let states: Vec<&str> = seen
        .iter()
        .filter_map(|event| match event {
            PrintEvent::Status { job } => Some(job.status.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(states, ["starting", "printing", "finished"]);
    assert!(seen.iter().any(|e| matches!(e, PrintEvent::Phase { .. })));
    assert!(
        seen.iter()
            .any(|e| matches!(e, PrintEvent::Progress { .. }))
    );
    assert_eq!(core.print_status(&job.id).await.unwrap(), last);
    // The simulated printer was sent exactly one start, after the confirmation.
    let wire = core.simulated_printer_wire_log();
    assert_eq!(
        wire.iter()
            .filter(|line| line.contains("project_file"))
            .count(),
        1,
        "{wire:?}"
    );
    // A finished job cannot be confirmed again, and the audit log has the whole story.
    assert!(
        core.print_review(&job.id, DeliveryChoice::SimulatedPrinter)
            .await
            .is_err()
    );
    let audit = core.audit_log(Some(&fixture.project), 100).await.unwrap();
    let printed: Vec<&str> = audit
        .iter()
        .rev()
        .filter(|entry| entry.kind == "print")
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(printed, ["starting", "printing", "finished"]);
}

#[tokio::test]
async fn a_printer_that_accepts_the_start_and_stays_idle_is_reported_as_not_started() {
    let test = "a_printer_that_accepts_the_start_and_stays_idle_is_reported_as_not_started";
    let options = PrinterOptions {
        stays_idle_after_start: true,
        ..fast()
    };
    let Some(fixture) = sliced(test, options).await else {
        return;
    };
    let core = &fixture.core;
    let job = core
        .print_propose(&fixture.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    let mut events = core.events();
    core.print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    let (_, last) = follow(&mut events, &job.id).await;
    assert_eq!(last.status, "not_started");
    let message = last.detail.message.unwrap();
    assert!(
        message.contains("idle") || message.contains("did not"),
        "{message}"
    );
}

#[tokio::test]
async fn a_job_left_running_by_a_core_that_closed_is_reported_as_failed() {
    let test = "a_job_left_running_by_a_core_that_closed_is_reported_as_failed";
    // Real time: the print cannot finish during the test.
    let slow = PrinterOptions {
        time_scale: 1.0,
        poll_interval: Duration::from_millis(10),
        ..PrinterOptions::default()
    };
    let Some(fixture) = sliced(test, slow).await else {
        return;
    };
    let Fixture {
        _tmp: tmp,
        core,
        project,
    } = fixture;
    let job = core.print_propose(&project, None, "", None).await.unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    let started = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    assert_eq!(started.status, "starting");
    let open = async || {
        Core::open(CoreConfig {
            data_dir: Some(tmp.path().join("data")),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            ..CoreConfig::default()
        })
        .await
        .unwrap()
    };

    // Another core next to the one that runs the job leaves the job alone.
    let beside = open().await;
    let seen = beside.print_status(&job.id).await.unwrap();
    assert!(
        ["starting", "printing"].contains(&seen.status.as_str()),
        "{seen:?}"
    );
    drop(beside);

    // The core that ran it is gone, and with it the simulated printer.
    drop(core);
    let alone = open().await;
    let ended = alone.print_status(&job.id).await.unwrap();
    assert_eq!(ended.status, "failed");
    assert_eq!(ended.delivery.as_deref(), Some("simulated_printer"));
    let message = ended.detail.message.unwrap();
    assert!(message.contains("Hotend closed"), "{message}");
    let audit = alone.audit_log(Some(&project), 100).await.unwrap();
    let last = audit.iter().find(|entry| entry.kind == "print").unwrap();
    assert_eq!(last.name, "failed");
    assert_eq!(last.detail["job"], job.id.as_str());
}

#[tokio::test]
async fn a_job_can_be_handed_to_bambu_connect_or_exported_instead() {
    let test = "a_job_can_be_handed_to_bambu_connect_or_exported_instead";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;

    let job = core
        .print_propose(&fixture.project, None, "hand off", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap();
    assert!(!review.simulated && review.printer.is_none() && review.spools.is_empty());
    let handed = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    assert_eq!(handed.status, "handed_off");
    let link = handed.detail.link.unwrap();
    assert!(link.starts_with("bambu-connect://import-file?"), "{link}");
    let placed = handed.detail.path.unwrap();
    assert!(placed.starts_with(core.data_dir().join("handoff")) && placed.is_file());

    let out = tempfile::tempdir().unwrap();
    let job = core
        .print_propose(&fixture.project, None, "export", None)
        .await
        .unwrap();
    let delivery = DeliveryChoice::ExportToFolder {
        folder: out.path().to_path_buf(),
    };
    let review = core.print_review(&job.id, delivery).await.unwrap();
    let exported = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    assert_eq!(exported.status, "exported");
    let written = exported.detail.path.unwrap();
    assert!(written.starts_with(out.path().canonicalize().unwrap()));
    assert_eq!(sha256(&written), job.slice_sha256);
    // Neither path touched the simulated printer.
    assert!(core.simulated_printer_wire_log().is_empty());

    // A folder that does not exist fails the delivery and leaves the job pending.
    let job = core
        .print_propose(&fixture.project, None, "nowhere", None)
        .await
        .unwrap();
    let delivery = DeliveryChoice::ExportToFolder {
        folder: out.path().join("missing"),
    };
    let review = core.print_review(&job.id, delivery).await.unwrap();
    assert!(
        core.print_confirm(authority(), &job.id, &review.review_text)
            .await
            .is_err()
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
}

#[tokio::test]
async fn a_print_is_checked_for_the_plate_the_person_chose_and_for_no_other() {
    let test = "a_print_is_checked_for_the_plate_the_person_chose_and_for_no_other";
    // Sliced without a chosen plate: the stand-in slices for its own plate, which nobody
    // chose, so the slice cannot become a print.
    let Some(fixture) = sliced_for(test, fast(), None).await else {
        return;
    };
    let core = &fixture.core;
    let job = core
        .print_propose(&fixture.project, None, "", None)
        .await
        .unwrap();
    let refused = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, CoreError::Print(e) if e.code() == "bed_type_not_chosen"),
        "{refused}"
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");

    // Choosing a plate afterwards does not make the old slice one for that plate.
    let choose = async |plate: &str| {
        core.settings_set(Settings {
            plate_type: Some(plate.to_owned()),
            ..Settings::default()
        })
        .await
        .unwrap();
    };
    choose("cool").await;
    let refused = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, CoreError::Print(e) if e.code() == "bed_type_not_chosen"),
        "{refused}"
    );

    // Sliced again for the Cool Plate: the file says Cool Plate, the job declares the
    // Cool Plate, and the review says so.
    core.slice_run(&fixture.project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let job = core
        .print_propose(&fixture.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert!(
        review
            .review_text
            .contains("Build plate: Cool Plate, as chosen for this job"),
        "{}",
        review.review_text
    );

    // The person puts another plate on the printer and says so: the file sliced for the
    // Cool Plate is not delivered for it, by any way out.
    choose("textured-pei").await;
    for delivery in [
        DeliveryChoice::SimulatedPrinter,
        DeliveryChoice::BambuConnect,
    ] {
        let refused = core.print_review(&job.id, delivery).await.unwrap_err();
        assert!(
            matches!(&refused, CoreError::Print(e) if e.code() == "plate_changed"),
            "{refused}"
        );
        let text = refused.to_string();
        assert!(
            text.contains("Cool Plate") && text.contains("`textured-pei`"),
            "{text}"
        );
    }
    // The review made before the change is not a way around it: the refused review
    // replaced it.
    let stale = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap_err();
    assert!(
        matches!(&stale, CoreError::Print(e) if e.code() == "not_reviewed"),
        "{stale}"
    );
    // Nor is a review that is still held when the plate changes: reviewed for the Cool
    // Plate, then the settings change, then the confirmation arrives.
    choose("cool").await;
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    choose("textured-pei").await;
    let stale = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap_err();
    assert!(
        matches!(&stale, CoreError::Print(e) if e.code() == "plate_changed"),
        "{stale}"
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");

    // Every plate the slicer knows now has facts in the G-code check (the High Temp and
    // Engineering plates from PETG slices, 30 November 2026): a job for one of them is not
    // refused as a plate the check knows nothing about.
    choose("high-temp").await;
    core.slice_run(&fixture.project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let job = core
        .print_propose(&fixture.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await;
    assert!(
        !matches!(&review, Err(CoreError::Print(e)) if e.code() == "unsupported"),
        "{review:?}"
    );
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// How many start commands the simulated printer was sent.
fn starts(core: &Core) -> usize {
    core.simulated_printer_wire_log()
        .iter()
        .filter(|line| line.contains("project_file"))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_that_races_a_confirmation_never_leaves_a_started_job_unwatched() {
    let test = "a_cancel_that_races_a_confirmation_never_leaves_a_started_job_unwatched";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let (mut withdrawn, mut started) = (0, 0);
    for round in 0..24u64 {
        let job = core
            .print_propose(&fixture.project, None, "race", None)
            .await
            .unwrap();
        let review = core
            .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
            .await
            .unwrap();
        let before = starts(core);
        let confirm = {
            let (core, id, sha) = (core.clone(), job.id.clone(), review.summary.sha256.clone());
            tokio::spawn(async move { core.print_confirm(authority(), &id, &sha).await })
        };
        let cancel = {
            let (core, id) = (core.clone(), job.id.clone());
            tokio::spawn(async move {
                // Another point of the confirmation each round.
                tokio::time::sleep(Duration::from_micros(round * 150)).await;
                core.print_cancel(&id).await
            })
        };
        let confirmed = confirm.await.unwrap();
        let cancelled = cancel.await.unwrap();
        let sent = starts(core) - before;
        assert!(sent <= 1, "round {round}");
        assert_eq!(
            confirmed.is_ok(),
            sent == 1,
            "round {round}: the confirmation answered {confirmed:?}, starts sent: {sent}"
        );

        // Whatever the order, the job comes to rest, and what it says is what happened.
        let mut last = core.print_status(&job.id).await.unwrap();
        for _ in 0..600 {
            if !["starting", "printing"].contains(&last.status.as_str()) {
                break;
            }
            // A stop that reached the printer before the start is repeated, as a person
            // would press Cancel again.
            let _ = core.print_cancel(&job.id).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            last = core.print_status(&job.id).await.unwrap();
        }
        let message = last.detail.message.clone().unwrap_or_default();
        if sent == 0 {
            // Nothing was started: the cancel came first and withdrew the job.
            assert!(cancelled.is_ok(), "round {round}: {cancelled:?}");
            assert_eq!(last.status, "cancelled", "round {round}: {last:?}");
            assert_eq!(message, "withdrawn before it was confirmed");
            assert!(!last.detail.simulated && last.delivery.is_none());
            withdrawn += 1;
        } else {
            // The printer was started: the job was followed to its end on the printer and
            // is recorded as a job that was sent there (a stop before the first layer
            // reads `failed` or `not_started`), never as withdrawn before it began.
            assert!(
                ["cancelled", "finished", "failed", "not_started"].contains(&last.status.as_str()),
                "round {round}: {last:?}"
            );
            assert_ne!(message, "withdrawn before it was confirmed", "{last:?}");
            assert!(last.detail.simulated, "round {round}: {last:?}");
            assert_eq!(last.delivery.as_deref(), Some("simulated_printer"));
            started += 1;
        }
        // The printer is free again for the next round.
        for _ in 0..600 {
            let phase = core.printers_list().await.unwrap()[0].state.phase.clone();
            if ["idle", "finished", "failed"].contains(&phase.as_str()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    eprintln!("{test}: {withdrawn} round(s) withdrawn first, {started} started first");
    assert_eq!(withdrawn + started, 24);
}

#[tokio::test]
async fn a_job_proposed_before_the_version_was_laid_out_again_is_not_reviewed() {
    let test = "a_job_proposed_before_the_version_was_laid_out_again_is_not_reviewed";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let job = core
        .print_propose(&fixture.project, None, "old", None)
        .await
        .unwrap();
    // The job can be reviewed as long as the layout is the one that was sliced; the review
    // names the plate of the layout and its pieces.
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(review.plate, 1);
    assert_eq!(review.pieces, ["box", "lid"]);

    let options = hotend_core::PrepareOptions {
        copies: [("lid".to_owned(), 2)].into(),
        ..Default::default()
    };
    core.prepare_run(&fixture.project, None, options)
        .await
        .unwrap();
    assert!(
        core.slice_get(&fixture.project, None)
            .await
            .unwrap()
            .is_none()
    );
    let error = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap_err();
    let CoreError::Print(inner) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(inner.code(), "slice_changed", "{error}");
    assert!(error.to_string().contains("laid out"), "{error}");
    // A review that was on the screen while the version was laid out again cannot be
    // confirmed either.
    let sliced = core
        .slice_run(&fixture.project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let job = core
        .print_propose(&fixture.project, None, "new", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(review.summary.sha256, sliced.summary.sha256);
    core.prepare_run(&fixture.project, None, Default::default())
        .await
        .unwrap();
    let error = core
        .print_confirm(authority(), &job.id, &review.summary.sha256)
        .await
        .unwrap_err();
    let CoreError::Print(inner) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(inner.code(), "slice_changed", "{error}");
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
    assert!(core.simulated_printer_wire_log().is_empty());
}

#[tokio::test]
async fn the_review_names_the_plate_of_the_layout_not_the_plate_inside_the_file() {
    let test = "the_review_names_the_plate_of_the_layout_not_the_plate_inside_the_file";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let options = hotend_core::PrepareOptions {
        copies: [("box".to_owned(), 12), ("lid".to_owned(), 12)].into(),
        ..Default::default()
    };
    let layout = core
        .prepare_run(&fixture.project, None, options)
        .await
        .unwrap();
    assert!(layout.plates.len() >= 2, "{} plate(s)", layout.plates.len());
    let sliced = core
        .slice_run(&fixture.project, None, "demo-0.20mm", Some(2), None)
        .await
        .unwrap();
    assert_eq!(sliced.record.job["plate"], 2);
    let job = core
        .print_propose(&fixture.project, None, "plate 2", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(review.plate, 2);
    let on_plate: Vec<&str> = layout.plates[1]
        .items
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(review.pieces, on_plate);
    // The sliced file holds one plate, its first.
    assert_eq!(review.summary.plate, 1);
}

#[tokio::test]
async fn a_layout_in_which_nothing_fits_is_stored_and_says_why() {
    let test = "a_layout_in_which_nothing_fits_is_stored_and_says_why";
    let Some((_tmp, core)) = opened(test, fast()).await else {
        return;
    };
    let shown =
        |error: CoreError| serde_json::to_value(hotend_core::ApiError::from(&error)).unwrap();
    let slab = |side: f64, thickness: f64| {
        format!(
            "from build123d import *\n\nPARAMS = {{}}\n\n\ndef build(p, ctx):\n    \
             bottom = (Align.CENTER, Align.CENTER, Align.MIN)\n    \
             return {{\"slab\": Box({side:.1}, {side:.1}, {thickness:.1}, align=bottom)}}\n"
        )
    };

    // The 254 mm square fits the bare 256 mm bed. At 110 mm thick it cannot
    // fit after margins, even on edge at 45 degrees (257.4 mm).
    // Keep the margin-only case aligned with the engine's build-volume test.
    let project = core.project_create("Slab").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &slab(254.0, 110.0),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    let version = built
        .version
        .unwrap_or_else(|| panic!("{:?}", built.result.error))
        .number;
    let layout = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert_eq!(layout.status, hotend_core::EngineStatus::CheckError);
    assert!(layout.plates.is_empty());
    assert_eq!(layout.unplaced.len(), 1);
    assert!(
        layout.unplaced[0].reason.contains("larger than"),
        "{:?}",
        layout.unplaced
    );
    // It is stored: the window shows it after a reload.
    let stored = core
        .preparation_get(&project.id, version)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.unplaced, layout.unplaced);
    let refused = shown(
        core.slice_run(&project.id, None, "demo-0.20mm", None, None)
            .await
            .unwrap_err(),
    );
    assert_eq!(refused["kind"], "slicer", "{refused}");

    // A version that passed its checks on the printer it was built for, sliced after the
    // settings moved to a printer with a smaller bed: no plate, and the answer says which
    // piece and what to do about it.
    let project = core.project_create("Smaller bed").await.unwrap();
    let built = core
        .model_build(&project.id, None, &slab(230.0, 5.0), Default::default(), "")
        .await
        .unwrap();
    assert_eq!(
        built.result.status,
        hotend_core::EngineStatus::Ok,
        "{:?}",
        built.result.checks
    );
    let before = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert_eq!(before.status, hotend_core::EngineStatus::Ok);
    assert_eq!(before.plates.len(), 1);
    assert!(before.unplaced.is_empty());
    let mut settings = core.settings_get().await.unwrap();
    settings.printer_id = "prusa-mk4s".to_owned();
    core.settings_set(settings).await.unwrap();
    let refused = shown(
        core.slice_run(&project.id, None, "demo-0.20mm", None, None)
            .await
            .unwrap_err(),
    );
    assert_eq!(refused["kind"], "slicer", "{refused}");
    assert_eq!(refused["code"], "no_plate", "{refused}");
    let message = refused["message"].as_str().unwrap();
    assert!(
        message.contains("nothing could be placed") && message.contains("`slab`"),
        "{message}"
    );
    // A change of printer must not turn into a request to resize the design.
    let next = refused["next_step"].as_str().unwrap();
    assert!(
        next.contains("compatible printer") && next.contains("separate split copy"),
        "{refused}"
    );
    assert!(!next.contains("smaller"), "{refused}");
    let original = built.version.unwrap();
    let after = core.project_get(&project.id, None).await.unwrap();
    assert_eq!(after.project.current_version, Some(original.number));
    assert_eq!(after.versions, [original]);
    assert!(core.slice_get(&project.id, None).await.unwrap().is_none());
}

#[tokio::test]
async fn a_version_built_for_another_material_says_so_when_it_is_prepared() {
    let test = "a_version_built_for_another_material_says_so_when_it_is_prepared";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    // Prepared and sliced for what it was built for: nothing to say.
    let first = core
        .slice_get(&fixture.project, None)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !first
            .preparation
            .warnings
            .iter()
            .any(|w| w.contains("built and checked")),
        "{:?}",
        first.preparation.warnings
    );

    let mut settings = core.settings_get().await.unwrap();
    settings.material.id = "tpu-generic".to_owned();
    settings.material.family = "TPU".to_owned();
    core.settings_set(settings).await.unwrap();
    let again = core
        .slice_run(&fixture.project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    assert_eq!(again.preparation.material_id, "tpu-generic");
    let warning = again
        .preparation
        .warnings
        .iter()
        .find(|w| w.contains("built and checked"))
        .unwrap_or_else(|| panic!("{:?}", again.preparation.warnings));
    assert!(
        warning.contains("`pla-generic`")
            && warning.contains("`tpu-generic`")
            && warning.contains("build it again"),
        "{warning}"
    );
    // The person who confirms the print sees it too: the review, which
    // the window, the CLI and the native confirmation show, carries it as a warning.
    let job = core
        .print_propose(&fixture.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap();
    let seen = review
        .warnings
        .iter()
        .find(|finding| finding.code == "built_for_other")
        .unwrap_or_else(|| panic!("{:?}", review.warnings));
    assert!(
        seen.message.contains("`pla-generic`") && seen.message.contains("`tpu-generic`"),
        "{}",
        seen.message
    );
    core.print_cancel(&job.id).await.unwrap();

    // Built again for the new material, the warning is gone.
    core.model_build(&fixture.project, None, MODEL, Default::default(), "for TPU")
        .await
        .unwrap()
        .version
        .expect("the box builds for TPU");
    let rebuilt = core
        .prepare_run(&fixture.project, None, Default::default())
        .await
        .unwrap();
    assert!(
        !rebuilt
            .warnings
            .iter()
            .any(|w| w.contains("built and checked")),
        "{:?}",
        rebuilt.warnings
    );
}

#[tokio::test]
async fn material_change_expires_heat_evidence_until_a_parameterless_rebuild() {
    let Some((_tmp, core)) = opened("material change", fast()).await else {
        return;
    };
    let mut settings = Settings {
        plate_type: Some(PLATE.to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings.material.id = "petg-basic".into();
    settings.material.family = "PETG".into();
    core.settings_set(settings.clone()).await.unwrap();
    let id = core.project_create("Dashboard stand").await.unwrap().id;
    let code = r#"from build123d import Box
PARAMS = {}
CONTRACT = {"name":"stand", "parts":["stand"], "requirements":[
    {"id":"heat", "kind":"heat_limit", "place":"car_cabin", "place_from":"said", "provenance":"guessed"},
    {"id":"wall", "kind":"wall_min", "part":"stand", "value":1.5, "provenance":"measured"}]}
USE = {"kind":"stand", "characteristics":[
    {"id":"takes_heat", "what":"Kept in a car", "feature":"block", "proof":{"requirement":"heat"}},
    {"id":"thick", "what":"Walls at least 1.5 mm", "feature":"base", "proof":{"requirement":"wall"}}]}
def build(p, ctx):
    return {"stand": Box(40, 30, 10)}
"#;
    let built = core
        .model_build(&id, None, code, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let original = built.version.unwrap();
    assert!(original.params.is_empty());
    let heat = |review: &PrintReview| {
        review
            .use_table
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .find(|r| r.id == "takes_heat")
            .unwrap()
            .clone()
    };
    async fn review(core: &Core, id: &str) -> PrintReview {
        core.slice_run(id, None, "demo-0.20mm", None, None)
            .await
            .unwrap();
        let job = core.print_propose(id, None, "", None).await.unwrap();
        // Review only. The simulated printer has PLA loaded and cannot review a PETG spool.
        let review = core
            .print_review(&job.id, DeliveryChoice::BambuConnect)
            .await
            .unwrap();
        core.print_cancel(&job.id).await.unwrap();
        review
    }
    settings.material.id = "pla-generic".into();
    settings.material.family = "PLA".into();
    core.settings_set(settings.clone()).await.unwrap();
    let stale = review(&core, &id).await;
    let row = heat(&stale);
    assert_eq!(row.state, "stale");
    assert!(row.open && row.line.contains("rebuild") && !row.line.contains("checked on the model"));
    assert!(
        stale
            .use_table
            .unwrap()
            .rows
            .iter()
            .any(|r| r.id == "thick" && r.state == "checked")
    );
    assert!(stale.fits.is_empty() && stale.proven.is_empty() && stale.design_review.is_none());
    assert!(stale.review_offer.is_none());
    assert!(stale.warnings.iter().any(|w| w.code == "built_for_other"));

    // No irreversible invalidation of the original evidence.
    let pla = settings.clone();
    settings.material.id = "petg-basic".into();
    settings.material.family = "PETG".into();
    core.settings_set(settings).await.unwrap();
    assert_eq!(heat(&review(&core, &id).await).state, "on_guess");
    core.settings_set(pla).await.unwrap();
    let fresh = core
        .version_rebuild(&id, None, original.number)
        .await
        .unwrap()
        .version
        .unwrap();
    assert_eq!(fresh.parent, Some(original.number));
    assert_eq!(fresh.code_sha256, original.code_sha256);
    assert!(core.slice_get(&id, None).await.unwrap().is_none());
    assert!(
        core.version_rebuild(&id, None, original.number)
            .await
            .is_err()
    );
    let now = review(&core, &id).await;
    assert_eq!(heat(&now).state, "not_met");
    assert!(!now.warnings.iter().any(|w| w.code == "built_for_other"));
    assert!(core.simulated_printer_wire_log().is_empty());
}

#[tokio::test]
async fn a_wrong_value_is_answered_as_one_not_as_a_broken_machine() {
    let test = "a_wrong_value_is_answered_as_one_not_as_a_broken_machine";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let shown =
        |error: CoreError| serde_json::to_value(hotend_core::ApiError::from(&error)).unwrap();

    // A part the version does not have.
    let options = hotend_core::PrepareOptions {
        copies: [("handle".to_owned(), 2)].into(),
        ..Default::default()
    };
    let error = shown(
        core.prepare_run(&fixture.project, None, options)
            .await
            .unwrap_err(),
    );
    assert_eq!(error["kind"], "invalid_input", "{error}");
    assert!(
        error["message"].as_str().unwrap().contains("box, lid"),
        "{error}"
    );

    // A nozzle the printer does not have.
    let reading = hotend_core::GaugeReading {
        feature: hotend_core::GaugeFeature::Hole,
        drawn: 6.0,
        measured: 5.9,
    };
    let error = shown(
        core.calibration_record(vec![reading], Some(7))
            .await
            .unwrap_err(),
    );
    assert_eq!(error["kind"], "invalid_input", "{error}");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("no nozzle with the id 7"),
        "{error}"
    );

    // What the engine itself refuses for its content is a value to correct too.
    let far = hotend_core::GaugeReading {
        feature: hotend_core::GaugeFeature::Peg,
        drawn: 6.0,
        measured: 9.0,
    };
    let error = shown(core.calibration_record(vec![far], None).await.unwrap_err());
    assert_eq!(error["kind"], "engine", "{error}");
    assert_eq!(error["code"], "bad_request", "{error}");
    assert_ne!(
        error["next_step"].as_str().unwrap_or(""),
        "Run the doctor report; it says what is missing on this machine and how to fix it.",
        "{error}"
    );
}

/// The editable Bambu Studio project is made by the real Bambu Studio only: with the
/// stand-in the facade refuses with a clear message and makes nothing, and nothing about a
/// project can be reviewed or handed over without one.
#[tokio::test]
async fn the_stand_in_makes_no_editable_project_and_nothing_can_be_handed_over() {
    let test = "the_stand_in_makes_no_editable_project_and_nothing_can_be_handed_over";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let refused = core
        .print_project_make(&fixture.project, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, CoreError::Slice(e) if e.code() == "stand_in_slicer"),
        "{refused}"
    );
    let text = refused.to_string();
    assert!(
        text.contains("real Bambu Studio") && text.contains("stand-in"),
        "{text}"
    );
    assert!(
        core.print_projects(&fixture.project)
            .await
            .unwrap()
            .is_empty()
    );
    let version = core.project_get(&fixture.project, None).await.unwrap();
    let number = version.project.current_version.unwrap();
    let projects = core
        .data_dir()
        .join("projects")
        .join(&fixture.project)
        .join("versions")
        .join(number.to_string())
        .join("slicer-project");
    assert!(
        !projects.exists() || std::fs::read_dir(&projects).unwrap().next().is_none(),
        "nothing was made in {}",
        projects.display()
    );

    // Without a made project there is nothing to review or hand over.
    let missing = core
        .print_project_review(
            "no-such-project",
            hotend_core::ProjectDestination::BambuStudio,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&missing, CoreError::Print(e) if e.code() == "not_found"),
        "{missing}"
    );
    let unreviewed = core
        .print_project_deliver(authority(), "no-such-project", "anything")
        .await
        .unwrap_err();
    assert!(
        matches!(&unreviewed, CoreError::Print(e) if e.code() == "not_reviewed"),
        "{unreviewed}"
    );
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// A proven baseline for the printer, plate and material of the settings, as a holder
/// print that held is recorded, with the brim width `brim_mm`.
fn print_baseline(settings: &Settings, brim_mm: i64) -> hotend_core::ProvenBaseline {
    hotend_core::ProvenBaseline {
        printer_id: settings.printer_id.clone(),
        plate_type: settings.plate_type.clone().unwrap(),
        material_id: settings.material.id.clone(),
        printed_on: "2026-11-17".to_owned(),
        source: "holder print, reported good".to_owned(),
        values: hotend_core::BaselineFields {
            level: 1,
            brim_kind: "outer".to_owned(),
            brim_width_mm: brim_mm,
            first_layer_wall_speed_mm_s: 20,
            first_layer_infill_speed_mm_s: 30,
            first_layer_bed_c: 65,
            layers_bed_c: 60,
            part_fan_off_layers: 3,
            aux_fan_first_layers_pct: 0,
            aux_fan_max_pct: 30,
            wall_loops: 3,
        },
        recorded_at_ms: 0,
    }
}

fn code_of(error: &CoreError) -> &'static str {
    match error {
        CoreError::Print(inner) => inner.code(),
        other => panic!("not a print error: {other:?}"),
    }
}

/// A print job is reviewed and confirmed only while the plate's print plan is the one it
/// was sliced with: a proven baseline recorded or changed after the job was proposed (or
/// while its review is on the screen) refuses the review and the confirmation. A slice
/// made with a proven baseline is current: the plan is computed with the baseline
/// everywhere, `plan_is_current` included.
#[tokio::test]
async fn a_job_whose_print_plan_changed_is_not_reviewed_or_confirmed() {
    let test = "a_job_whose_print_plan_changed_is_not_reviewed_or_confirmed";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let project = fixture.project.as_str();
    let first = core.slice_get(project, None).await.unwrap().unwrap();
    let version = first.record.version;
    let plan = first.record.job["plan_sha256"]
        .as_str()
        .expect("the slice was made with Hotend's print plan")
        .to_owned();
    assert!(
        core.gateway()
            .plan_is_current(project, version, 1, &plan)
            .unwrap()
    );
    let job = core
        .print_propose(project, None, "before", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();

    // A proven baseline is recorded while the review is on the screen: the plan changes,
    // and the reviewed file is not what Hotend would print now.
    let settings = core.settings_get().await.unwrap();
    core.baseline_set(print_baseline(&settings, 5))
        .await
        .unwrap();
    assert!(
        !core
            .gateway()
            .plan_is_current(project, version, 1, &plan)
            .unwrap()
    );
    let refused = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");
    assert!(
        refused
            .to_string()
            .contains("print settings of this plate changed"),
        "{refused}"
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
    // The refused confirmation used the review up, and the job is not reviewed again.
    let again = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap_err();
    assert_eq!(code_of(&again), "not_reviewed", "{again}");
    let refused = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");
    let refused = core
        .print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");

    // Sliced again with the baseline: that plan is current, and its job is reviewed.
    let second = core
        .slice_run(project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let with_baseline = second.record.job["plan_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(with_baseline, plan);
    assert!(
        core.gateway()
            .plan_is_current(project, version, 1, &with_baseline)
            .unwrap()
    );
    let job = core
        .print_propose(project, None, "with the baseline", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    // The baseline changes between the review and the confirmation: refused.
    core.baseline_set(print_baseline(&settings, 6))
        .await
        .unwrap();
    let refused = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// An editable project is reviewed and handed over only while its plan is the plate's plan
/// with the proven baseline: one made with a baseline is reviewed, and a baseline changed
/// between the review and the hand-over refuses it (`project_stale`), with nothing written.
/// The stand-in makes no project, so the project is recorded here as `print_project_make`
/// records one, with the plan's own sliced file as its test slice.
#[tokio::test]
async fn an_editable_project_whose_plan_changed_is_not_handed_over() {
    let test = "an_editable_project_whose_plan_changed_is_not_handed_over";
    let Some(fixture) = sliced(test, fast()).await else {
        return;
    };
    let core = &fixture.core;
    let project = fixture.project.as_str();
    let settings = core.settings_get().await.unwrap();
    core.baseline_set(print_baseline(&settings, 5))
        .await
        .unwrap();
    let sliced = core
        .slice_run(project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let plan = sliced.record.job["plan_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let version = sliced.record.version;

    let version_dir = sliced.preparation.dir.parent().unwrap().to_path_buf();
    let folder = format!("1-{}", &plan[..16]);
    let project_dir = version_dir.join("slicer-project").join(&folder);
    std::fs::create_dir_all(&project_dir).unwrap();
    let project_bytes = b"PK\x03\x04 an editable project".to_vec();
    std::fs::write(project_dir.join("project.3mf"), &project_bytes).unwrap();
    std::fs::copy(&sliced.output_path, project_dir.join("test.gcode.3mf")).unwrap();
    let mut test_slice = sliced.summary.clone();
    test_slice.output = "test.gcode.3mf".to_owned();
    let project_sha256 = hotend_core::util::sha256_hex(&project_bytes);
    let export = hotend_core::ProjectExportSummary {
        project: "project.3mf".to_owned(),
        sha256: project_sha256.clone(),
        keys: hotend_core::ProjectKeys::default(),
        slice: test_slice,
        proof: "passed".to_owned(),
        stand_in: false,
    };
    let id = hotend_core::util::new_id();
    let data = hotend_core::paths::DataDir::resolve(Some(core.data_dir())).unwrap();
    let store = hotend_core::store::Store::open(&data.db_path()).unwrap();
    store
        .put_project_export(&hotend_core::store::ProjectExportRecord {
            id: id.clone(),
            project_id: project.to_owned(),
            version,
            plate: 1,
            plan_sha256: plan.clone(),
            profile_hash: sliced.record.profile_hash.clone(),
            slice_sha256: sliced.summary.sha256.clone(),
            folder,
            sha256: project_sha256,
            summary: serde_json::json!(export),
            delivery: None,
            detail: serde_json::json!({}),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();

    // The project's plan, made with the baseline, is current: it is reviewed.
    let out = tempfile::tempdir().unwrap();
    let destination = hotend_core::ProjectDestination::Folder {
        folder: out.path().to_path_buf(),
    };
    let review = core
        .print_project_review(&id, destination.clone())
        .await
        .unwrap();
    assert!(
        review
            .review_text
            .contains("Where it goes: saved in the folder")
    );

    // The baseline changes before the hand-over: refused, nothing written.
    core.baseline_set(print_baseline(&settings, 6))
        .await
        .unwrap();
    let shown = format!("Save this project?\n\n{}\n", review.review_text);
    let refused = core
        .print_project_deliver(authority(), &id, &shown)
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "project_stale", "{refused}");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    let refused = core
        .print_project_review(&id, destination)
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "project_stale", "{refused}");
    // The review was used up: with the baseline the project was made with restored, its
    // plan is the plate's plan again, and the old confirmation is still refused, as not
    // reviewed.
    core.baseline_set(print_baseline(&settings, 5))
        .await
        .unwrap();
    assert!(
        core.gateway()
            .plan_is_current(project, version, 1, &plan)
            .unwrap(),
        "restoring the baseline restores the plan"
    );
    let refused = core
        .print_project_deliver(authority(), &id, &shown)
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "not_reviewed", "{refused}");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

/// The sample phone case in Generic TPU from the outside holder, as the app makes it: built,
/// prepared, planned, sliced by the stand-in, proposed and reviewed. The real program's half
/// is in `real_bambu_studio.rs`. Nothing is confirmed or delivered.
#[tokio::test]
async fn the_phone_case_in_tpu_is_planned_for_the_outside_holder_and_its_review_names_tpu() {
    let test = "the_phone_case_in_tpu_is_planned_for_the_outside_holder_and_its_review_names_tpu";
    let Some((_tmp, core)) = tpu_core(test, Programs::StandIn, |_| {}).await else {
        return;
    };
    let case = phone_case(&core).await;
    // The stand-in proves nothing about the settings, and does not claim to.
    let codes: Vec<&str> = case
        .slice
        .summary
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect();
    assert!(codes.contains(&"fake_slicer"), "{codes:?}");
    assert!(!codes.contains(&"print_settings_proven"), "{codes:?}");

    let job = core
        .print_propose(&case.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap();
    for line in [
        "Filament 1: TPU on the main nozzle (id 1), 0.4 mm nozzle.",
        "Build plate: Textured PEI Plate, as chosen for this job; the file was sliced for it.",
    ] {
        assert!(
            review.review_text.contains(line),
            "`{line}` is missing in:\n{}",
            review.review_text
        );
    }
    assert_eq!(review.pieces, ["case"]);
    // The sample phone's own questions are guesses with no size behind them: they reach the
    // review (whose lines the confirmation and the CLI show) and the print verdict's rows,
    // side by side with the guessed sizes the contract rests on (the lines take turns between
    // the two, `hotend_core::guesses::shown`): when both kinds exist, each has a line and a
    // row of its own, the first of each among them.
    use hotend_core::guesses::{GUESS_LINES, lines};
    use hotend_core::modeling::verdict_text::RowKind;
    // Hotend generates the lens question from the standoff rule, independently
    // of the sample device's own feature questions. Both must survive review.
    let mut lens_questions = 0;
    let mut device_questions = 0;
    for guess in &review.guesses {
        let Some(requirement) = guess.requirement.as_deref() else {
            continue;
        };
        if !requirement.starts_with("sample_phone_") {
            continue;
        }
        assert!(guess.value.is_none(), "{guess:?}");
        if requirement == "sample_phone_lens_guard" {
            lens_questions += 1;
            assert!(
                guess.label.contains("protect the rear camera lens")
                    && guess.label.contains("glass to the table")
                    && guess.label.contains("raised guard"),
                "{guess:?}"
            );
        } else {
            device_questions += 1;
            assert!(
                guess.label.starts_with("Sample phone (invented): "),
                "{guess:?}"
            );
        }
    }
    assert_eq!(lens_questions, 1, "{:?}", review.guesses);
    assert!(device_questions > 0, "{:?}", review.guesses);
    let shown = lines(&review.guesses);
    let detail = core.version_get(&case.project, job.version).await.unwrap();
    let questions: Vec<&str> = detail
        .verdict_rows
        .iter()
        .filter(|row| row.kind == RowKind::Question)
        .map(|row| row.text.as_str())
        .collect();
    // The first question with no size behind it: a line and a row of its own.
    let asked = review.guesses.iter().find(|g| g.value.is_none()).unwrap();
    assert!(
        shown.contains(&format!("Optional check: {}", asked.label)),
        "{shown:#?}"
    );
    assert!(questions.contains(&asked.label.as_str()), "{questions:#?}");
    // The first guessed size the contract rests on, when there is one (this model has both
    // kinds): a line and a row too.
    let sized = review
        .guesses
        .iter()
        .find(|g| g.value.is_some() && g.requirement.is_some());
    assert!(sized.is_some(), "{:?}", review.guesses);
    if let Some(sized) = sized {
        let words = sized.words().unwrap();
        assert!(
            shown
                .iter()
                .any(|line| line.starts_with(&format!("Guess: {words}, "))),
            "{shown:#?}"
        );
        assert!(
            questions
                .iter()
                .any(|row| row.starts_with(&format!("{words} is Hotend's guess."))),
            "{questions:#?}"
        );
    }
    // The rest is counted in the last line and the last row, never dropped silently.
    if review.guesses.len() > GUESS_LINES {
        let more = review.guesses.len() - GUESS_LINES;
        assert_eq!(shown.last().unwrap(), &format!("Guess: and {more} more"));
    }
    let resting = review
        .guesses
        .iter()
        .filter(|g| g.requirement.is_some())
        .count();
    if resting > GUESS_LINES {
        let counted = format!("And {} more guesses.", resting - GUESS_LINES);
        assert!(questions.contains(&counted.as_str()), "{questions:#?}");
    }
    // A hand-off leaves the spool to the person: the review claims none, the list says which.
    assert!(review.spools.is_empty(), "{:?}", review.spools);
    assert!(
        !review
            .warnings
            .iter()
            .any(|warning| warning.code == "built_for_other"),
        "{:?}",
        review.warnings
    );
    core.print_cancel(&job.id).await.unwrap();
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// A report of the linked X2D for the TPU tests, with the time of its arrival left to the
/// caller: grey TPU at `tpu`, every other position named empty.
fn tpu_report(tpu: &str, received_at_ms: i64) -> hotend_core::LanPrinterStatus {
    let spools = ["1", "2", "3", "4", "external_main", "external_auxiliary"]
        .into_iter()
        .map(|slot| {
            let loaded = slot == tpu;
            hotend_core::printing::ReportedSpool {
                slot: slot.to_owned(),
                material: loaded.then(|| "Generic TPU".to_owned()),
                family: loaded.then(|| "TPU".to_owned()),
                colour: loaded.then(|| "#808080".to_owned()),
                confirmed: !slot.starts_with("external"),
            }
        })
        .collect();
    hotend_core::LanPrinterStatus {
        state: hotend_core::PrinterState {
            phase: "idle".into(),
            headline: String::new(),
            progress_percent: None,
            remaining_minutes: None,
            layer: None,
            total_layers: None,
            job_name: None,
            bed_c: None,
            problems: Vec::new(),
            ams: Vec::new(),
        },
        nozzles: Vec::new(),
        bed: hotend_core::TemperatureReading::default(),
        chamber: hotend_core::TemperatureReading::default(),
        reports: 2,
        job_id: None,
        matched_name: None,
        matched_by: None,
        connected: true,
        ended: None,
        outside_holders: Vec::new(),
        received_at_ms: Some(received_at_ms),
        spools,
        left_out: Vec::new(),
        printer_id: "bambu-x2d".into(),
        spools_whole: true,
    }
}

/// FEED-2 through the core with the stand-in slicer, in a practice run: the phone case in TPU
/// is sliced with a report of the linked printer read 100 s before. The plate's plan shown
/// again with a newer report of the same spools, in a later minute, is another plan (the time
/// is in its words), and still a job of the slice is reviewed and confirmed: the slice is
/// checked with its own reading's time, not the plate's plan record, which showing the plan
/// wrote again. A real change is still `plan_changed`: the TPU spool moved from the holder to
/// an AMS slot (and a new slice is another plan), or a stored position chosen while the
/// printer reports there what it reports now, which wins over the report.
#[tokio::test]
async fn a_tpu_slice_read_from_the_printer_is_confirmed_after_a_newer_report_and_a_real_change_is_not()
 {
    let test = "a_tpu_slice_read_from_the_printer_is_confirmed_after_a_newer_report_and_a_real_change_is_not";
    let Some((_tmp, core)) = tpu_core(test, Programs::StandIn, |_| {}).await else {
        return;
    };
    // The stand-in printer: where the TPU sits and how old the report is when it is read.
    let report: Arc<std::sync::Mutex<Option<(&'static str, i64)>>> =
        Arc::new(std::sync::Mutex::new(Some(("external_main", 100_000))));
    let now_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    };
    let read = Arc::clone(&report);
    core.set_printer_status_source(Arc::new(move || {
        let (tpu, age) = (*read.lock().unwrap())?;
        Some(tpu_report(tpu, now_ms() - age))
    }));
    let set = |value: Option<(&'static str, i64)>| *report.lock().unwrap() = value;

    let case = phone_case(&core).await;
    let project = case.project.as_str();
    let sliced_with = case.slice.record.job["plan_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let reading = &case.slice.record.job["reading"];
    assert!(reading["at"].is_string(), "{}", case.slice.record.job);
    assert!(reading.to_string().contains("external_main"), "{reading}");
    let plan_json = serde_json::to_string(&case.plan).unwrap();
    assert!(
        plan_json.contains("what the printer reported"),
        "{plan_json}"
    );

    // The TPU spool moves to AMS slot 3 while a job's review is on the screen: refused.
    let job = core
        .print_propose(project, None, "moved", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    set(Some(("3", 1_000)));
    let refused = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");
    let moved = core.print_plan_get(project, None, None).await.unwrap();
    assert_ne!(moved.sha256, sliced_with);
    assert!(
        serde_json::to_string(&moved)
            .unwrap()
            .contains("no TPU spool on the outside holder"),
        "{moved:?}"
    );

    // A stored position chosen while the printer reports there what it reports now wins:
    // the plan reads no report, and a job of the slice is refused.
    set(Some(("external_main", 100_000)));
    let job = core
        .print_propose(project, None, "chosen", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    let mut settings = core.settings_get().await.unwrap();
    settings.spool.slot = "3".to_owned();
    core.settings_set(settings.clone()).await.unwrap();
    assert!(
        core.settings_get()
            .await
            .unwrap()
            .spool
            .seen_when_chosen
            .is_some()
    );
    let refused = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap_err();
    assert_eq!(code_of(&refused), "plan_changed", "{refused}");
    // Back to the holder with no report to read: the report counts again.
    set(None);
    settings.spool.slot = "external_main".to_owned();
    core.settings_set(settings).await.unwrap();
    assert!(
        core.settings_get()
            .await
            .unwrap()
            .spool
            .seen_when_chosen
            .is_none()
    );
    set(Some(("external_main", 100_000)));

    // The same spools in a newer report, in a later minute: the plate's plan shown again is
    // another plan, and a job of the slice is still reviewed and confirmed.
    let job = core
        .print_propose(project, None, "newer report", None)
        .await
        .unwrap();
    set(Some(("external_main", 1_000)));
    let shown = core.print_plan_get(project, None, None).await.unwrap();
    assert_ne!(
        shown.sha256, sliced_with,
        "the time of the report is in the plan"
    );
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert!(
        review
            .review_text
            .contains("Filament 1: TPU on the main nozzle (id 1), 0.4 mm nozzle."),
        "{}",
        review.review_text
    );
    let started = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap();
    assert_eq!(started.status, "starting");
    core.print_cancel(&job.id).await.unwrap();
}

/// FEED-2: a slice made without a reading (its record's `reading` is `null`: made while no
/// report could be read; an absent key, from a build before readings, reads the same, see
/// `slice_reading`) is checked without one when the linked printer then reports exactly one
/// matching spool, at the stored position and at another one. Its print summary is still
/// shown, a job of it is reviewed and confirmed, and the result keeps the sticking settings.
#[tokio::test]
async fn a_slice_made_without_a_reading_stays_the_plan_when_the_printer_reports_later() {
    let test = "a_slice_made_without_a_reading_stays_the_plan_when_the_printer_reports_later";
    let Some((_tmp, core)) = tpu_core(test, Programs::StandIn, |_| {}).await else {
        return;
    };
    let report: Arc<std::sync::Mutex<Option<&'static str>>> = Arc::new(std::sync::Mutex::new(None));
    let read = Arc::clone(&report);
    core.set_printer_status_source(Arc::new(move || {
        let tpu = (*read.lock().unwrap())?;
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        Some(tpu_report(tpu, now - 1_000))
    }));
    let case = phone_case(&core).await;
    let project = case.project.as_str();
    assert!(
        case.slice.record.job["reading"].is_null(),
        "{}",
        case.slice.record.job
    );
    for tpu in ["external_main", "3"] {
        *report.lock().unwrap() = Some(tpu);
        // A plan made now reads the report: another plan than the slice's.
        let now = core.print_plan_get(project, None, None).await.unwrap();
        assert_ne!(
            now.sha256.as_str(),
            case.slice.record.job["plan_sha256"].as_str().unwrap(),
            "{tpu}"
        );
        let detail = core.version_get(project, 1).await.unwrap();
        assert_eq!(
            serde_json::to_value(detail.print_rows.unwrap().kind).unwrap(),
            "summary",
            "{tpu}"
        );
        let out = tempfile::tempdir().unwrap();
        let job = core.print_propose(project, None, tpu, None).await.unwrap();
        let review = core
            .print_review(
                &job.id,
                DeliveryChoice::ExportToFolder {
                    folder: out.path().to_path_buf(),
                },
            )
            .await
            .unwrap();
        let exported = core
            .print_confirm(authority(), &job.id, &dialog(&review))
            .await
            .unwrap();
        assert_eq!(exported.status, "exported", "{tpu}");
        let decision = core.print_decision(&job.id).await.unwrap().expect("kept");
        assert!(decision.sticking.is_some(), "{tpu}: {decision:?}");
    }
}

/// A plate whose rules switch supports on (the phone dock: two free overhangs) reaches the
/// program with supports on in its settings, now that supports on was measured (30 November
/// 2026); until then it was refused before the program ran. Through the core with installed
/// programs: a made-up profile tree (`HOTEND_BAMBU_PROFILES`) whose process holds supports
/// off, and a program chosen as Bambu Studio in the settings that records that it ran and
/// slices nothing. (The wording of a refused support value is tested in `src/keymap.rs`.)
#[tokio::test]
async fn a_plate_that_needs_supports_reaches_the_program_with_supports_on() {
    let test = "a_plate_that_needs_supports_reaches_the_program_with_supports_on";
    if !sandbox_ready(test) {
        return;
    }
    let runtime = hotend_core::PythonRuntime::discover()
        .await
        .unwrap_or_else(|error| panic!("{test} cannot run: no Python environment ({error})"));
    // A program that says it is Bambu Studio and records it if it is ever run to slice.
    let program = Script::new(
        hotend_slicer::SlicerKind::BambuStudio,
        r#"case "$1" in --help) echo BambuStudio-02.09.01.70 ;; *) echo ran > ran.txt; exit 1 ;; esac"#,
    );
    let tree = SystemTree::new();
    // The keys of the plan, with made-up stock values; supports off, as installed.
    tree.put(
        "process",
        "0.20mm Standard @BBL X2D",
        r#"{"type": "process", "name": "0.20mm Standard @BBL X2D", "from": "system",
            "instantiation": "true", "inherits": "fdm_process_common",
            "layer_height": "0.2", "initial_layer_print_height": "0.2",
            "brim_width": "5", "brim_object_gap": "0.1", "brim_type": "auto_brim",
            "skirt_loops": "0", "initial_layer_speed": ["50", "50", "50", "50", "50", "50"],
            "initial_layer_infill_speed": ["105", "105", "105", "105", "105", "105"],
            "enable_support": "0", "support_type": "tree(auto)",
            "support_threshold_angle": "30", "support_on_build_plate_only": "0",
            "sparse_infill_density": "15%", "sparse_infill_pattern": "grid", "seam_position": "aligned",
            "enable_prime_tower": "1", "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
    );
    tree.put(
        "filament",
        "Generic PLA @BBL X2D 0.4 nozzle",
        r#"{"type": "filament", "name": "Generic PLA @BBL X2D 0.4 nozzle", "from": "system",
            "instantiation": "true", "inherits": "fdm_filament_common",
            "filament_type": ["PLA"], "filament_density": ["1.24"],
            "textured_plate_temp": ["55"], "textured_plate_temp_initial_layer": ["55"],
            "close_fan_the_first_x_layers": ["1"], "first_x_layer_fan_speed": ["40"],
            "additional_cooling_fan_speed": ["70"],
            "compatible_printers": ["Bambu Lab X2D 0.4 nozzle"]}"#,
    );
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    // SAFETY (of the test process): only this test installs programs from the environment,
    // and it reads the variable once, here.
    unsafe { std::env::set_var(hotend_slicer::SYSTEM_PROFILES_ENV, &tree.root) };
    hotend_slicer::install(&core, Programs::Installed).unwrap();
    unsafe { std::env::remove_var(hotend_slicer::SYSTEM_PROFILES_ENV) };
    let mut settings = Settings {
        plate_type: Some(PLATE.to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), program.installation.path.clone());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("Phone dock").await.unwrap();
    let dock = include_str!("../../../python/tests/models/phone_dock.py");
    let built = core
        .model_build(&project.id, None, dock, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let error = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap_err();
    // The program ran and sliced nothing; the profiles it was given hold supports on.
    assert!(
        !format!("{error:?}").contains("setting_unmeasured"),
        "{error:?}"
    );
    let processes: Vec<std::path::PathBuf> = walk(&tmp.path().join("data"))
        .into_iter()
        .filter(|path| path.ends_with("profiles/process.json"))
        .collect();
    assert_eq!(processes.len(), 1, "{processes:?}");
    let process: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&processes[0]).unwrap()).unwrap();
    assert_eq!(process["enable_support"], serde_json::json!("1"));
    assert!(
        processes[0]
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("ran.txt")
            .exists(),
        "the program did not run"
    );
}

/// Every file below `dir`.
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// A plate whose plan switches supports on says so where the person decides: the plan's
/// sentence and the review the person confirms name supports, why, and that they add
/// filament and time and are removed after printing. A plate without supports says nothing
/// of them. Through the core with the stand-in slicer; nothing is confirmed.
#[tokio::test]
async fn the_review_says_when_supports_are_on_and_what_they_cost() {
    let test = "the_review_says_when_supports_are_on_and_what_they_cost";
    let Some((_tmp, core)) = opened(test, PrinterOptions::default()).await else {
        return;
    };
    core.settings_set(Settings {
        plate_type: Some(PLATE.to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    })
    .await
    .unwrap();
    let said = [
        "Supports are on because",
        "add filament and print time",
        "must be removed after printing",
    ];
    for (model, supported) in [
        (
            include_str!("../../../python/tests/models/phone_dock.py"),
            true,
        ),
        (MODEL, false),
    ] {
        let project = core.project_create("Supports").await.unwrap();
        let built = core
            .model_build(&project.id, None, model, Default::default(), "")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let plan = core.print_plan_get(&project.id, None, None).await.unwrap();
        let decision = plan
            .decisions
            .iter()
            .find(|decision| decision.field == "supports.enabled")
            .unwrap();
        assert_eq!(decision.value == serde_json::json!(true), supported);
        core.slice_run(&project.id, None, "demo-0.20mm", None, None)
            .await
            .unwrap();
        let job = core
            .print_propose(&project.id, None, "", None)
            .await
            .unwrap();
        let review = core
            .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
            .await
            .unwrap();
        let warning = review
            .warnings
            .iter()
            .find(|warning| warning.code == "supports_on");
        if supported {
            let warning = warning.unwrap_or_else(|| panic!("{:?}", review.warnings));
            for words in said {
                assert!(decision.sentence.contains(words), "{}", decision.sentence);
                assert!(warning.message.contains(words), "{}", warning.message);
            }
        } else {
            assert!(warning.is_none(), "{:?}", review.warnings);
        }
        core.print_cancel(&job.id).await.unwrap();
    }
}

/// The 225 mm supported beam, laid out alone with its brim's room
/// only, is sliced with the stand-in through the core. The slice does not lay the version
/// out again (the plan's room is the brim's, which the plate kept), the plate keeps the
/// smaller clearance, the plan is the one the layout gave (same hash, its own note), and a
/// proposal is made whose review carries `supports_on`. Nothing is confirmed.
#[tokio::test]
async fn the_long_supported_beam_laid_out_alone_slices_and_reviews_without_a_new_layout() {
    let test = "the_long_supported_beam_laid_out_alone_slices_and_reviews_without_a_new_layout";
    let Some((_tmp, core)) = opened(test, PrinterOptions::default()).await else {
        return;
    };
    core.settings_set(Settings {
        plate_type: Some(PLATE.to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("Long beam").await.unwrap();
    let params = std::collections::BTreeMap::from([("length".to_owned(), 225.0)]);
    let beam = include_str!("../../../python/tests/models/support_beam.py");
    let built = core
        .model_build(&project.id, None, beam, params, "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let prepared = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    let asked = prepared.clearance_mm.unwrap();
    let kept = prepared.plates[0].layout.as_ref().unwrap().clearance;
    assert_eq!(prepared.plates.len(), 1);
    assert_eq!(kept, asked - 14.0);
    let plan = core
        .print_plan_get(&project.id, None, Some(1))
        .await
        .unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    assert!(
        plan.notes
            .iter()
            .any(|note| note.code == "supports_room_short"),
        "{:?}",
        plan.notes
    );
    core.slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    // Not laid out again: the stored preparation is the same one, with the same room.
    let after = core.preparation_get(&project.id, 1).await.unwrap().unwrap();
    assert_eq!(after.created_at_ms, prepared.created_at_ms);
    assert_eq!(after.dir, prepared.dir);
    assert_eq!(after.clearance_mm, Some(asked));
    assert_eq!(after.plates[0].layout.as_ref().unwrap().clearance, kept);
    // The plan is the one the layout gave.
    let replanned = core
        .print_plan_get(&project.id, None, Some(1))
        .await
        .unwrap();
    assert_eq!(replanned.sha256, plan.sha256);
    let job = core
        .print_propose(&project.id, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(
        review.warnings.first().map(|warning| warning.code.as_str()),
        Some("supports_on"),
        "{:?}",
        review.warnings
    );
    // The beam's sizes are all choices: no guess to name.
    assert!(review.guesses.is_empty(), "{:?}", review.guesses);
    core.print_cancel(&job.id).await.unwrap();
}

#[tokio::test]
async fn a_test_piece_goes_through_the_same_review_and_confirmation_as_the_whole_part() {
    let test = "a_test_piece_goes_through_the_same_review_and_confirmation_as_the_whole_part";
    let Some((_tmp, core)) = opened(test, fast()).await else {
        return;
    };
    core.settings_set(Settings {
        plate_type: Some(PLATE.to_owned()),
        previews: hotend_core::PreviewsMode::HotendMade,
        ..Settings::default()
    })
    .await
    .unwrap();
    let project = core.project_create("Region case").await.unwrap();
    let code = REGION_CASE.replace(
        "# TEST_PIECES",
        r#"TEST_PIECES = {"camera": {"part": "case", "box": {"center": [0, 0, 1],
    "size": [70, 30, 4]}, "tests": ["cam_w"], "label": "Camera opening"}}"#,
    );
    let built = core
        .model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let whole = core
        .slice_run(&project.id, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let offer = whole.test_piece_offer.expect("offered");
    let piece = core
        .slice_run(
            &project.id,
            None,
            "demo-0.20mm",
            None,
            Some(&offer.piece.name),
        )
        .await
        .unwrap();
    assert!(piece.preparation.dir.join("plates/1/plate.3mf").is_file());

    // The piece's job: the same check of the file, the same guesses, and the piece named.
    let job = core
        .print_propose(&project.id, None, "", Some("camera"))
        .await
        .unwrap();
    assert_eq!(job.slice_sha256, piece.summary.sha256);
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(review.pieces, ["case_camera"]);
    let facts = review.test_piece.clone().expect("a test piece");
    assert_eq!(
        (
            facts.piece.name.as_str(),
            facts.piece.label.as_str(),
            facts.piece.part.as_str()
        ),
        ("camera", "Camera opening", "case")
    );
    assert!(facts.share_of_full_time.is_some());
    assert!(
        review
            .guesses
            .iter()
            .any(|guess| guess.label == "Camera width")
    );
    let mut events = core.events();
    let started = core
        .print_confirm(authority(), &job.id, &dialog(&review))
        .await
        .unwrap();
    assert_eq!(started.status, "starting");
    // Delivered as any job is: one start sent to the simulated printer, after the yes.
    follow(&mut events, &job.id).await;
    let wire = core.simulated_printer_wire_log();
    assert_eq!(
        wire.iter()
            .filter(|line| line.contains("project_file"))
            .count(),
        1,
        "{wire:?}"
    );

    // The whole part's job is reviewed as always, with no test piece.
    let job = core
        .print_propose(&project.id, None, "", None)
        .await
        .unwrap();
    assert_eq!(job.slice_sha256, whole.summary.sha256);
    let review = core
        .print_review(&job.id, DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap();
    assert_eq!(review.test_piece, None);
    assert_eq!(review.pieces, ["case"]);
}
