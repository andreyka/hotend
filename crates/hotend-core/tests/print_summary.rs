//! The print summary of a version through the core's `version_get`, as the window and the
//! command line read it: what the core shows before a slice, while a slice is current, and
//! once the layout, the settings or the data have moved on; a stored slice record read back
//! within bounds; the keys of a two-plate version. A slicer double stands in for the slicer.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use hotend_core::gateway::{
    FilamentUse, SliceBackend, SliceError, SliceRequest, SliceSummary, SliceWarning, SlicerInfo,
};
use hotend_core::modeling::summary_text::{
    PrintRows, PrintRowsKind, no_slice_row, slice_other_settings_row,
};
use hotend_core::modeling::verdict_text::other_settings_rows;
use hotend_core::modeling::{RowKind, VerdictRow};
use hotend_core::{Core, CoreConfig};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A slicer double: writes a file and states fixed figures, with the proof's or the
/// stand-in's warning.
struct Figures {
    warning: &'static str,
}

impl SliceBackend for Figures {
    fn slice(&self, request: SliceRequest) -> BoxFuture<'_, Result<SliceSummary, SliceError>> {
        Box::pin(async move {
            let bytes = format!("; plate {} of v{}\n", request.plate, request.version);
            std::fs::write(request.output_dir.join("plate.gcode.3mf"), &bytes).unwrap();
            let sha256: String = Sha256::digest(bytes.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            Ok(SliceSummary {
                status: "ok".into(),
                output: "plate.gcode.3mf".into(),
                sha256,
                time_s: 5522.0,
                filament: vec![
                    FilamentUse {
                        slot: 1,
                        grams: 10.31,
                        metres: 3.42155,
                        nozzle_id: 1,
                    },
                    FilamentUse {
                        slot: 2,
                        grams: 0.5,
                        metres: 0.17,
                        nozzle_id: 1,
                    },
                ],
                layers: 64,
                bed: request
                    .plate_type
                    .as_ref()
                    .map(|id| hotend_core::gateway::SliceBed {
                        id: id.clone(),
                        plate_type: "Plate".into(),
                        temperature_c: Some(60.0),
                    }),
                warnings: vec![SliceWarning {
                    code: self.warning.into(),
                    message: "stated".into(),
                }],
                slicer: SlicerInfo {
                    name: "double".into(),
                    version: "1".into(),
                },
                toolpath: None,
                proof_ms: None,
            })
        })
    }
}

/// A core with the dry run's data revision configured (`keymap` r1), as the product's entry
/// points configure it, and a slicer double installed.
async fn opened(test: &str, warning: &'static str) -> Option<(common::TestCore, Arc<Figures>)> {
    let config = CoreConfig {
        verdict: hotend_core::modeling::VerdictOptions {
            data_revisions: BTreeMap::from([("keymap".to_owned(), "r1".to_owned())]),
            ..Default::default()
        },
        ..CoreConfig::default()
    };
    let t = common::open_core(test, config).await?;
    let slicer = Arc::new(Figures { warning });
    t.core
        .set_slice_backend(Arc::clone(&slicer) as Arc<dyn SliceBackend>);
    let mut settings = t.core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    settings.material.id = "pla-generic".into();
    settings.material.family = "PLA".into();
    settings.spool.slot = "1".into();
    t.core.settings_set(settings).await.unwrap();
    Some((t, slicer))
}

async fn built(core: &Core, model: &str, params: BTreeMap<String, f64>) -> (String, u32) {
    let project = core.project_create("summary").await.unwrap();
    let report = core
        .model_build(&project.id, None, &common::model(model), params, "")
        .await
        .unwrap();
    (project.id, report.version.unwrap().number)
}

/// A code or rule id in a row people read.
fn machine_token(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .find(|word| {
            let snake = word.contains('_')
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let rule = word.split_once('-').is_some_and(|(head, tail)| {
                (2..=4).contains(&head.len())
                    && head.chars().all(|c| c.is_ascii_uppercase())
                    && !tail.is_empty()
                    && tail.chars().all(|c| c.is_ascii_digit())
            });
            snake || rule
        })
        .map(str::to_owned)
}

/// What the core shows of a version (`print_rows`): whether it is the summary, and the rows.
async fn shown(core: &Core, project: &str, version: u32) -> (bool, Vec<VerdictRow>) {
    let detail = core.version_get(project, version).await.unwrap();
    let rows = detail.print_rows.expect("rows to show");
    (rows.kind == PrintRowsKind::Summary, rows.rows)
}

/// The rows the core shows of a version, whole: the kind, then the rows.
async fn print_rows(core: &Core, project: &str, version: u32) -> PrintRows {
    core.version_get(project, version)
        .await
        .unwrap()
        .print_rows
        .expect("rows to show")
}

fn verdict_then(verdict: &[VerdictRow], row: Option<VerdictRow>) -> PrintRows {
    let mut rows = verdict.to_vec();
    rows.push(row.unwrap());
    PrintRows {
        kind: PrintRowsKind::Verdict,
        rows,
    }
}

/// Install through the old gateway API after configuring the facade. A stale
/// registration would check the model with one backend and slice with another.
#[tokio::test]
async fn the_model_verdict_and_slice_share_the_replaced_backend() {
    use hotend_core::modeling::SlicerCheck;
    use hotend_core::slicer::{SettingsAnswer, SettingsCheck};

    struct Replacement(Figures);

    impl SliceBackend for Replacement {
        fn check_settings(
            &self,
            _: SettingsCheck,
        ) -> BoxFuture<'_, Result<SettingsAnswer, SliceError>> {
            Box::pin(async { Ok(SettingsAnswer::Checked { refused: vec![] }) })
        }

        fn slice(&self, request: SliceRequest) -> BoxFuture<'_, Result<SliceSummary, SliceError>> {
            self.0.slice(request)
        }
    }

    let test = "the_model_verdict_and_slice_share_the_replaced_backend";
    let Some((t, original)) = opened(test, "original").await else {
        return;
    };
    let core = &t.core;
    let gateway = core.gateway();
    assert!(Arc::ptr_eq(
        &gateway.slice_backend_handle().unwrap(),
        &(original as Arc<dyn SliceBackend>),
    ));
    gateway.set_slice_backend(Arc::new(Replacement(Figures {
        warning: "replacement",
    })));
    let (project, version) = built(core, "plain_block.py", BTreeMap::new()).await;
    let detail = core.version_get(&project, version).await.unwrap();
    assert!(matches!(
        detail.printability.unwrap().slicer_check,
        SlicerCheck::Checked { refused } if refused.is_empty()
    ));
    let sliced = core
        .slice_run(&project, Some(version), "standard", None, None)
        .await
        .unwrap();
    assert_eq!(sliced.summary.warnings[0].code, "replacement");
    let from_core = core
        .slice_get(&project, Some(version))
        .await
        .unwrap()
        .unwrap();
    let from_gateway = gateway.stored_slice(&project, version).unwrap().unwrap();
    assert_eq!(from_core, from_gateway);
    assert_eq!(from_core.summary.sha256, sliced.summary.sha256);
    assert_eq!(
        gateway.print_summary(&project, version).rows,
        sliced.summary_rows
    );
    assert!(core.print_jobs(&project).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_current_slice_gives_the_summary_and_otherwise_the_verdict_and_one_slice_row() {
    let test = "a_current_slice_gives_the_summary_and_otherwise_the_verdict_and_one_slice_row";
    let Some((t, slicer)) = opened(test, "print_settings_proven").await else {
        return;
    };
    let core = &t.core;
    let (project, version) = built(core, "plain_block.py", BTreeMap::new()).await;

    // No slice: the verdict's rows as version_get gives them, then `no_slice` (a fact). The
    // build's own report says the same.
    let detail = core.version_get(&project, version).await.unwrap();
    let verdict = detail.verdict_rows.clone();
    assert_eq!(verdict.first().unwrap().key, "plate");
    assert!(!verdict.iter().any(|row| row.key == "no_slice"));
    assert_eq!(
        print_rows(core, &project, version).await,
        verdict_then(&verdict, no_slice_row())
    );
    assert_eq!(no_slice_row().unwrap().kind, RowKind::Fact);

    // A current slice: the summary, whole and in order, which the slice's outcome carries
    // too (alone and as what is shown).
    let outcome = core
        .slice_run(&project, None, "standard", None, None)
        .await
        .unwrap();
    let shown_now = print_rows(core, &project, version).await;
    assert_eq!(shown_now.kind, PrintRowsKind::Summary);
    assert_eq!(outcome.summary_rows, shown_now.rows);
    assert_eq!(outcome.print_rows.as_ref(), Some(&shown_now));
    let rows = shown_now.rows;
    let keyed: Vec<(&str, RowKind, &str)> = rows
        .iter()
        .map(|row| (row.key.as_str(), row.kind, row.text.as_str()))
        .collect();
    assert_eq!(
        keyed,
        [
            (
                "plate:1:what",
                RowKind::Fact,
                "Plate 1 of 1: on the Textured PEI plate, in Generic PLA."
            ),
            (
                "plate:1:time",
                RowKind::Fact,
                "Print time 1 h 32 min, the slicer's own figure for the sliced file."
            ),
            (
                "plate:1:filament:1",
                RowKind::Fact,
                "Filament from slot 1: 3.42 m, 10.31 g, as the sliced file states."
            ),
            (
                "plate:1:filament:2",
                RowKind::Fact,
                "Filament from slot 2: 0.17 m, 0.5 g, as the sliced file states."
            ),
            ("plate:1:layers", RowKind::Fact, LAYERS),
            ("plate:1:adhesion", RowKind::Fact, ADHESION),
            (
                "plate:1:proof",
                RowKind::Fact,
                "The proof passed: the sliced file states every print setting Hotend asked \
                 for, the first layer and the brim included."
            ),
        ]
    );
    for row in &rows {
        assert_eq!(machine_token(&row.text), None, "{row:?}");
    }

    // The slice made for other settings while the verdict is current (its record says
    // another keymap): the verdict's rows, then `slice_other_settings` (a question, no
    // number).
    restore(&t, &project, version, |value| {
        value["job"]["made_for"]["revisions"]["keymap"] = json!("other");
    });
    assert_eq!(
        print_rows(core, &project, version).await,
        verdict_then(&verdict, slice_other_settings_row())
    );
    let row = slice_other_settings_row().unwrap();
    assert_eq!(row.kind, RowKind::Question);
    assert!(!row.text.chars().any(|c| c.is_ascii_digit()), "{row:?}");
    restore(&t, &project, version, |value| {
        value["job"]["made_for"]["revisions"]["keymap"] = json!("r1");
    });
    assert_eq!(print_rows(core, &project, version).await.rows, rows);

    // The settings move on, one at a time: the verdict and the slice were both made for
    // other settings, two rows that each say what to do; going back gives the summary.
    let both = PrintRows {
        kind: PrintRowsKind::Verdict,
        rows: vec![
            other_settings_rows().unwrap().remove(0),
            slice_other_settings_row().unwrap(),
        ],
    };
    let made = core.settings_get().await.unwrap();
    let mut printer = made.clone();
    printer.printer_id = "prusa-mk4s".into();
    let mut material = made.clone();
    material.material.id = "petg-basic".into();
    material.material.family = "PETG".into();
    let mut plate = made.clone();
    plate.plate_type = Some("cool".into());
    let mut spool = made.clone();
    spool.spool.slot = "2".into();
    for (change, settings) in [
        ("printer", printer),
        ("material", material),
        ("plate", plate),
        ("spool", spool),
    ] {
        core.settings_set(settings).await.unwrap();
        assert_eq!(print_rows(core, &project, version).await, both, "{change}");
        core.settings_set(made.clone()).await.unwrap();
        assert_eq!(
            print_rows(core, &project, version).await.rows,
            rows,
            "{change}, then back"
        );
    }
    // Replacing the slice backend (the stand-in's double in place of the proving one)
    // changes nothing of what the version was made for: the summary stays.
    core.set_slice_backend(Arc::new(Figures {
        warning: "fake_slicer",
    }));
    assert_eq!(print_rows(core, &project, version).await.rows, rows);
    core.set_slice_backend(slicer);

    // Laid out again: the slice is of another layout, so none is current.
    core.prepare_run(&project, None, Default::default())
        .await
        .unwrap();
    assert_eq!(
        print_rows(core, &project, version).await,
        verdict_then(&verdict, no_slice_row())
    );
}

/// The layers and adhesion rows of the plain block in Generic PLA on Textured PEI, as planned.
const LAYERS: &str = "64 layers in the sliced file. As planned, the first layer is 0.2 mm high and the others 0.2 mm.";
const ADHESION: &str = "As planned: supports off, no brim, adhesion level 0.";

/// A new build's report: the verdict's rows alone, and what is shown: those rows, then
/// `no_slice`.
#[tokio::test]
async fn a_build_reports_its_verdict_alone_and_shows_it_not_sliced() {
    let test = "a_build_reports_its_verdict_alone_and_shows_it_not_sliced";
    let Some((t, _slicer)) = opened(test, "print_settings_proven").await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("summary").await.unwrap();
    let report = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let verdict =
        hotend_core::modeling::verdict_text::rows(report.printability.as_ref().unwrap()).unwrap();
    assert_eq!(report.verdict_rows, verdict);
    assert_eq!(
        report.print_rows,
        Some(verdict_then(&verdict, no_slice_row()))
    );
}

#[tokio::test]
async fn a_stand_in_slice_says_its_figures_are_rough_and_nothing_was_checked() {
    let test = "a_stand_in_slice_says_its_figures_are_rough_and_nothing_was_checked";
    let Some((t, _slicer)) = opened(test, "fake_slicer").await else {
        return;
    };
    let core = &t.core;
    let (project, version) = built(core, "plain_block.py", BTreeMap::new()).await;
    core.slice_run(&project, None, "standard", None, None)
        .await
        .unwrap();
    let (summary, rows) = shown(core, &project, version).await;
    assert!(summary);
    let time = rows.iter().find(|row| row.key == "plate:1:time").unwrap();
    assert_eq!(time.kind, RowKind::Question);
    assert!(time.text.contains("stand-in"), "{time:?}");
    let proof = rows.last().unwrap();
    assert_eq!(
        (proof.key.as_str(), proof.kind),
        ("plate:1:proof", RowKind::Question)
    );
    assert!(proof.text.contains("not printable"), "{proof:?}");
}

/// The newest slice record of the version, changed by `edit` and stored again as the newest.
fn restore(t: &common::TestCore, project: &str, version: u32, edit: impl FnOnce(&mut Value)) {
    let store = hotend_core::store::Store::open(&t.tmp.path().join("hotend.db")).unwrap();
    let mut record = store.latest_slice(project, version).unwrap().unwrap();
    let mut whole = json!({"summary": record.summary, "job": record.job});
    edit(&mut whole);
    record.summary = whole["summary"].take();
    record.job = whole["job"].take();
    record.created_at_ms += 1;
    store.put_slice(&record).unwrap();
}

#[tokio::test]
async fn a_slice_record_outside_its_bounds_is_no_slice_and_one_without_made_for_is_other() {
    let test = "a_slice_record_outside_its_bounds_is_no_slice_and_one_without_made_for_is_other";
    let Some((t, _slicer)) = opened(test, "print_settings_proven").await else {
        return;
    };
    let core = &t.core;
    let (project, version) = built(core, "plain_block.py", BTreeMap::new()).await;
    core.slice_run(&project, None, "standard", None, None)
        .await
        .unwrap();
    let store = hotend_core::store::Store::open(&t.tmp.path().join("hotend.db")).unwrap();
    let good = store.latest_slice(&project, version).unwrap().unwrap();
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        (
            "a time over thirty days",
            Box::new(|v| v["summary"]["time_s"] = json!(3.0e6)),
        ),
        ("no time", Box::new(|v| v["summary"]["time_s"] = json!(0.0))),
        ("no layers", Box::new(|v| v["summary"]["layers"] = json!(0))),
        (
            "too many layers",
            Box::new(|v| v["summary"]["layers"] = json!(200_000)),
        ),
        (
            "grams below nothing",
            Box::new(|v| v["summary"]["filament"][0]["grams"] = json!(-1.0)),
        ),
        (
            "metres beyond any spool",
            Box::new(|v| v["summary"]["filament"][0]["metres"] = json!(1.0e9)),
        ),
        (
            "a slot twice",
            Box::new(|v| v["summary"]["filament"][1]["slot"] = json!(1)),
        ),
        (
            "a slot out of range",
            Box::new(|v| v["summary"]["filament"][1]["slot"] = json!(17)),
        ),
        (
            "no filament",
            Box::new(|v| v["summary"]["filament"] = json!([])),
        ),
        (
            "an unknown plate type",
            Box::new(|v| v["job"]["plate_type"] = json!("glass")),
        ),
        (
            "a plate of no layout",
            Box::new(|v| v["job"]["plate"] = json!(3)),
        ),
        (
            "a material id of another form",
            Box::new(|v| v["job"]["material"]["id"] = json!("PLA Basic!")),
        ),
        (
            "a family of another form",
            Box::new(|v| v["job"]["material"]["family"] = json!("<b>")),
        ),
        (
            "made_for not as written",
            Box::new(|v| v["job"]["made_for"] = json!({"printer_id": 5})),
        ),
    ];
    for (case, edit) in &cases {
        restore(&t, &project, version, |value| edit(value));
        let (summary, rows) = shown(core, &project, version).await;
        assert!(!summary, "{case}");
        assert_eq!(rows.last().unwrap().key, "no_slice", "{case}");
        // The good record back, as the newest.
        let mut back = good.clone();
        back.created_at_ms = store
            .latest_slice(&project, version)
            .unwrap()
            .unwrap()
            .created_at_ms
            + 1;
        store.put_slice(&back).unwrap();
        assert!(shown(core, &project, version).await.0, "{case}: back");
    }
    // A record made before slices said what they were made for.
    restore(&t, &project, version, |value| {
        value["job"].as_object_mut().unwrap().remove("made_for");
    });
    let (summary, rows) = shown(core, &project, version).await;
    assert!(!summary);
    assert_eq!(rows.last().unwrap().key, "slice_other_settings");
}

#[tokio::test]
async fn the_keys_of_a_two_plate_version_differ_and_an_unsliced_plate_is_said() {
    let test = "the_keys_of_a_two_plate_version_differ_and_an_unsliced_plate_is_said";
    let Some((t, _slicer)) = opened(test, "print_settings_proven").await else {
        return;
    };
    let core = &t.core;
    let (project, version) = built(
        core,
        "support_beam.py",
        BTreeMap::from([("length".to_owned(), 225.0)]),
    )
    .await;
    let mut options = hotend_core::PrepareOptions::default();
    options.copies.insert("beam".into(), 2);
    let prepared = core.prepare_run(&project, None, options).await.unwrap();
    assert_eq!(prepared.plates.len(), 2);

    core.slice_run(&project, None, "standard", Some(1), None)
        .await
        .unwrap();
    let (summary, rows) = shown(core, &project, version).await;
    assert!(summary);
    let last = rows.last().unwrap();
    assert_eq!(last.key, "plate:2:not_sliced");
    assert_eq!(
        last.text,
        "Plate 2 of 2 has no slice for the current layout and settings."
    );

    core.slice_run(&project, None, "standard", Some(2), None)
        .await
        .unwrap();
    let (_, rows) = shown(core, &project, version).await;
    let mut keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
    let all = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), all, "{rows:?}");
    assert!(rows.iter().any(|row| row.key == "plate:1:what"));
    assert!(rows.iter().any(|row| row.key == "plate:2:what"));
    assert_eq!(
        rows[0].text,
        "Plate 1 of 2: on the Textured PEI plate, in Generic PLA."
    );
}

/// The cable box rests on three guessed sizes that requirements name: the print verdict and,
/// once sliced, the print summary carry one `question` row each, first, with what to
/// measure; neither opens with a plain fact while they are open, and nothing else changes.
#[tokio::test]
async fn the_guesses_a_requirement_rests_on_are_question_rows_of_the_verdict_and_the_summary() {
    let test =
        "the_guesses_a_requirement_rests_on_are_question_rows_of_the_verdict_and_the_summary";
    let Some((t, _slicer)) = opened(test, "print_settings_proven").await else {
        return;
    };
    let core = &t.core;
    let (project, version) = built(core, "cable_box.py", BTreeMap::new()).await;
    let asked = [
        "Inside width 120 mm is Hotend's guess. Measure the real thing it stands for.",
        "Inside depth 60 mm is Hotend's guess. Measure the real thing it stands for.",
        "Cable slot 12 mm is Hotend's guess. Measure the real thing it stands for.",
    ];
    let head = |rows: &[VerdictRow]| -> Vec<(RowKind, String)> {
        rows.iter()
            .take(asked.len() + 1)
            .map(|row| (row.kind, row.text.clone()))
            .collect()
    };
    let detail = core.version_get(&project, version).await.unwrap();
    let verdict = detail.verdict_rows.clone();
    let opened_with = head(&verdict);
    for (index, text) in asked.iter().enumerate() {
        assert_eq!(opened_with[index], (RowKind::Question, (*text).to_owned()));
    }
    // After them, the verdict's own rows as before.
    let plain =
        hotend_core::modeling::verdict_text::rows(detail.printability.as_ref().unwrap()).unwrap();
    assert_eq!(verdict[asked.len()..], plain[..]);
    assert_eq!(
        print_rows(core, &project, version).await,
        verdict_then(&verdict, no_slice_row())
    );
    // Sliced: the summary opens with the same rows, then the plate's own.
    core.slice_run(&project, None, "standard", None, None)
        .await
        .unwrap();
    let summary = print_rows(core, &project, version).await;
    assert_eq!(summary.kind, PrintRowsKind::Summary);
    assert_eq!(
        head(&summary.rows)[..asked.len()],
        opened_with[..asked.len()]
    );
    assert_eq!(summary.rows[asked.len()].key, "plate:1:what");
    for row in summary.rows.iter().chain(&verdict) {
        assert_eq!(machine_token(&row.text), None, "{row:?}");
        for word in ["will fit", " fine", " ok ", " safe"] {
            assert!(!row.text.to_lowercase().contains(word), "{row:?}");
        }
    }
}
