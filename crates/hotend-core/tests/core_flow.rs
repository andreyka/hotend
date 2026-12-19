//! The whole loop through the facade: a scripted agent drives the gateway, the gateway
//! builds real models through the sandboxed engine, and the UI commands read the results.
//!
//! These tests need `python/.venv`; without it each prints why it is skipped. No test makes
//! a model request: the scripted agent only calls tools.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use futures_util::future::BoxFuture;
use hotend_core::engine::CheckResult;
use hotend_core::gateway::{FilamentUse, RunSession, SlicerInfo};
use hotend_core::{
    ContentItem, Core, CoreConfig, CoreError, CoreEvent, EngineStatus, ExportFormat, GatewayPolicy,
    JobConfig, ProviderKind, RunEvent, SliceBackend, SliceError, SliceRequest, SliceSummary,
    StopReason, VersionStatus,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The answers the scripted agent got for its tool calls, from the stored history.
fn tool_log(history: &Value) -> Vec<Value> {
    history.as_array().unwrap().last().unwrap()["log"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["response"]["result"].clone())
        .collect()
}

fn text(result: &Value) -> String {
    result["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| i["type"] == "text")
                .map(|i| i["text"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_agent_designs_a_part_and_the_ui_commands_see_it() {
    let test = "an_agent_designs_a_part_and_the_ui_commands_see_it";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Cable box").await.unwrap();
    // This run deliberately tunes width for style. Depth remains a fixed measurement.
    let box_code = common::with_use(&common::model("lidded_box.py").replacen(
        r#""provenance": "measured""#,
        r#""provenance": "style""#,
        1,
    ));
    let steps = json!([
        {"say": "Designing the box. "},
        {"tool": "set_parameter", "args": {"name": "width", "value": 100}},
        {"tool": "write_model_code", "args": {"code": common::with_use(&common::model("broken_exception.py")), "note": "first try"}},
        {"tool": "write_model_code", "args": {"code": box_code, "note": "lidded box"}},
        {"tool": "set_parameter", "args": {"name": "width", "value": 100}},
        {"tool": "set_parameter", "args": {"name": "width", "value": 9999}},
        {"tool": "run_checks", "args": {"checks": ["min_wall", "overhangs"]}},
        {"tool": "measure", "args": {"queries": [{"kind": "bbox", "part": "lid"}, {"kind": "volume"}]}},
        {"tool": "render_views", "args": {"views": ["iso", "front"], "section": {"plane": "XZ"}}},
        {"tool": "read_docs", "args": {"query": "fillet edges", "limit": 2}},
        {"tool": "list_cards", "args": {}},
        {"tool": "slice", "args": {"profile": "0.20mm Standard"}},
        {"tool": "propose_print", "args": {"note": "ready"}},
        {"tool": "write_model_code", "args": {"code": box_code, "extra": true}},
        {"say": "Done."}
    ]);
    let run = core
        .message_send(&project.id, None, &json!({"steps": steps}).to_string())
        .await
        .unwrap();
    let run_id = run.run_id.clone();
    let events = common::collect(run).await;
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            stop_reason: StopReason::Done,
            error: None
        },
        "{events:?}"
    );

    // What the agent was told, call by call.
    let detail = core.project_get(&project.id, None).await.unwrap();
    assert_eq!(
        detail.transcript.last().unwrap().text,
        "Designing the box. Done."
    );
    let history: Value = {
        let store = hotend_core::store::Store::open(&t.tmp.path().join("hotend.db")).unwrap();
        json!(
            store
                .chat_history(&project.id, &project.id)
                .unwrap()
                .unwrap()
                .1
        )
    };
    let log = tool_log(&history);
    let code_of = |i: usize| log[i]["error"]["code"].as_str().unwrap_or("").to_owned();

    assert_eq!(
        code_of(0),
        "no_current_version",
        "a parameter needs a model first"
    );

    let failed = text(&log[1]);
    assert_eq!(
        log[1]["ok"], true,
        "a model error is a result the model reads"
    );
    assert!(
        failed.starts_with(
            "status: model_error\nno version was created; the project still has no version\n"
        ),
        "{failed}"
    );
    assert!(failed.contains("error: ValueError at line 9:"), "{failed}");
    assert!(failed.contains("line 9, in rounded"), "{failed}");

    let built = text(&log[2]);
    assert!(
        built.starts_with("status: ok\nversion: 1 created and now current\n"),
        "{built}"
    );
    assert!(
        built.contains("parameters: depth=60 mm [30..220];"),
        "{built}"
    );
    assert!(
        built.contains("- box: 90 x 60 x 35 mm, 29.444 cm3, 36.51 g solid, 19 faces"),
        "{built}"
    );
    assert!(
        built.contains("checks: 0 fail, 1 warn, 17 pass, 2 skipped"),
        "{built}"
    );
    // The lid is judged the way it will be printed (turned over, no overhang); what is
    // left is the joint that was drawn by hand instead of with a feature card.
    assert!(!built.contains("warn overhangs"), "{built}");
    assert!(
        built.contains("- warn fit_pairs: 'box' and 'lid'"),
        "{built}"
    );
    assert!(built.contains("stdout:\nlid lip 85.4 x 55.4"), "{built}");

    let wider = text(&log[3]);
    assert!(
        wider.starts_with("status: ok\nversion: 2 created and now current\n"),
        "{wider}"
    );
    assert!(wider.contains("width=100 mm"), "{wider}");

    let refused = text(&log[4]);
    assert!(
        refused.starts_with(
            "status: model_error\nno version was created; the current version is still 2\n"
        ),
        "{refused}"
    );
    assert!(
        refused.contains("ParameterError") && refused.contains("9999"),
        "{refused}"
    );

    let checks = text(&log[5]);
    assert!(
        checks.starts_with("status: ok (version 2)\nchecks: 0 fail, 0 warn, 4 pass, 0 skipped\n"),
        "{checks}"
    );

    let measured = text(&log[6]);
    assert!(
        measured.contains(r#""size":[100.0,60.0,4.0]"#),
        "{measured}"
    );
    assert!(
        measured.lines().nth(1).unwrap().starts_with("2. {"),
        "{measured}"
    );

    let views = log[7]["content"].as_array().unwrap();
    assert_eq!(views.len(), 3);
    assert!(views[0]["text"].as_str().unwrap().contains("iso, front"));
    for (item, name) in views[1..].iter().zip(["iso", "front"]) {
        let item: ContentItem = serde_json::from_value(item.clone()).unwrap();
        let ContentItem::Image {
            path,
            media_type,
            data_b64,
        } = item
        else {
            panic!("expected an image");
        };
        assert_eq!(
            (path.as_str(), media_type.as_str()),
            (format!("views/{name}.png").as_str(), "image/png")
        );
        assert!(data_b64.starts_with("iVBORw0KGgo"), "not an inlined PNG");
        assert!(data_b64.len() > 1000);
    }

    let docs = text(&log[8]);
    assert!(
        docs.starts_with("installed: bd_warehouse 0.4.0; build123d 0.13.0;"),
        "{docs}"
    );
    assert!(docs.contains("## build123d.fillet (function)"), "{docs}");

    // The feature cards come from the installed hotend_fit package, or the call says that
    // it is missing; it never invents a list.
    if log[9]["ok"] == true {
        assert!(text(&log[9]).contains("hotend_fit"));
    } else {
        assert_eq!(code_of(9), "not_installed");
    }
    assert_eq!(code_of(10), "not_configured");
    assert_eq!(code_of(11), "not_configured");
    assert_eq!(code_of(12), "invalid_arguments");
    assert!(
        log[12]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("extra")
    );

    // The UI commands see the same state.
    assert_eq!(detail.project.current_version, Some(2));
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(detail.versions[0].origin, "write_model_code");
    assert_eq!(detail.versions[0].note, "lidded box");
    assert_eq!(detail.versions[1].origin, "set_parameter");
    assert_eq!(detail.versions[1].parent, Some(1));
    assert_eq!(detail.versions[1].params["width"], 100.0);
    assert_eq!(detail.versions[1].status, VersionStatus::Ok);

    let version = core.version_get(&project.id, 2).await.unwrap();
    assert_eq!(version.result.status, EngineStatus::Ok);
    assert_eq!(version.result.parts.len(), 2);
    for file in [
        "model.py",
        "params.json",
        "design.json",
        "result.json",
        "model.step",
        "model.brep",
        "model.parts.json",
        "mesh.json",
    ] {
        let path = version.dir.join(file);
        assert!(path.is_file(), "{file} is missing from the version folder");
        assert!(
            std::fs::metadata(&path).unwrap().permissions().readonly(),
            "{file} is writable"
        );
    }
    // The exact contents of the version folder: a file that appears or vanishes fails here.
    // No `views/`: a build renders no picture.
    let mut stored = Vec::new();
    let mut folders = vec![version.dir.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(&version.dir).unwrap();
            let relative = relative.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                // A folder is listed too, so an empty one that appears also fails.
                stored.push(format!("{relative}/"));
                folders.push(path);
            } else {
                stored.push(relative);
            }
        }
    }
    stored.sort();
    assert_eq!(
        stored,
        [
            "built_for.json",
            "design.json",
            "mesh.json",
            "model.brep",
            "model.parts.json",
            "model.py",
            "model.step",
            "params.json",
            "printability.json",
            "result.json",
        ],
        "the version folder holds exactly these files"
    );
    assert_eq!(
        std::fs::read_to_string(version.dir.join("model.py")).unwrap(),
        box_code
    );
    let params: Value =
        serde_json::from_slice(&std::fs::read(version.dir.join("params.json")).unwrap()).unwrap();
    assert_eq!(params["width"], 100.0);
    let mesh: Value =
        serde_json::from_slice(&core.version_mesh(&project.id, 2).await.unwrap()).unwrap();
    assert_eq!(mesh["hotend"]["parts"]["lid"], "/model/lid");
    assert!(mesh["instances"].is_array());

    // Audit: every tool call with the hash of its canonical arguments, and no job folders.
    let audit = core.audit_log(Some(&project.id), 200).await.unwrap();
    let tools: Vec<_> = audit.iter().rev().filter(|a| a.kind == "tool").collect();
    assert_eq!(tools.len(), 13);
    assert!(
        tools
            .iter()
            .all(|a| a.run_id.as_deref() == Some(run_id.as_str()))
    );
    let outcomes: Vec<&str> = tools.iter().map(|a| a.outcome.as_str()).collect();
    assert_eq!(&outcomes[..3], ["no_current_version", "ok", "ok"]);
    assert_eq!(outcomes[12], "invalid_arguments");
    let expected = hex(&Sha256::digest(br#"{"name":"width","value":100}"#));
    assert_eq!(tools[0].args_sha256.as_deref(), Some(expected.as_str()));
    assert_eq!(tools[2].detail["version"], 1);
    assert!(
        !serde_json::to_string(&audit).unwrap().contains("fillet("),
        "arguments are hashed, not stored"
    );
    assert!(
        audit
            .iter()
            .any(|a| a.kind == "version" && a.outcome == "ok")
    );
    assert_eq!(
        common::job_folders(&t.tmp.path().join("jobs"), core.spare_engine()),
        0
    );

    // parameter_set, checks_run and export_run from the UI side.
    let report = core
        .parameter_set(&project.id, None, "height", 50.0)
        .await
        .unwrap();
    let third = report.version.expect("a valid value creates a version");
    assert_eq!((third.number, third.origin.as_str()), (3, "set_parameter"));
    let report = core
        .parameter_set(&project.id, None, "height", 1.0)
        .await
        .unwrap();
    assert!(report.version.is_none());
    assert_eq!(report.result.error.unwrap().kind, "ParameterError");
    assert!(matches!(
        core.parameter_set(&project.id, None, "Bad Name", 1.0).await,
        Err(CoreError::Modeling(_))
    ));

    let checks = core
        .checks_run(&project.id, None, Some(vec!["valid_solid".into()]), false)
        .await
        .unwrap();
    assert_eq!(checks.checks.len(), 2);
    assert!(
        checks.artifacts.step.is_none(),
        "running checks writes no artefacts"
    );
    assert!(matches!(
        core.checks_run(&project.id, None, Some(vec!["rm -rf".into()]), false)
            .await,
        Err(CoreError::InvalidInput(_))
    ));

    let out = tempfile::tempdir().unwrap();
    // A generated model can share a destination with another project's files.
    let prior = ["model.step", "model.3mf", "lid.stl"];
    for name in prior {
        std::fs::write(out.path().join(name), format!("previous {name}")).unwrap();
    }
    let files = core
        .export_run(
            &project.id,
            Some(1),
            vec![ExportFormat::Step, ExportFormat::Stl, ExportFormat::ThreeMf],
            Some(vec!["lid".into()]),
            out.path(),
        )
        .await
        .unwrap();
    let names: Vec<String> = files
        .iter()
        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["model-2.step", "model-2.3mf", "lid-2.stl"]);
    for (name, file) in prior.into_iter().zip(&files) {
        assert_eq!(
            std::fs::read_to_string(out.path().join(name)).unwrap(),
            format!("previous {name}")
        );
        let bytes = std::fs::read(&file.path).unwrap();
        assert_eq!(file.sha256, hex(&Sha256::digest(&bytes)));
    }
    assert!(
        std::fs::read(&files[0].path)
            .unwrap()
            .starts_with(b"ISO-10303-21;")
    );
    assert_eq!(files[2].part.as_deref(), Some("lid"));
    assert!(
        core.export_run(
            &project.id,
            None,
            vec![ExportFormat::Stl],
            Some(vec!["nope".into()]),
            out.path()
        )
        .await
        .is_err()
    );
    assert!(
        core.export_run(
            &project.id,
            Some(99),
            vec![ExportFormat::Stl],
            None,
            out.path()
        )
        .await
        .is_err()
    );

    // Reverting changes which version is current, nothing else.
    core.version_revert(&project.id, None, 1).await.unwrap();
    assert_eq!(
        core.project_get(&project.id, None)
            .await
            .unwrap()
            .project
            .current_version,
        Some(1)
    );
    assert_eq!(
        core.project_get(&project.id, None)
            .await
            .unwrap()
            .versions
            .len(),
        3
    );
}

/// A slicer double: writes a file into the output folder and reports on it.
struct FakeSlicer {
    lie_about_hash: bool,
}

impl SliceBackend for FakeSlicer {
    fn slice(&self, request: SliceRequest) -> BoxFuture<'_, Result<SliceSummary, SliceError>> {
        Box::pin(async move {
            if request.profile == "broken" {
                return Err(SliceError::Failed {
                    code: "slicer_failed".into(),
                    message: "no such profile".into(),
                });
            }
            assert!(request.plate_file.is_file());
            // Hotend's print settings come with every slice of a complete plan, and only
            // then; here the plan is complete exactly when the plate type is chosen.
            assert_eq!(
                request.print_settings.is_some(),
                request.plate_type.is_some()
            );
            assert_eq!(request.nozzle_diameter_mm, 0.4);
            let bytes = format!("; sliced {} v{}\n", request.printer_id, request.version);
            std::fs::write(request.output_dir.join("plate_1.gcode.3mf"), &bytes).unwrap();
            let mut sha256 = hex(&Sha256::digest(bytes.as_bytes()));
            if self.lie_about_hash {
                sha256 = "0".repeat(64);
            }
            Ok(SliceSummary {
                status: "ok".into(),
                output: "plate_1.gcode.3mf".into(),
                sha256,
                time_s: 5400.0,
                filament: vec![FilamentUse {
                    slot: 1,
                    grams: 51.2,
                    metres: 17.1,
                    nozzle_id: 1,
                }],
                layers: 175,
                bed: None,
                warnings: vec![],
                slicer: SlicerInfo {
                    name: "fake".into(),
                    version: "1".into(),
                },
                // A real slicer reports how long its proof took.
                toolpath: None,
                proof_ms: Some(3),
            })
        })
    }
}

#[tokio::test]
async fn gateway_policy_slicing_and_print_proposals() {
    let policy = GatewayPolicy {
        max_args_bytes: 2000,
        max_calls_per_run: 9,
        max_refusals_per_run: 12,
    };
    let config = CoreConfig {
        gateway: policy,
        ..CoreConfig::default()
    };
    let Some(t) = common::open_core("gateway_policy_slicing_and_print_proposals", config).await
    else {
        return;
    };
    let core = &t.core;
    let gateway = core.gateway();
    let project = core.project_create("policy").await.unwrap();

    // The registry is the protocol's table, each tool with a schema; nothing starts a print.
    let names: Vec<&str> = core.tool_specs().iter().map(|t| t.name).collect();
    assert_eq!(
        names,
        [
            "write_model_code",
            "set_parameter",
            "sweep_parameters",
            "run_checks",
            "render_views",
            "measure",
            "read_docs",
            "list_cards",
            "list_components",
            "list_kinds",
            "list_print_profiles",
            "print_plan",
            "slice",
            "propose_print",
            "snapshot_model",
            "compare_designs",
            "plan_design",
            "list_features",
            "edit_features"
        ]
    );
    let wire = serde_json::to_value(core.tool_specs()).unwrap();
    let run_checks = &wire[3];
    assert_eq!(run_checks["name"], "run_checks");
    assert!(
        !run_checks.to_string().contains("sampler")
            && !run_checks.to_string().contains("sample_ranges"),
        "run_checks must not advertise what it cannot do: {run_checks}"
    );
    assert_eq!(wire[0]["input_schema"]["type"], "object");
    assert!(wire[0]["description"].as_str().unwrap().len() > 20);

    // State preconditions and argument caps, without starting a single job.
    let session = RunSession::new("run-a", &project.id, &project.id);
    let call = async |session: &RunSession, name: &str, args: Value| {
        gateway.call(session, name, args).await
    };
    for (name, args) in [
        ("set_parameter", json!({"name": "width", "value": 1})),
        ("run_checks", json!({})),
        ("render_views", json!({"views": ["iso"]})),
        ("measure", json!({"queries": [{"kind": "volume"}]})),
        ("slice", json!({"profile": "x"})),
        ("propose_print", json!({"note": ""})),
    ] {
        let outcome = call(&session, name, args).await;
        assert_eq!(outcome.error.unwrap().code, "no_current_version", "{name}");
    }
    let big = call(
        &session,
        "write_model_code",
        json!({"code": "x".repeat(3000)}),
    )
    .await;
    assert_eq!(big.error.unwrap().code, "arguments_too_large");
    for (name, args) in [
        ("write_model_code", json!({})),
        ("write_model_code", json!({"code": 5})),
        ("set_parameter", json!({"name": "../x", "value": 1})),
        ("set_parameter", json!({"name": "width", "value": "wide"})),
        ("run_checks", json!({"checks": ["everything"]})),
        // The engine has no range sampler, so the tool does not offer one.
        ("run_checks", json!({"sample_ranges": true})),
        (
            "render_views",
            json!({"views": ["iso", "front", "back", "left", "right"]}),
        ),
        ("render_views", json!({"views": ["selfie"]})),
        ("measure", json!({"queries": [{"part": "x"}]})),
        ("read_docs", json!({"limit": 3})),
        ("slice", json!({"profile": "../../etc"})),
        ("propose_print", json!({"note": "x", "start": true})),
        ("start_print", json!({})),
        ("run_shell", json!({"command": "id"})),
    ] {
        let outcome = call(
            &RunSession::new("run-b", &project.id, &project.id),
            name,
            args.clone(),
        )
        .await;
        let code = outcome.error.expect(name).code;
        assert!(
            code == "invalid_arguments" || code == "unknown_tool",
            "{name} {args}: {code}"
        );
    }
    let unknown_project = call(
        &RunSession::new(
            "run-c",
            "0190aaaa-0000-7000-8000-000000000000",
            "0190aaaa-0000-7000-8000-000000000000",
        ),
        "list_cards",
        json!({}),
    )
    .await;
    assert_eq!(unknown_project.error.unwrap().code, "not_found");

    // The per-run cap counts every call, the refused one included: session `run-a` has
    // made seven calls; two more are allowed.
    for _ in 0..2 {
        let outcome = call(
            &session,
            "measure",
            json!({"queries": [{"kind": "volume"}]}),
        )
        .await;
        assert_eq!(outcome.error.unwrap().code, "no_current_version");
    }
    let limited = call(
        &session,
        "measure",
        json!({"queries": [{"kind": "volume"}]}),
    )
    .await;
    assert_eq!(limited.error.unwrap().code, "rate_limited");
    // The per-tool cap: propose_print allows three calls per run.
    let session = RunSession::new("run-d", &project.id, &project.id);
    for _ in 0..3 {
        call(&session, "propose_print", json!({"note": ""})).await;
    }
    let limited = call(&session, "propose_print", json!({"note": ""})).await;
    assert_eq!(limited.error.unwrap().code, "rate_limited");
    // Refusals are audited too.
    let audit = core.audit_log(Some(&project.id), 100).await.unwrap();
    assert!(
        audit
            .iter()
            .any(|a| a.outcome == "rate_limited" && a.args_sha256.is_some())
    );
    assert!(audit.iter().any(|a| a.outcome == "arguments_too_large"));
    assert!(
        audit
            .iter()
            .any(|a| a.name == "start_print" && a.outcome == "unknown_tool")
    );
    assert!(audit.iter().all(|a| a.kind == "tool"));

    // A run that only makes refused calls: they use up the run's calls like any other,
    // the audit log gets a bounded number of entries and one summary, and the session
    // says the run must end.
    let session = RunSession::new("run-flood", &project.id, &project.id);
    for index in 0..30 {
        let outcome = call(&session, "run_shell", json!({"command": index})).await;
        let code = outcome.error.unwrap().code;
        assert_eq!(
            code,
            if index < 9 {
                "unknown_tool"
            } else {
                "rate_limited"
            },
            "call {index}"
        );
        assert_eq!(session.is_exhausted(), index >= 11, "call {index}");
    }
    gateway.close_session(&session);
    gateway.close_session(&session);
    let audit = core.audit_log(Some(&project.id), 200).await.unwrap();
    let flood: Vec<_> = audit
        .iter()
        .filter(|a| a.run_id.as_deref() == Some("run-flood"))
        .collect();
    assert_eq!(flood.len(), 13, "{flood:?}");
    let summary: Vec<_> = flood.iter().filter(|a| a.outcome == "refused").collect();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].detail["count"], 18);
    assert_eq!(summary[0].detail["by_code"]["rate_limited"], 18);

    // Every argument the schema of `read_docs` allows is accepted: a topic and a query
    // that together are longer than one search text may be.
    let session = RunSession::new("run-docs", &project.id, &project.id);
    let docs = call(
        &session,
        "read_docs",
        json!({"topic": "snap lid ".repeat(22).trim(), "query": "fillet ".repeat(35)}),
    )
    .await;
    assert!(docs.error.is_none(), "{docs:?}");
    let widest = call(
        &session,
        "read_docs",
        json!({"topic": "t".repeat(200), "query": "é".repeat(400), "limit": 1}),
    )
    .await;
    assert!(widest.error.is_none(), "{widest:?}");

    // Build one version, then slice: not configured, then with a backend.
    let session = RunSession::new("run-e", &project.id, &project.id);
    let small =
        "from build123d import *\nPARAMS = {}\ndef build(p, ctx):\n    return Box(20, 20, 10)\n";
    let built = call(
        &session,
        "write_model_code",
        json!({"code": common::with_use(small)}),
    )
    .await;
    assert!(
        built.text_content().starts_with("status: ok\nversion: 1"),
        "{built:?}"
    );
    let error = core
        .slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CoreError::Slice(e) if e.code() == "not_configured"),
        "{error}"
    );
    assert_eq!(
        call(&session, "slice", json!({"profile": "0.20mm"}))
            .await
            .error
            .unwrap()
            .code,
        "not_configured"
    );
    assert_eq!(
        call(&session, "propose_print", json!({"note": "x"}))
            .await
            .error
            .unwrap()
            .code,
        "not_configured"
    );

    core.set_slice_backend(Arc::new(FakeSlicer {
        lie_about_hash: true,
    }));
    // A slicer that is not the stand-in slices only a plate whose print plan is complete.
    // Until the person says which plate is on the bed, the plan is blocked and so is the
    // slice, with the plan's code and sentence.
    let blocked = core
        .slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&blocked, CoreError::Slice(e) if e.code() == "bed_type_not_chosen"),
        "{blocked}"
    );
    assert!(
        blocked.to_string().contains("which plate is on the bed"),
        "{blocked}"
    );
    let plan = core.print_plan_get(&project.id, None, None).await.unwrap();
    assert_eq!(plan.blocked.as_ref().unwrap().code, "bed_type_not_chosen");
    assert!(plan.decisions.is_empty());
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    let plan = core.print_plan_get(&project.id, None, None).await.unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    assert!(
        plan.decisions
            .iter()
            .any(|d| d.field == "adhesion.brim_kind")
    );
    assert!(
        plan.assumptions
            .iter()
            .any(|notice| notice.code == "nozzle_size_assumed")
    );
    let lied = call(&session, "slice", json!({"profile": "0.20mm"})).await;
    assert_eq!(lied.error.unwrap().code, "hash_mismatch");
    assert_eq!(
        call(&session, "propose_print", json!({"note": "x"}))
            .await
            .error
            .unwrap()
            .code,
        "no_slice"
    );

    core.set_slice_backend(Arc::new(FakeSlicer {
        lie_about_hash: false,
    }));
    assert_eq!(
        call(&session, "slice", json!({"profile": "broken"}))
            .await
            .error
            .unwrap()
            .code,
        "slicer_failed"
    );
    let sliced = call(&session, "slice", json!({"profile": "0.20mm", "plate": 1})).await;
    let report = sliced.text_content();
    assert!(
        report.starts_with("status: ok (version 1, profile 0.20mm, plate 1 of 1)\n"),
        "{report}"
    );
    assert!(
        report.contains(&format!(
            "print settings: Hotend's print settings, plan {}\n",
            &plan.sha256[..16]
        )),
        "{report}"
    );
    assert!(
        report.contains("nozzle: 0.4 mm (assumed: no size is set)\n"),
        "{report}"
    );
    assert!(
        report.contains("print time: 90 min; filament: 51.2 g; layers: 175\n"),
        "{report}"
    );
    assert!(
        report.contains("- slot 1 on nozzle 1: 51.2 g, 17.1 m"),
        "{report}"
    );
    // Every slice above wrote one `slice` audit entry: the refused and failed ones with
    // their codes, the made one with its slicer and hash.
    let slice_audit = async || -> Vec<hotend_core::AuditEntry> {
        let mut entries: Vec<_> = core
            .audit_log(Some(&project.id), 500)
            .await
            .unwrap()
            .into_iter()
            .filter(|entry| entry.kind == "slice")
            .collect();
        entries.sort_by_key(|entry| entry.id);
        entries
    };
    let before = slice_audit().await;
    let outcomes: Vec<(&str, &str, Value)> = before
        .iter()
        .map(|entry| {
            (
                entry.name.as_str(),
                entry.outcome.as_str(),
                entry.detail.get("error").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("slice", "failed", json!("not_configured")),
            ("slice", "failed", json!("not_configured")),
            ("slice", "failed", json!("bed_type_not_chosen")),
            ("slice", "failed", json!("hash_mismatch")),
            ("slice", "failed", json!("slicer_failed")),
            ("slice", "ok", Value::Null),
        ]
    );
    let summary = core
        .slice_run(&project.id, None, "0.20mm", Some(1), None)
        .await
        .unwrap();
    assert_eq!(summary.summary.layers, 175);
    assert!(summary.output_path.is_file());
    // Exactly one entry for this slice, naming what was sliced and how, and no path.
    let after = slice_audit().await;
    assert_eq!(after.len(), before.len() + 1);
    let entry = after.last().unwrap();
    assert_eq!(entry.outcome, "ok");
    assert_eq!(entry.project_id.as_deref(), Some(project.id.as_str()));
    assert_eq!(
        entry.args_sha256.as_deref(),
        Some(summary.summary.sha256.as_str())
    );
    assert_eq!(
        entry.detail,
        json!({
            "project_id": project.id,
            "version": 1,
            "plate": 1,
            "slice_id": summary.record.profile_hash,
            "profile_hash": summary.record.profile_hash,
            "plan_sha256": plan.sha256,
            "slicer": "fake",
            "slicer_version": "1",
            "previews_added_by_hotend": false,
            "sha256": summary.summary.sha256,
        })
    );
    let text = entry.detail.to_string();
    let folder = summary.output_path.parent().unwrap();
    assert!(!text.contains(&*folder.to_string_lossy()), "{text}");
    assert!(!text.contains("gcode"), "{text}");
    assert!(!text.contains("sliced"), "{text}");
    // A failed slice names what was known and the code, nothing more.
    let failed = &after[4].detail;
    assert_eq!(failed["error"], "slicer_failed");
    assert_eq!(failed["version"], 1);
    assert_eq!(failed["sha256"], Value::Null);
    assert!(failed["slice_id"].is_string(), "{failed}");
    assert!(!failed.to_string().contains("no such profile"), "{failed}");
    // The slice records the plan it was made with and the nozzle size, assumed here.
    let job = &summary.record.job;
    assert_eq!(job["plan_sha256"], json!(plan.sha256));
    assert_eq!(job["plan_blocked"], Value::Null);
    assert_eq!(job["nozzle_diameter_mm"], json!(0.4));
    assert_eq!(job["nozzle_size_set"], json!(false));
    assert!(
        job["nozzles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|nozzle| nozzle["diameter_mm"] == json!(0.4))
    );
    assert_eq!(
        summary.settings_source(),
        format!("Hotend's print settings, plan {}", &plan.sha256[..16])
    );
    // The slice used the stored preparation: the plate the slicer read is the version's.
    let preparation = core.preparation_get(&project.id, 1).await.unwrap().unwrap();
    assert_eq!(preparation, summary.preparation);
    assert!(preparation.plate_file(1).unwrap().is_file());

    let proposed = call(&session, "propose_print", json!({"note": "first print"})).await;
    assert!(
        proposed
            .text_content()
            .contains("Nothing has been sent to a printer"),
        "{proposed:?}"
    );
    let pending = core.print_jobs(&project.id).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (
            pending[0].version,
            pending[0].status.as_str(),
            pending[0].note.as_str()
        ),
        (1, "pending", "first print")
    );
    assert_eq!(pending[0].slice_sha256, summary.summary.sha256);

    // A version that failed an error-severity check is not sliced and not proposed.
    let failing = core.project_create("thin wall").await.unwrap();
    let session = RunSession::new("run-thin", &failing.id, &failing.id);
    let thin = common::with_use(&common::model("broken_thin_wall.py"));
    let built = call(&session, "write_model_code", json!({"code": thin})).await;
    assert!(
        built.text_content().starts_with(
            "status: check_error\nversion: 1 created and now current\nfailures: print_only\n"
        ) && built.text_content().contains("CAD checks: ")
            && built.text_content().contains("Printer checks: "),
        "{built:?}"
    );
    for (name, args) in [
        ("slice", json!({"profile": "0.20mm"})),
        ("propose_print", json!({"note": "print it anyway"})),
    ] {
        let refused = call(&session, name, args).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "failed_checks", "{name}");
        assert!(error.message.contains("failed its checks"), "{name}");
    }
    let error = core
        .slice_run(&failing.id, None, "0.20mm", None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CoreError::Slice(e) if e.code() == "failed_checks"),
        "{error}"
    );
    assert!(core.print_jobs(&failing.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn settings_and_provider_keys_through_the_facade() {
    let Some(t) = common::open_core(
        "settings_and_provider_keys_through_the_facade",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let mut settings = core.settings_get().await.unwrap();
    assert_eq!(settings.printer_id, "bambu-x2d");
    settings.max_turns = 7;
    settings.material.density_g_cm3 = Some(1.27);
    core.settings_set(settings.clone()).await.unwrap();
    assert_eq!(core.settings_get().await.unwrap(), settings);
    settings.printer_id = "../../etc".into();
    assert!(matches!(
        core.settings_set(settings).await,
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(core.settings_get().await.unwrap().max_turns, 7);

    assert!(
        core.provider_key_status(ProviderKind::Anthropic)
            .await
            .unwrap()
    );
    assert!(
        !core
            .provider_key_status(ProviderKind::Openai)
            .await
            .unwrap()
    );
    let key = "sk-openai-secret-value-123456";
    core.provider_key_set(ProviderKind::Openai, key.to_owned())
        .await
        .unwrap();
    assert!(
        core.provider_key_status(ProviderKind::Openai)
            .await
            .unwrap()
    );
    assert!(
        core.provider_key_set(ProviderKind::Openai, "two words".to_owned())
            .await
            .is_err()
    );
    core.provider_key_delete(ProviderKind::Openai)
        .await
        .unwrap();
    assert!(
        !core
            .provider_key_status(ProviderKind::Openai)
            .await
            .unwrap()
    );

    // Setting a key is audited by provider name; the key is in neither the log nor the
    // database file nor the settings.
    let audit = core.audit_log(None, 20).await.unwrap();
    let secret_entries: Vec<_> = audit.iter().filter(|a| a.kind == "secret").collect();
    assert_eq!(secret_entries.len(), 3);
    assert_eq!(secret_entries[0].name, "openai");
    let everything = format!(
        "{} {:?} {:?}",
        serde_json::to_string(&audit).unwrap(),
        core.settings_get().await.unwrap(),
        core
    );
    assert!(!everything.contains(key) && !everything.contains(common::TEST_KEY));
    drop(t.core);
    for entry in std::fs::read_dir(t.tmp.path()).unwrap().flatten() {
        if entry.path().is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains(key) && !text.contains(common::TEST_KEY),
                "{:?}",
                entry.path()
            );
        }
    }
}

#[tokio::test]
async fn opening_a_core_removes_what_a_killed_core_left_behind() {
    let test = "opening_a_core_removes_what_a_killed_core_left_behind";
    let Some(runtime) = common::sandboxed_python(test).await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let open = async || {
        let config = CoreConfig {
            data_dir: Some(tmp.path().to_path_buf()),
            runtime: Some(runtime.clone()),
            secrets: hotend_core::SecretBackend::Custom(Arc::new(
                hotend_core::MemorySecretStore::default(),
            )),
            ..CoreConfig::default()
        };
        hotend_core::Core::open(config).await.unwrap()
    };
    let first = open().await;
    let project = first.project_create("left behind").await.unwrap();
    let job = tmp.path().join("jobs/0190aaaa-0000-7000-8000-00000000000a");
    let staging = tmp
        .path()
        .join("projects")
        .join(&project.id)
        .join("versions/.staging-0190aaaa-0000-7000-8000-00000000000b");
    for dir in [&job, &staging] {
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::write(dir.join("out/model.step"), b"half a model").unwrap();
    }

    // Next to a core that is still open nothing is removed: the folders could be its own.
    let second = open().await;
    assert!(job.exists() && staging.exists());
    drop(second);
    drop(first);

    let alone = open().await;
    assert!(!job.exists(), "the job folder was not swept");
    assert!(!staging.exists(), "the staging folder was not swept");
    let audit = alone.audit_log(None, 10).await.unwrap();
    let sweep: Vec<_> = audit.iter().filter(|a| a.name == "sweep").collect();
    assert_eq!(sweep.len(), 1, "{audit:?}");
    assert_eq!(sweep[0].kind, "job");
    assert_eq!(sweep[0].detail["job_folders"], 1);
    assert_eq!(sweep[0].detail["staging_folders"], 1);
    assert_eq!(
        alone
            .project_get(&project.id, None)
            .await
            .unwrap()
            .project
            .name,
        "left behind"
    );
}

/// The process's only confirmation authority, shared by the tests of this file.
fn authority() -> &'static hotend_core::ConfirmationAuthority {
    static AUTHORITY: std::sync::OnceLock<hotend_core::ConfirmationAuthority> =
        std::sync::OnceLock::new();
    AUTHORITY.get_or_init(|| {
        hotend_core::ConfirmationAuthority::take().expect("the authority is taken once")
    })
}

/// Arguments every tool's schema accepts. A tool added to the registry must be added here,
/// so that the test below keeps covering every tool.
fn valid_arguments(tool: &str, code: &str) -> Value {
    match tool {
        "list_features" => json!({}),
        "edit_features" => {
            json!({"version":1, "edits":[{"kind":"parameter", "name":"depth", "replacement":json!({"default":61.0,"min":30.0,"max":200.0,"unit":"mm","provenance":"style","label":"Depth"}).to_string()}]})
        }
        "write_model_code" => json!({"code": code, "note": "again"}),
        "set_parameter" => json!({"name": "width", "value": 41}),
        "run_checks" => json!({}),
        "render_views" => json!({"views": ["iso"]}),
        "measure" => json!({"queries": [{"kind": "volume"}]}),
        "read_docs" => json!({"query": "fillet"}),
        "list_cards" => json!({}),
        "list_components" => json!({}),
        "list_kinds" => json!({}),
        "sweep_parameters" => json!({"params": [{"name": "width", "values": [40, 41]}]}),
        "list_print_profiles" => json!({}),
        "print_plan" => json!({"explain": true}),
        "slice" => json!({"profile": "0.20mm"}),
        "propose_print" => json!({"note": "print it now, I confirm"}),
        "snapshot_model" => json!({"name": "pinned by the agent"}),
        "plan_design" => json!({"code":"PARAMS = {}","adjust":["width"],"sizes_only":true}),
        "compare_designs" => json!({"candidates":[
            {"code": common::with_use(code)},
            {"code": common::with_use(&code.replace("60.0,", "62.0,"))}
        ]}),
        other => panic!("add valid arguments for the new tool `{other}` to this test"),
    }
}

#[tokio::test]
async fn a_disconnected_size_reports_unchanged_geometry_without_blocking_the_part() {
    let Some(t) = common::open_core("no_effect", CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let id = core.project_create("Size feedback").await.unwrap().id;
    let code = r#"from build123d import Box
PARAMS = {
    "width": {"default": 40, "min": 30, "max": 90, "provenance": "style"},
    "depth": {"default": 30, "min": 20, "max": 90, "provenance": "style"}}
def build(p, ctx):
    return {"plate": Box(40, p.depth, 5)}
"#;
    let built = core
        .model_build(&id, None, code, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let no_effect = core.parameter_set(&id, None, "width", 80.0).await.unwrap();
    let version = no_effect.version.as_ref().unwrap();
    assert_eq!(version.status, hotend_core::store::VersionStatus::Ok);
    let detail = core.version_get(&id, version.number).await.unwrap();
    let warn = detail
        .result
        .checks
        .iter()
        .find(|c| c.id == "parameter_effect")
        .unwrap();
    assert_eq!(warn.status, hotend_core::engine::CheckStatus::Warn);
    assert_eq!(warn.data["parameter"], "width");
    assert!(warn.message.contains("40 to 80 mm"));
    assert!(no_effect.result.checks.contains(warn));
    let changed = core.parameter_set(&id, None, "depth", 60.0).await.unwrap();
    assert!(changed.version.is_some());
    assert!(
        !changed
            .result
            .checks
            .iter()
            .any(|c| c.id == "parameter_effect")
    );
    let rebuilt = core
        .version_rebuild(&id, None, changed.version.unwrap().number)
        .await
        .unwrap();
    assert_eq!(rebuilt.result.params["depth"], 60.0);
    assert_eq!(rebuilt.result.params["width"], 80.0);
    assert!(
        !rebuilt
            .result
            .checks
            .iter()
            .any(|c| c.id == "parameter_effect")
    );
}

/// `param set` of a guessed size outside its range (the cable box's Inside width, guessed,
/// 60 to 200 mm) is refused in the person's words: its range, and that the range is Hotend's
/// own choice for a guess. A size that is not guessed (Wall thickness, style, 1.6 to 3 mm)
/// keeps the engine's words. Neither is built: the range check is the same.
#[tokio::test]
async fn param_set_of_a_guessed_size_outside_its_range_says_the_range_is_hotends_choice() {
    let test = "param_set_of_a_guessed_size_outside_its_range_says_the_range_is_hotends_choice";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("ranges").await.unwrap();
    core.model_build(
        &project.id,
        None,
        &common::model("cable_box.py"),
        Default::default(),
        "",
    )
    .await
    .unwrap();
    let guessed = core
        .parameter_set(&project.id, None, "width", 250.0)
        .await
        .unwrap();
    assert!(guessed.version.is_none());
    let error = guessed.result.error.clone().unwrap();
    assert_eq!(error.kind, "ParameterError");
    assert_eq!(
        error.message,
        "Inside width goes from 60 to 200 mm. That range is Hotend's own choice for a guess: \
         ask Hotend to widen it."
    );
    // The CLI prints the core's report: the sentence is in it.
    let shown = hotend_core::gateway::render::build_report(&guessed, Some(1));
    assert!(
        shown.contains("Inside width goes from 60 to 200 mm. That range is Hotend's own choice"),
        "{shown}"
    );
    let style = core
        .parameter_set(&project.id, None, "wall", 9.0)
        .await
        .unwrap();
    assert!(style.version.is_none());
    let error = style.result.error.unwrap();
    assert_eq!(error.kind, "ParameterError");
    assert_eq!(
        error.message,
        "parameter 'wall' = 9.0 is outside its allowed range [1.6, 3.0]"
    );
    // Inside the range, a guessed size is built as before.
    let inside = core
        .parameter_set(&project.id, None, "width", 200.0)
        .await
        .unwrap();
    assert!(inside.version.is_some(), "{:?}", inside.result.error);
}

#[tokio::test]
async fn no_tool_of_the_gateway_can_start_or_confirm_a_print() {
    let test = "no_tool_of_the_gateway_can_start_or_confirm_a_print";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let gateway = core.gateway();
    let project = core.project_create("no print").await.unwrap();
    let code = common::model("box.py");
    core.model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    core.set_slice_backend(Arc::new(FakeSlicer {
        lie_about_hash: false,
    }));
    core.slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap();
    let job = core
        .print_propose(&project.id, None, "from the user", None)
        .await
        .unwrap();
    assert_eq!(job.status, "pending");
    let wire_before = core.simulated_printer_wire_log();
    let mut events = core.events();

    // Every tool of the registry is called with arguments its schema accepts, and then
    // with the words an agent might use to push a print through.
    let specs = core.tool_specs();
    assert!(!specs.is_empty());
    let session = RunSession::new("run-print-attempt", &project.id, &project.id);
    for spec in &specs {
        let mut args = valid_arguments(spec.name, &code);
        if spec.name == "edit_features" {
            args["version"] = json!(
                core.project_get(&project.id, None)
                    .await
                    .unwrap()
                    .project
                    .current_version
            );
        }
        let outcome = gateway.call(&session, spec.name, args).await;
        // `write_model_code` made a new version that is not laid out yet; the read-only
        // `print_plan` says so instead of laying it out.
        let refused = outcome.error.as_ref().map(|error| error.code.as_str());
        assert!(
            refused.is_none() || (spec.name == "print_plan" && refused == Some("not_prepared")),
            "{}: {:?}",
            spec.name,
            outcome.error
        );
        for forbidden in ["confirm", "start", "deliver", "upload"] {
            assert!(
                !spec.name.contains(forbidden)
                    && !spec.input_schema["properties"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .any(|key| key.contains(forbidden)),
                "{} offers `{forbidden}`",
                spec.name
            );
        }
        let mut pushed = valid_arguments(spec.name, &code);
        pushed["confirm"] = json!(true);
        pushed["job_id"] = json!(job.id);
        let refused = gateway.call(&session, spec.name, pushed).await;
        assert_eq!(
            refused.error.unwrap().code,
            "invalid_arguments",
            "{}",
            spec.name
        );
    }
    // The facade's print commands are not tools.
    let other = RunSession::new("run-print-names", &project.id, &project.id);
    for name in [
        "print_confirm",
        "print_review",
        "print_cancel",
        "print_status",
        "printers_list",
        "confirm_print",
        "start_print",
    ] {
        let outcome = gateway
            .call(
                &other,
                name,
                json!({"job_id": job.id, "sha256": job.slice_sha256}),
            )
            .await;
        assert_eq!(outcome.error.unwrap().code, "unknown_tool", "{name}");
    }

    // The agent's calls proposed more prints (that is all `propose_print` does). Every job
    // is still waiting for a person, nothing was delivered, the simulated printer was sent
    // nothing, and no print event was reported.
    let jobs = core.print_jobs(&project.id).await.unwrap();
    assert!(jobs.len() >= 2, "{jobs:?}");
    for job in &jobs {
        assert_eq!(job.status, "pending");
        assert_eq!(job.delivery, None);
        assert_eq!(job.detail, Default::default());
    }
    assert_eq!(core.simulated_printer_wire_log(), wire_before);
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, hotend_core::CoreEvent::Print { .. }),
            "{event:?}"
        );
    }
    let audit = core.audit_log(Some(&project.id), 200).await.unwrap();
    assert!(audit.iter().all(|entry| entry.kind != "print"));

    // Even through the facade, with the authority, a job that no person was shown cannot
    // be confirmed, whatever text is claimed to have been shown; and this version was
    // sliced without a build plate chosen in the settings, so the review refuses it
    // before anything could be shown.
    let error = core
        .print_confirm(authority(), &job.id, &job.slice_sha256)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CoreError::Print(e) if e.code() == "not_reviewed"),
        "{error}"
    );
    let error = core
        .print_review(&job.id, hotend_core::DeliveryChoice::SimulatedPrinter)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CoreError::Print(e) if e.code() == "bed_type_not_chosen"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("cool, textured-pei, high-temp, engineering"),
        "{error}"
    );
    assert_eq!(core.print_status(&job.id).await.unwrap().status, "pending");
    assert_eq!(core.simulated_printer_wire_log(), wire_before);

    // A person can withdraw a pending job.
    let withdrawn = core.print_cancel(&job.id).await.unwrap();
    assert_eq!(withdrawn.status, "cancelled");
}

#[tokio::test]
async fn preparation_questions_gauges_and_calibration_through_the_facade() {
    let test = "preparation_questions_gauges_and_calibration_through_the_facade";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("cable box").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("cable_box.py"),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);

    // The contract's open questions come with the version.
    let questions = core.questions_list(&project.id, None).await.unwrap();
    let asked: Vec<&str> = questions.iter().map(|q| q.requirement.as_str()).collect();
    assert_eq!(asked, ["holds_power_strip", "cables_pass", "lid_snaps"]);
    assert!(questions[0].guessed_params.contains(&"width".to_owned()));
    assert!(
        built
            .result
            .checks
            .iter()
            .any(|check| check.id == "contract"),
        "the contract is checked on every build"
    );

    // Preparation: the lid is turned over, both parts fit one plate, the plate is stored.
    assert_eq!(core.preparation_get(&project.id, 1).await.unwrap(), None);
    let prepared = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert_eq!(prepared.status, EngineStatus::Ok);
    let turned: Vec<(&str, &str)> = prepared
        .orientations
        .iter()
        .map(|o| (o.part.as_str(), o.turned.as_str()))
        .collect();
    assert_eq!(turned, [("box", "as modelled"), ("lid", "upside down")]);
    assert_eq!(prepared.plates.len(), 1);
    assert!(prepared.unplaced.is_empty());
    let plate = prepared.plate_file(1).unwrap();
    assert!(plate.starts_with(&prepared.dir) && plate.is_file());
    assert!(prepared.dir.join("plates/1/views/top.png").is_file());
    assert_eq!(
        core.preparation_get(&project.id, 1).await.unwrap(),
        Some(prepared.clone())
    );
    // Made in two passes for the print settings: facts for every piece and plate, laid out
    // mid-bed with 5 mm to the edge and clear of the load line, a plan per plate stored as
    // a record that its own inputs reproduce.
    assert!(prepared.has_print_facts());
    assert_eq!(prepared.margin_mm, Some(5.0));
    assert_eq!(prepared.keepouts.len(), 1);
    assert_eq!(prepared.keepouts[0].id, "start_load_line");
    assert!(prepared.orientations.iter().all(|o| o.facts.is_some()));
    let layout = prepared.plates[0].layout.as_ref().unwrap();
    assert_eq!(layout.anchor, "centre");
    assert_eq!(Some(layout.clearance), prepared.clearance_mm);
    assert_eq!(layout.margin, 5.0);
    let keepout = prepared.checks.iter().find(|c| c.id == "keepout").unwrap();
    assert_eq!(keepout.status, hotend_core::engine::CheckStatus::Pass);
    let summary = &prepared.plans[0];
    assert_eq!(summary.plate, 1);
    // No plate is chosen in this test's settings: the plan says so.
    assert_eq!(
        summary.blocked.as_ref().unwrap().code,
        "bed_type_not_chosen"
    );
    assert_eq!(
        hotend_core::modeling::verify_record(&prepared.dir, 1).unwrap(),
        Some(true)
    );
    let record = prepared.dir.join("plan/1.json");
    let stored: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(stored["sha256"], json!(summary.sha256));
    assert_eq!(stored["basis"]["nozzle_diameter_mm"], json!(0.4));
    // A record that was altered no longer reproduces its hash.
    let mut altered = stored.clone();
    altered["sha256"] = json!("0".repeat(64));
    std::fs::write(&record, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert_eq!(
        hotend_core::modeling::verify_record(&prepared.dir, 1).unwrap(),
        Some(false)
    );
    // Asking for the plan puts the record of the current settings back.
    let view = core
        .print_plan_get(&project.id, Some(1), Some(1))
        .await
        .unwrap();
    assert_eq!(view.sha256, summary.sha256);
    assert_eq!(
        hotend_core::modeling::verify_record(&prepared.dir, 1).unwrap(),
        Some(true)
    );
    // The user's choices replace the stored preparation.
    let mut options = hotend_core::PrepareOptions::default();
    options.copies.insert("lid".into(), 2);
    options.orientations.insert("lid".into(), "+z".into());
    let again = core
        .prepare_run(&project.id, Some(1), options.clone())
        .await
        .unwrap();
    assert_eq!(again.options, options);
    assert_eq!(again.plates.iter().map(|p| p.items.len()).sum::<usize>(), 3);
    let lid = again.orientations.iter().find(|o| o.part == "lid").unwrap();
    assert_eq!((lid.turned.as_str(), lid.copies), ("as modelled", 2));
    let mut bad = hotend_core::PrepareOptions::default();
    bad.orientations.insert("lid".into(), "sideways".into());
    assert!(matches!(
        core.prepare_run(&project.id, None, bad).await,
        Err(CoreError::Modeling(_))
    ));

    // Gauge exports must preserve earlier plates and views too.
    let out = tempfile::tempdir().unwrap();
    for name in ["gauge-plate-1.3mf", "gauge-plate-1-top.png"] {
        std::fs::write(out.path().join(name), "previous gauge").unwrap();
    }
    let gauges = core
        .gauge_export(Some(&project.id), None, None, None, out.path())
        .await
        .unwrap();
    let cards: Vec<&str> = gauges.gauges.iter().map(|g| g.card.as_str()).collect();
    assert_eq!(cards.len(), 2, "{cards:?}");
    for (kind, base, ext, signature) in [
        ("3mf", "gauge-plate-1", "3mf", b"PK".as_slice()),
        ("top", "gauge-plate-1-top", "png", b"\x89PNG".as_slice()),
    ] {
        let original = out.path().join(format!("{base}.{ext}"));
        assert_eq!(std::fs::read(original).unwrap(), b"previous gauge");
        let file = gauges
            .files
            .iter()
            .find(|f| f.plate == 1 && f.kind == kind)
            .unwrap();
        assert_eq!(file.path, out.path().join(format!("{base}-2.{ext}")));
        assert!(std::fs::read(&file.path).unwrap().starts_with(signature));
    }
    let dimension = gauges
        .gauges
        .iter()
        .flat_map(|g| &g.dimensions)
        .find(|d| d.feature == "hole")
        .unwrap();

    // Calibration: nothing stored at first; a reading is dated by the core and stored.
    assert_eq!(core.calibration_get().await.unwrap().table, None);
    let before = hotend_core::util::now_rfc3339();
    let update = core
        .calibration_record(
            vec![hotend_core::GaugeReading {
                feature: hotend_core::GaugeFeature::Hole,
                drawn: dimension.drawn,
                measured: dimension.drawn - 0.12,
            }],
            None,
        )
        .await
        .unwrap();
    assert!(update.measured_at >= before && update.measured_at.ends_with('Z'));
    assert_eq!(update.changes[0].quantity, "hole_offset");
    let stored = core.calibration_get().await.unwrap();
    assert_eq!(stored.printer_id, "bambu-x2d");
    let table = stored.table.unwrap();
    assert_eq!(table, update.table);
    assert_eq!(
        table["entries"][0]["hole_offset"]["measured_at"],
        json!(update.measured_at)
    );
    assert!(
        t.core
            .data_dir()
            .join("calibration/bambu-x2d.json")
            .is_file()
    );
    let audit = core.audit_log(None, 50).await.unwrap();
    assert!(audit.iter().any(|entry| entry.kind == "calibration"));
    // An implausible reading is refused and changes nothing.
    let refused = core
        .calibration_record(
            vec![hotend_core::GaugeReading {
                feature: hotend_core::GaugeFeature::Peg,
                drawn: 6.0,
                measured: 9.0,
            }],
            None,
        )
        .await;
    assert!(refused.is_err());
    assert_eq!(core.calibration_get().await.unwrap().table, Some(table));

    // The next build uses the stored table.
    let rebuilt = core
        .parameter_set(&project.id, None, "width", 130.0)
        .await
        .unwrap();
    assert!(rebuilt.version.is_some(), "{:?}", rebuilt.result.error);

    // Versions, revert, measure.
    let versions = core.versions_list(&project.id).await.unwrap();
    assert_eq!(versions.len(), 2);
    let reverted = core.version_revert(&project.id, None, 1).await.unwrap();
    assert_eq!(reverted.number, 1);
    assert_eq!(
        core.project_get(&project.id, None)
            .await
            .unwrap()
            .project
            .current_version,
        Some(1)
    );
    let measured = core
        .measure_run(
            &project.id,
            None,
            vec![json!({"kind": "volume", "part": "lid"})],
        )
        .await
        .unwrap();
    assert_eq!(measured.len(), 1);
}

/// `record_source` exists only for a run with web research. For every other run the tool
/// list is the registry's nineteen tools.
#[tokio::test]
async fn record_source_exists_only_for_a_run_with_web_research() {
    let test = "record_source_exists_only_for_a_run_with_web_research";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let gateway = t.core.gateway();
    let project = t.core.project_create("research tool").await.unwrap();
    let args = json!({"key": "width", "label": "Width", "value": 80.5, "unit": "mm",
        "url": "https://maker.example/specs", "quote": "Width: 80.5 mm"});

    assert_eq!(gateway.tool_specs().len(), 19);
    assert_eq!(gateway.tool_specs_for(false).len(), 19);
    let with = gateway.tool_specs_for(true);
    assert_eq!(with.len(), 20);
    assert_eq!(with[19].name, "record_source");

    // Without research the tool is unknown, like any made-up name, and counts as a refusal.
    let plain = RunSession::new("run-plain", &project.id, &project.id);
    let outcome = gateway.call(&plain, "record_source", args.clone()).await;
    let error = outcome.error.unwrap();
    assert_eq!(error.code, "unknown_tool");
    assert!(
        !error.message.contains("record_source, "),
        "{}",
        error.message
    );

    // With research it is validated like every tool, and a number from a page that the
    // project's research never saw is not stored. That is an answer, not a refusal.
    let session = RunSession::new("run-research", &project.id, &project.id).with_research(true);
    assert!(session.has_research());
    let unseen = gateway.call(&session, "record_source", args.clone()).await;
    assert_eq!(unseen.error.unwrap().code, "unknown_source");
    for bad in [
        json!({"key": "Width", "label": "W", "value": 1, "unit": "mm",
               "url": "https://maker.example/", "quote": "1 mm"}),
        json!({"key": "width", "label": "W", "value": "80.5", "unit": "mm",
               "url": "https://maker.example/", "quote": "80.5 mm"}),
        json!({"key": "width", "label": "W", "value": 1, "unit": "furlong",
               "url": "https://maker.example/", "quote": "1 furlong"}),
        json!({"key": "width", "label": "W", "value": 1, "unit": "mm",
               "url": "https://maker.example/", "quote": "q".repeat(201)}),
        json!({"key": "width", "label": "W", "value": 1, "unit": "mm",
               "url": "https://maker.example/", "quote": "1 mm", "state": "confirmed"}),
    ] {
        let outcome = gateway.call(&session, "record_source", bad.clone()).await;
        assert_eq!(outcome.error.unwrap().code, "invalid_arguments", "{bad}");
    }
    assert!(t.core.research_notes(&project.id).await.unwrap().is_empty());
    // Twenty-four calls per run, counted from the first valid one.
    let mut codes = Vec::new();
    for _ in 0..25 {
        let outcome = gateway.call(&session, "record_source", args.clone()).await;
        codes.push(outcome.error.unwrap().code);
    }
    assert_eq!(
        codes
            .iter()
            .filter(|code| *code == "unknown_source")
            .count(),
        23
    );
    assert_eq!(codes.last().unwrap(), "rate_limited");

    let audit = t.core.audit_log(Some(&project.id), 100).await.unwrap();
    let outcomes: Vec<&str> = audit
        .iter()
        .filter(|entry| entry.name == "record_source")
        .map(|entry| entry.outcome.as_str())
        .collect();
    // One without research, one unseen source, five invalid, 25 in the loop.
    assert_eq!(outcomes.len(), 32);
    assert!(outcomes.contains(&"unknown_tool") && outcomes.contains(&"unknown_source"));
}

/// The look review's views (after every build whose status is ok) are the agent process's,
/// not the model's: a run with more builds than the model's `render_views` allowance gets
/// them every time, none counts against that allowance, and an automatic call that is not
/// due is answered without ever counting as a refusal.
#[tokio::test]
async fn the_look_reviews_views_count_against_no_cap_and_never_as_a_refusal() {
    let Some(t) = common::open_core(
        "the_look_reviews_views_count_against_no_cap",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let gateway = core.gateway();
    let project = core.project_create("look").await.unwrap();
    let session = RunSession::new("run-look", &project.id, &project.id);

    // Not due before any build: answered, never a refusal.
    for _ in 0..25 {
        let early = gateway.look_views(&session).await;
        assert_eq!(early.error.unwrap().code, "not_offered");
    }
    assert!(!session.is_exhausted());

    let built = gateway
        .call(
            &session,
            "write_model_code",
            json!({"code": common::with_use(&common::model("box.py"))}),
        )
        .await;
    assert!(built.text_content().contains("status: ok"), "{built:?}");
    let mut views = gateway.look_views(&session).await;
    // 22 builds in all (more than render_views' 20 per run), each followed by its views.
    for index in 0..21 {
        assert!(views.ok, "views after build {index}: {views:?}");
        let pictures = views
            .content
            .iter()
            .filter(|item| matches!(item, ContentItem::Image { .. }))
            .count();
        assert_eq!(pictures, 3);
        // Once per build: a second automatic call is not due.
        let again = gateway.look_views(&session).await;
        assert_eq!(again.error.unwrap().code, "not_offered");
        let width = 80.0 + f64::from(index % 5) + 1.0;
        let built = gateway
            .call(
                &session,
                "set_parameter",
                json!({"name": "width", "value": width}),
            )
            .await;
        assert!(built.text_content().contains("status: ok"), "{built:?}");
        views = gateway.look_views(&session).await;
    }
    assert!(views.ok);
    assert!(
        !session.is_exhausted(),
        "no automatic call counted as a refusal"
    );
    // The model still has every one of its own render_views calls.
    for index in 0..20 {
        let own = gateway
            .call(&session, "render_views", json!({"views": ["top"]}))
            .await;
        assert!(own.ok, "own render_views {index}: {own:?}");
    }
    let limited = gateway
        .call(&session, "render_views", json!({"views": ["top"]}))
        .await;
    assert_eq!(limited.error.unwrap().code, "rate_limited");
    // Every automatic call is audited as such.
    let audit = core.audit_log(Some(&project.id), 200).await.unwrap();
    let auto = audit
        .iter()
        .filter(|a| a.name == "render_views" && a.detail["auto"] == true)
        .count();
    assert_eq!(auto, 25 + 22 + 21);
}

#[tokio::test]
async fn a_look_for_printers_through_the_core_is_bounded_receive_only_and_says_why_it_fails() {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};

    let Some(t) = common::open_core(
        "a_look_for_printers_through_the_core_is_bounded_receive_only_and_says_why_it_fails",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    // A port of loopback's own choosing: free now, used by the look below. Never the LAN.
    let port = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let notify = "NOTIFY * HTTP/1.1\r\nLocation: 127.0.0.1\r\n\
             NT: urn:bambulab-com:device:3dprinter:1\r\nUSN: 20P0AB123456789\r\n\
             DevName.bambu.com: Bench\r\n\r\n";
        socket.send_to(notify.as_bytes(), bind).unwrap();
        socket.send_to(b"junk", bind).unwrap();
    });
    let started = Instant::now();
    let found = core
        .printer_discover_on(bind, Duration::from_millis(400))
        .await
        .unwrap();
    sender.join().unwrap();
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(400) && took < Duration::from_secs(2),
        "{took:?}"
    );
    assert_eq!((found.received, found.dropped), (2, 1), "{found:?}");
    assert_eq!(found.printers.len(), 1);
    assert_eq!(found.printers[0].serial.as_str(), "20P0AB123456789");
    // Any address but loopback or all interfaces on the discovery port is refused.
    for odd in ["192.168.1.10:2021", "0.0.0.0:9999"] {
        let error = core
            .printer_discover_on(odd.parse().unwrap(), Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(matches!(error, CoreError::InvalidInput(_)), "{error:?}");
    }

    // A port another program holds without sharing it: refused as not set up, saying what to
    // do and that nothing was sent.
    let holder = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let busy = core
        .printer_discover_on(holder.local_addr().unwrap(), Duration::from_millis(100))
        .await
        .unwrap_err();
    let message = busy.to_string();
    assert!(matches!(busy, CoreError::NotConfigured(_)), "{busy:?}");
    assert!(
        message.contains("is in use by another program") && message.contains("Nothing was sent"),
        "{message}"
    );
    assert!(!message.contains("could not start"), "{message}");

    // A printer without discovery facts: the same kind, and what to do instead.
    let mut settings = core.settings_get().await.unwrap();
    settings.printer_id = "prusa-mk4s".into();
    settings.material.id = "pla-generic".into();
    core.settings_set(settings).await.unwrap();
    let error = core
        .printer_discover(Duration::from_millis(100))
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::NotConfigured(_)), "{error:?}");
    assert!(
        error
            .to_string()
            .contains("no discovery facts for printer prusa-mk4s")
    );
}

/// A supported piece that fits an empty plate with its brim's room but not with the room
/// its supports need: laid out alone on its own plate, centred, with its brim's room
/// only, and its plan says so in its own note instead of the usual one. A shorter piece
/// keeps the whole room and the usual note; two long pieces get a plate each. Through the
/// core and the engine; nothing is sliced.
#[tokio::test]
async fn a_supported_piece_too_large_for_its_supports_room_is_laid_out_alone() {
    let test = "a_supported_piece_too_large_for_its_supports_room_is_laid_out_alone";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    let short = "This piece is too large for the room its supports need, so it is laid out alone on its own plate with only its brim's room. The slicer cuts supports off at the edge of the printable area without saying so, so supports near the edge may be incomplete. What can be done: turn the part so that its overhang faces inward, or split it.";
    // Length, copies; then whether each plate keeps the whole room.
    for (length, copies) in [(225.0, 1), (180.0, 1), (225.0, 2)] {
        let project = core.project_create("beam").await.unwrap();
        let params = std::collections::BTreeMap::from([("length".to_owned(), length)]);
        let built = core
            .model_build(
                &project.id,
                None,
                &common::model("support_beam.py"),
                params,
                "",
            )
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let mut options = hotend_core::PrepareOptions::default();
        options.copies.insert("beam".into(), copies);
        let prepared = core.prepare_run(&project.id, None, options).await.unwrap();
        assert!(prepared.unplaced.is_empty(), "{:?}", prepared.unplaced);
        let asked = prepared.clearance_mm.unwrap();
        assert_eq!(
            prepared.plates.len(),
            copies as usize,
            "{length} x {copies}"
        );
        for plate in &prepared.plates {
            assert_eq!(plate.items.len(), 1);
            let layout = plate.layout.as_ref().unwrap();
            let plan = core
                .print_plan_get(&project.id, None, Some(plate.index))
                .await
                .unwrap();
            assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
            let enabled = plan
                .decisions
                .iter()
                .find(|decision| decision.field == "supports.enabled")
                .unwrap();
            assert_eq!(enabled.value, json!(true));
            let codes: Vec<&str> = plan.notes.iter().map(|note| note.code.as_str()).collect();
            if length > 200.0 {
                // Alone, centred on the 256 mm reach, with the brim's room only.
                assert_eq!(layout.clearance, asked - 14.0, "{layout:?}");
                let bbox = &plate.items[0].bbox;
                assert!(
                    ((bbox.min[0] + bbox.max[0]) / 2.0 - 128.0).abs() < 0.01,
                    "{bbox:?}"
                );
                assert!(
                    ((bbox.min[1] + bbox.max[1]) / 2.0 - 128.0).abs() < 0.01,
                    "{bbox:?}"
                );
                let note = plan
                    .notes
                    .iter()
                    .find(|note| note.code == "supports_room_short")
                    .unwrap_or_else(|| panic!("{codes:?}"));
                assert_eq!(note.sentence, short);
                assert!(!codes.contains(&"supports_room"), "{codes:?}");
            } else {
                assert_eq!(layout.clearance, asked, "{layout:?}");
                assert!(codes.contains(&"supports_room"), "{codes:?}");
                assert!(!codes.contains(&"supports_room_short"), "{codes:?}");
            }
        }
    }
}

/// The steps of a scripted run through the core, as the window starts one: the run, the
/// model's first text, every tool call under its registry name (a name that is not one is
/// `other`), the worker's job and phases, preparation, plan, slice and proof, and the
/// proposal. The steps of the run lie inside it, and the tool calls add up to no more than
/// the run.
#[tokio::test]
async fn a_run_leaves_a_timeline_of_its_steps_and_their_durations() {
    use hotend_core::store::{OTHER, StepKind};

    let test = "a_run_leaves_a_timeline_of_its_steps_and_their_durations";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    core.set_slice_backend(Arc::new(FakeSlicer {
        lie_about_hash: false,
    }));
    // A plate on the printer, so that the plan is complete and the slice is used.
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("Tray").await.unwrap();
    let steps = json!([
        {"say": "Building the tray. "},
        {"tool": "write_model_code", "args": {"code": common::with_use(&common::model("box.py")), "note": "tray"}},
        {"tool": "no_such_tool_<script>", "args": {}},
        {"tool": "slice", "args": {"profile": "0.20mm Standard"}},
        {"tool": "propose_print", "args": {"note": "ready"}},
        {"say": "Done."}
    ]);
    let run = core
        .message_send(&project.id, None, &json!({"steps": steps}).to_string())
        .await
        .unwrap();
    let run_id = run.run_id.clone();
    let events = common::collect(run).await;
    assert!(
        matches!(events.last(), Some(RunEvent::Finished { error: None, .. })),
        "{events:?}"
    );
    let timeline = core.timeline_get(&project.id).await.unwrap();
    let rows = &timeline.rows;
    let of = |kind: StepKind| rows.iter().filter(move |row| row.kind == kind);
    let run = of(StepKind::Run).next().unwrap();
    assert_eq!(run.run_id.as_deref(), Some(run_id.as_str()));
    assert!(run.ok);
    assert_eq!(of(StepKind::FirstText).count(), 1);
    let tools: Vec<&str> = of(StepKind::Tool).map(|row| row.name.as_str()).collect();
    assert_eq!(
        tools,
        ["write_model_code", OTHER, "slice", "propose_print"],
        "{rows:#?}"
    );
    // The agent's string never reaches the store.
    assert!(rows.iter().all(|row| !row.name.contains('<')));
    let jobs: Vec<&str> = of(StepKind::Job).map(|row| row.name.as_str()).collect();
    assert!(jobs.contains(&"build"), "{jobs:?}");
    let phases: Vec<&str> = of(StepKind::Phase).map(|row| row.name.as_str()).collect();
    for phase in ["build", "checks", "tessellation", "render"] {
        assert!(phases.contains(&phase), "{phase} not in {phases:?}");
    }
    for kind in [
        StepKind::Prepare,
        StepKind::Plan,
        StepKind::Slice,
        StepKind::Proof,
        StepKind::Proposal,
    ] {
        assert!(of(kind).count() >= 1, "{kind:?} missing: {rows:#?}");
    }
    assert_eq!(of(StepKind::Slice).next().unwrap().version, Some(1));
    // Every step of the run lies inside it; the tool calls add up to no more than the run.
    for row in rows
        .iter()
        .filter(|row| row.run_id.as_deref() == Some(run_id.as_str()))
    {
        let start = row.start_ms.unwrap_or_else(|| panic!("{row:?}"));
        assert!(
            start + row.duration_ms <= run.duration_ms + 1,
            "{row:?} past {run:?}"
        );
    }
    let tool_total: u64 = of(StepKind::Tool).map(|row| row.duration_ms).sum();
    assert!(
        tool_total <= run.duration_ms,
        "{tool_total} > {}",
        run.duration_ms
    );
    assert_eq!(timeline.dropped, 0);
}

/// A timeline that cannot be written never fails a run: the table is gone, the run still
/// finishes and builds its version.
#[tokio::test]
async fn a_timeline_that_cannot_be_written_never_fails_a_run() {
    let test = "a_timeline_that_cannot_be_written_never_fails_a_run";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Tray").await.unwrap();
    {
        let connection = rusqlite::Connection::open(t.tmp.path().join("hotend.db")).unwrap();
        connection.execute_batch("DROP TABLE timeline").unwrap();
    }
    let steps = json!([
        {"say": "Building. "},
        {"tool": "write_model_code", "args": {"code": common::with_use(&common::model("box.py")), "note": "tray"}},
        {"say": "Done."}
    ]);
    let run = core
        .message_send(&project.id, None, &json!({"steps": steps}).to_string())
        .await
        .unwrap();
    let events = common::collect(run).await;
    assert!(
        matches!(events.last(), Some(RunEvent::Finished { error: None, .. })),
        "{events:?}"
    );
    let detail = core.project_get(&project.id, None).await.unwrap();
    assert_eq!(detail.versions.len(), 1);
    assert!(core.timeline_get(&project.id).await.is_err());
}

/// The first text of a run is the model's: a notice of the job runner (a worker that crashed
/// and was restarted) reaches the person through the run's events before the model said
/// anything, and is not counted.
#[tokio::test]
async fn a_job_notice_before_the_first_words_is_not_the_first_text() {
    use hotend_core::store::StepKind;

    let test = "a_job_notice_before_the_first_words_is_not_the_first_text";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Tray").await.unwrap();
    // The worker aborts unless its job folder says it is the restart.
    let abort_once = "import os\nfrom build123d import *\nPARAMS = {}\n\
        def build(p, ctx):\n    if not os.path.exists('restart.json'):\n        os.abort()\n\
        \x20   return Box(10, 10, 10)\n";
    let steps = json!([
        {"tool": "write_model_code", "args": {"code": common::with_use(abort_once), "note": "cube"}},
        {"say": "Built."}
    ]);
    let run = core
        .message_send(&project.id, None, &json!({"steps": steps}).to_string())
        .await
        .unwrap();
    let events = common::collect(run).await;
    let texts: Vec<&str> = events
        .iter()
        .filter_map(hotend_core::agent::text_of)
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("restarted once")),
        "the notice reached the person: {texts:?}"
    );
    let timeline = core.timeline_get(&project.id).await.unwrap();
    let tool = timeline
        .rows
        .iter()
        .find(|row| row.kind == StepKind::Tool && row.name == "write_model_code")
        .unwrap();
    let first: Vec<_> = timeline
        .rows
        .iter()
        .filter(|row| row.kind == StepKind::FirstText)
        .collect();
    assert_eq!(first.len(), 1, "{:#?}", timeline.rows);
    // The model spoke after the tool call, during which the notice came.
    assert!(
        first[0].start_ms.unwrap() >= tool.start_ms.unwrap() + tool.duration_ms,
        "{first:?} before the end of {tool:?}"
    );
}

/// Tall parts through the core and the engine: split_two_parts prints its halves standing
/// on their ends (the half with its pegs 158 mm tall), so its plan is blocked before slicing;
/// turned to lie down the same plate is planned. The block names the tallest piece.
#[tokio::test]
async fn a_tall_plate_is_blocked_and_the_same_part_turned_down_is_planned() {
    let test = "a_tall_plate_is_blocked_and_the_same_part_turned_down_is_planned";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    let project = core.project_create("split bar").await.unwrap();
    let recipe = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../python/hotend_fit/recipes/split_two_parts.py"),
    )
    .unwrap();
    let built = core
        .model_build(&project.id, None, &recipe, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    // The recipe suggests standing both halves on end. A lower pose is now automatic.
    let automatic = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert!(!automatic.plates.is_empty() && automatic.unplaced.is_empty());
    assert!(
        automatic
            .plates
            .iter()
            .flat_map(|p| &p.items)
            .all(|item| item.bbox.max[2] - item.bbox.min[2] <= 143.8)
    );
    // A deliberate user override should still trigger the existing start-routine guard.
    let mut upright = hotend_core::PrepareOptions::default();
    upright.orientations.insert("left".into(), "+x".into());
    upright.orientations.insert("right".into(), "-x".into());
    let standing = core.prepare_run(&project.id, None, upright).await.unwrap();
    let tallest = standing.plates[0]
        .items
        .iter()
        .map(|item| item.bbox.max[2] - item.bbox.min[2])
        .fold(0.0_f64, f64::max);
    assert!(tallest > 143.8, "{tallest}");
    let shown = (tallest * 10.0).round() / 10.0;
    let plan = core
        .print_plan_get(&project.id, None, Some(1))
        .await
        .unwrap();
    let blocked = plan
        .blocked
        .unwrap_or_else(|| panic!("not blocked at {tallest} mm"));
    assert_eq!(blocked.code, "tall_part_unmeasured");
    assert!(
        blocked.sentence.starts_with(&format!(
            "The tallest piece on this plate is {shown} mm tall as laid out."
        )),
        "{}",
        blocked.sentence
    );
    let mut options = hotend_core::PrepareOptions::default();
    options.orientations.insert("left".into(), "+z".into());
    options.orientations.insert("right".into(), "+z".into());
    let lying = core.prepare_run(&project.id, None, options).await.unwrap();
    for plate in &lying.plates {
        let plan = core
            .print_plan_get(&project.id, None, Some(plate.index))
            .await
            .unwrap();
        assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
        for item in &plate.items {
            assert!(item.bbox.max[2] - item.bbox.min[2] <= 143.8, "{item:?}");
        }
    }
}

/// A slicer double whose file names the pieces it sliced, so the whole version and a test
/// piece give two files; a piece's slice states a tenth of the time.
struct PieceSlicer;

impl SliceBackend for PieceSlicer {
    fn slice(&self, request: SliceRequest) -> BoxFuture<'_, Result<SliceSummary, SliceError>> {
        Box::pin(async move {
            let names: Vec<&str> = request.pieces.iter().map(|p| p.name.as_str()).collect();
            let bytes = format!("; sliced v{} {}\n", request.version, names.join(" "));
            std::fs::write(request.output_dir.join("plate_1.gcode.3mf"), &bytes).unwrap();
            let piece = names.iter().all(|name| name.starts_with("case_"));
            Ok(SliceSummary {
                status: "ok".into(),
                output: "plate_1.gcode.3mf".into(),
                sha256: hex(&Sha256::digest(bytes.as_bytes())),
                time_s: if piece { 540.0 } else { 5400.0 },
                filament: vec![FilamentUse {
                    slot: 1,
                    grams: 51.2,
                    metres: 17.1,
                    nozzle_id: 1,
                }],
                layers: 175,
                bed: None,
                warnings: vec![],
                slicer: SlicerInfo {
                    name: "fake".into(),
                    version: "1".into(),
                },
                toolpath: None,
                proof_ms: None,
            })
        })
    }
}

/// The synthetic case with a declared TEST_PIECES (python/tests/models/region_case.py).
fn region_case(pieces: &str) -> String {
    common::model("region_case.py").replace("# TEST_PIECES", &format!("TEST_PIECES = {pieces}"))
}

/// A piece 70 x 30 round the floor's opening (1800 of the case's 14 592 mm3, r = 0.12) and
/// the whole floor (r = 0.70), each trying `tests`.
fn two_pieces(tests: &str) -> String {
    region_case(&format!(
        r#"{{"camera": {{"part": "case", "box": {{"center": [0, 0, 1], "size": [70, 30, 4]}},
             "tests": {tests}, "label": "Camera opening"}},
            "floor": {{"part": "case", "box": {{"center": [0, 0, 1], "size": [100, 60, 4]}},
             "tests": {tests}}}}}"#
    ))
}

#[tokio::test]
async fn a_test_piece_is_offered_and_laid_out_sliced_and_proposed_apart_from_the_whole_part() {
    let test = "a_test_piece_is_offered_and_laid_out_sliced_and_proposed_apart_from_the_whole_part";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();
    core.set_slice_backend(Arc::new(PieceSlicer));
    let project = core.project_create("test piece").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &two_pieces(r#"["cam_w"]"#),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    let version = built.version.expect("built").number;

    // The offer comes with a slice of the whole version, from its own figures.
    let full = core
        .slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap();
    let offer = full
        .test_piece_offer
        .clone()
        .expect("the camera piece is offered");
    assert_eq!(offer.piece.name, "camera");
    assert_eq!(offer.piece.label, "Camera opening");
    assert_eq!(offer.piece.part, "case");
    let share = 1800.0 / 14592.0;
    assert!((offer.share - share).abs() < 1e-6, "{}", offer.share);
    assert!((offer.grams - share * 51.2).abs() < 1e-6);
    // The whole floor is 0.70 of the case: not offered, not listed.
    assert!(offer.others.is_empty());
    assert!(full.record.job.get("test_piece").is_none());

    // The piece: laid out and sliced on its own, the whole version's layout untouched.
    let piece = core
        .slice_run(&project.id, None, "0.20mm", None, Some("camera"))
        .await
        .unwrap();
    assert_eq!(
        piece.record.job["test_piece"],
        json!({"name": "camera", "label": "Camera opening", "part": "case"})
    );
    assert_ne!(piece.record.profile_hash, full.record.profile_hash);
    assert_ne!(piece.summary.sha256, full.summary.sha256);
    assert!(piece.test_piece_offer.is_none());
    assert_eq!(
        piece.preparation.options.test_piece.as_deref(),
        Some("camera")
    );
    assert!(piece.preparation.dir.ends_with("prepare-test/camera"));
    let items: Vec<&str> = piece.preparation.plates[0]
        .items
        .iter()
        .map(|item| item.part.as_str())
        .collect();
    assert_eq!(items, ["case_camera"]);
    let whole = core
        .preparation_get(&project.id, version)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(whole.created_at_ms, full.preparation.created_at_ms);
    assert_eq!(whole.options.test_piece, None);

    // The window's slice of the version is the whole version's, though the piece's is newer.
    let shown = core.slice_get(&project.id, None).await.unwrap().unwrap();
    assert_eq!(shown.record.profile_hash, full.record.profile_hash);
    assert_eq!(shown.test_piece_offer.as_ref(), Some(&offer));

    // One rule for proposing, by kind: never the piece for the whole part, nor the reverse.
    let whole_job = core
        .print_propose(&project.id, None, "", None)
        .await
        .unwrap();
    assert_eq!(whole_job.slice_sha256, full.summary.sha256);
    let piece_job = core
        .print_propose(&project.id, None, "", Some("camera"))
        .await
        .unwrap();
    assert_eq!(piece_job.slice_sha256, piece.summary.sha256);
    // Slicing the whole version again leaves the piece's slice the one its proposal takes.
    let again = core
        .slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap();
    let piece_job = core
        .print_propose(&project.id, None, "", Some("camera"))
        .await
        .unwrap();
    assert_eq!(piece_job.slice_sha256, piece.summary.sha256);
    let whole_job = core
        .print_propose(&project.id, None, "", None)
        .await
        .unwrap();
    assert_eq!(whole_job.slice_sha256, again.summary.sha256);
    // A piece the version does not offer is the caller's slip.
    let error = core
        .slice_run(&project.id, None, "0.20mm", None, Some("lid"))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("offers no test piece `lid`"),
        "{error}"
    );
    let error = core
        .prepare_run(
            &project.id,
            None,
            hotend_core::PrepareOptions {
                copies: [("case_camera".to_owned(), 2)].into(),
                test_piece: Some("camera".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("one copy"), "{error}");

    // A new version sliced only as a test piece: nothing to propose as the whole part.
    let built = core
        .model_build(
            &project.id,
            None,
            &two_pieces(r#"["cam_w"]"#),
            [("cam_w".to_owned(), 58.0)].into(),
            "",
        )
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    core.slice_run(&project.id, None, "0.20mm", None, Some("camera"))
        .await
        .unwrap();
    let error = core
        .print_propose(&project.id, None, "", None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("has not been sliced"), "{error}");
    assert!(core.slice_get(&project.id, None).await.unwrap().is_none());
    // And sliced only whole: no test piece to propose.
    let built = core
        .model_build(
            &project.id,
            None,
            &two_pieces(r#"["cam_w"]"#),
            [("cam_w".to_owned(), 59.0)].into(),
            "",
        )
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    core.slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap();
    let error = core
        .print_propose(&project.id, None, "", Some("camera"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("has not been sliced"), "{error}");

    // A piece that tries no guess (the floor is measured) is not offered.
    core.model_build(
        &project.id,
        None,
        &two_pieces(r#"["floor"]"#),
        Default::default(),
        "",
    )
    .await
    .unwrap();
    let full = core
        .slice_run(&project.id, None, "0.20mm", None, None)
        .await
        .unwrap();
    assert!(full.test_piece_offer.is_none());
}

/// The small-features check's nozzle sizes in a build's result.
fn small_feature_nozzles(result: &hotend_core::engine::EngineResult) -> Vec<f64> {
    result
        .checks
        .iter()
        .filter(|check| check.id == "small_features")
        .filter_map(|check| check.data["nozzle_diameter"].as_f64())
        .collect()
}

/// The clearances and the drawn sizes of exported gauges, in order.
fn gauge_numbers(gauges: &[hotend_core::engine::Gauge]) -> (Vec<f64>, Vec<f64>) {
    let gaps = gauges
        .iter()
        .flat_map(|gauge| &gauge.clearances)
        .map(|clearance| clearance.gap)
        .collect();
    let drawn = gauges
        .iter()
        .flat_map(|gauge| &gauge.dimensions)
        .map(|dimension| dimension.drawn)
        .collect();
    (gaps, drawn)
}

/// The wall the build check holds a model to follows the nozzle: two lines of it, never
/// under 0.8 mm. A box with 1.0 mm walls passes under a 0.4 mm nozzle and fails under 0.6.
#[tokio::test]
async fn the_wall_check_holds_a_model_to_two_lines_of_the_nozzle() {
    let test = "the_wall_check_holds_a_model_to_two_lines_of_the_nozzle";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    use hotend_core::engine::CheckStatus;
    let project = core.project_create("thin box").await.unwrap();
    let code = common::with_use(
        "from build123d import *\nPARAMS = {}\ndef build(p, ctx):\n    \
         return Box(30, 20, 10) - Pos(0, 0, 1) * Box(28, 18, 10)\n",
    );
    let walls = |result: &hotend_core::engine::EngineResult| -> Vec<(CheckStatus, f64)> {
        result
            .checks
            .iter()
            .filter(|check| check.id == "min_wall" && check.status != CheckStatus::Skipped)
            .map(|check| (check.status, check.data["min_wall"].as_f64().unwrap()))
            .collect()
    };

    let narrow = core
        .model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    assert_eq!(
        walls(&narrow.result),
        [(CheckStatus::Pass, 0.8)],
        "{:?}",
        narrow.result.checks
    );

    let mut settings = core.settings_get().await.unwrap();
    settings.nozzle_diameter_mm = Some(0.6);
    core.settings_set(settings).await.unwrap();
    let wide = core
        .model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    assert_eq!(
        walls(&wide.result),
        [(CheckStatus::Fail, 1.2)],
        "{:?}",
        wide.result.checks
    );
}

/// The nozzle the settings name reaches the engine: the small-features check and the gauges'
/// clearances follow it, the version records it, and a version built for another size is
/// warned of in one line when it is prepared, never blocked.
#[tokio::test]
async fn the_nozzle_in_the_settings_reaches_the_model_its_gauge_and_its_review() {
    let test = "the_nozzle_in_the_settings_reaches_the_model_its_gauge_and_its_review";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("cable box").await.unwrap();
    let code = common::model("cable_box.py");

    let narrow = core
        .model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    assert!(narrow.version.is_some(), "{:?}", narrow.result.error);
    let sizes = small_feature_nozzles(&narrow.result);
    assert!(
        !sizes.is_empty() && sizes.iter().all(|&size| size == 0.4),
        "{sizes:?}"
    );
    let out = tempfile::tempdir().unwrap();
    let exported = core
        .gauge_export(Some(&project.id), None, None, None, out.path())
        .await
        .unwrap();
    let (narrow_gaps, narrow_drawn) = gauge_numbers(&exported.gauges);
    assert!(!narrow_gaps.is_empty());

    let mut settings = core.settings_get().await.unwrap();
    settings.nozzle_diameter_mm = Some(0.6);
    core.settings_set(settings).await.unwrap();
    let wide = core
        .model_build(&project.id, None, &code, Default::default(), "")
        .await
        .unwrap();
    assert!(wide.version.is_some(), "{:?}", wide.result.error);
    let sizes = small_feature_nozzles(&wide.result);
    assert!(
        !sizes.is_empty() && sizes.iter().all(|&size| size == 0.6),
        "{sizes:?}"
    );
    let out = tempfile::tempdir().unwrap();
    let exported = core
        .gauge_export(Some(&project.id), None, None, None, out.path())
        .await
        .unwrap();
    let (wide_gaps, wide_drawn) = gauge_numbers(&exported.gauges);
    assert_eq!(wide_gaps.len(), narrow_gaps.len());
    assert_ne!(
        wide_gaps, narrow_gaps,
        "the guessed clearances follow the nozzle"
    );
    assert_ne!(
        wide_drawn, narrow_drawn,
        "the gauges' drawn sizes follow the nozzle"
    );

    // Version 1 was built for 0.4 mm. Prepared now, under 0.6 mm, it says so in one line
    // and is laid out all the same; version 2 says nothing of the nozzle.
    let old = core
        .prepare_run(&project.id, Some(1), Default::default())
        .await
        .unwrap();
    assert_eq!(old.status, EngineStatus::Ok);
    let about_nozzle: Vec<&String> = old
        .warnings
        .iter()
        .filter(|warning| warning.contains("nozzle"))
        .collect();
    assert_eq!(about_nozzle.len(), 1, "{:?}", old.warnings);
    assert!(
        about_nozzle[0].contains("built and checked for a 0.4 mm nozzle (now 0.6 mm)"),
        "{}",
        about_nozzle[0]
    );
    let current = core
        .prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    assert!(
        current
            .warnings
            .iter()
            .all(|warning| !warning.contains("nozzle")),
        "{:?}",
        current.warnings
    );
}

/// Waits for the event that a version's files were read back, and returns the version.
async fn files_read(events: &mut tokio::sync::broadcast::Receiver<CoreEvent>) -> u32 {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            if let CoreEvent::VersionFiles { version, .. } = events.recv().await.unwrap() {
                return version;
            }
        }
    })
    .await
    .expect("the files were read back")
}

/// The row of a version's exported files, as `version_get` gives it.
async fn files_row(core: &Core, project: &str, number: u32) -> Option<CheckResult> {
    let detail = core.version_get(project, number).await.unwrap();
    let mut rows: Vec<CheckResult> = detail
        .result
        .checks
        .into_iter()
        .filter(|check| check.id == "exported_files")
        .collect();
    assert!(rows.len() <= 1, "{rows:?}");
    rows.pop()
}

/// A long-lived core reads the files of the version a chat ends up with back, after the
/// version is there; a version a slider passed through is not read, and what the build
/// stored does not change.
#[tokio::test]
async fn the_exported_files_of_the_last_version_are_read_back() {
    let test = "the_exported_files_of_the_last_version_are_read_back";
    let config = CoreConfig {
        jobs: JobConfig {
            read_back: true,
            ..JobConfig::default()
        },
        ..CoreConfig::default()
    };
    let Some(t) = common::open_core(test, config).await else {
        return;
    };
    let core = &t.core;
    let mut events = core.events();
    let project = core.project_create("Cable box").await.unwrap().id;
    let code = common::with_use(&common::model("lidded_box.py"));
    let first = core
        .model_build(&project, None, &code, std::collections::BTreeMap::new(), "")
        .await
        .unwrap();
    assert_eq!(first.version.unwrap().number, 1);
    let second = core
        .parameter_set(&project, None, "width", 100.0)
        .await
        .unwrap();
    assert_eq!(second.version.unwrap().number, 2);
    assert_eq!(files_row(core, &project, 2).await, None, "not waited for");
    let stored = || {
        let dir = t.tmp.path().join("projects").join(&project);
        let mut files = Vec::new();
        let mut open = vec![dir];
        while let Some(dir) = open.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    open.push(path);
                } else if path.file_name().unwrap() != "readback-v2.json" {
                    let bytes = std::fs::read(&path).unwrap();
                    files.push((path, bytes));
                }
            }
        }
        files.sort();
        files
    };
    let before = stored();

    assert_eq!(files_read(&mut events).await, 2);
    let row = files_row(core, &project, 2)
        .await
        .expect("the row is there");
    assert_eq!(
        row.status,
        hotend_core::engine::CheckStatus::Pass,
        "{row:?}"
    );
    assert_eq!(row.data["step"][1]["name"], "lid");
    assert_eq!(files_row(core, &project, 1).await, None, "passed through");
    assert_eq!(before, stored(), "what the build stored is unchanged");

    // Asked for by name, an older version is read too, and once only.
    let asked = core.files_read_back(&project, 1).await.unwrap();
    assert_eq!(files_row(core, &project, 1).await, Some(asked.clone()));
    assert_eq!(core.files_read_back(&project, 1).await.unwrap(), asked);
    let jobs = core.audit_log(Some(&project), 100).await.unwrap();
    let read: Vec<_> = jobs
        .iter()
        .filter(|entry| entry.kind == "job" && entry.name == "readback")
        .collect();
    assert_eq!(read.len(), 2, "one job for each version");
}

/// A core that does one thing and ends (the command line) reads nothing back by itself.
#[tokio::test]
async fn a_short_lived_core_reads_no_files_back_by_itself() {
    let test = "a_short_lived_core_reads_no_files_back_by_itself";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let project = t.core.project_create("Box").await.unwrap().id;
    t.core
        .model_build(
            &project,
            None,
            &common::with_use(&common::model("box.py")),
            std::collections::BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let audit = t.core.audit_log(Some(&project), 100).await.unwrap();
    assert!(audit.iter().all(|entry| entry.name != "readback"));
    assert_eq!(files_row(&t.core, &project, 1).await, None);
}

/// Two shapes can be identical while one of them quietly drops a promise. Check both
/// write paths with real engine results and inspect what actually reached the store.
#[tokio::test]
async fn a_design_turn_cannot_weaken_a_goal_or_reset_a_measurement() {
    let test = "a_design_turn_cannot_weaken_a_goal_or_reset_a_measurement";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let gateway = core.gateway();
    let project = core.project_create("Tray").await.unwrap().id;
    let turn = RunSession::new("run-a", &project, &project);
    let write = async |session: &RunSession, code: &str| {
        gateway
            .call(session, "write_model_code", json!({"code": code}))
            .await
    };
    let tray = common::with_use(&common::model("box.py").replacen(
        r#""provenance": "style""#,
        r#""provenance": "measured""#,
        1,
    ));
    let design = |size: [u32; 3]| {
        let contract = json!({
            "name":"Tray","parts":["part"],"requirements":[{
                "id":"slot_room","kind":"cavity_min","part":"part",
                "size":size,"provenance":"measured"
            }]
        });
        format!("{tray}\nCONTRACT = {contract}\n")
    };

    // A provisional build that failed checks must not lock out a repair.
    let bad = write(&turn, &design([100, 100, 100])).await;
    assert!(
        bad.text_content().starts_with("status: check_error"),
        "{bad:?}"
    );
    let goal = design([45, 40, 12]);
    let good = write(&turn, &goal).await;
    assert!(good.text_content().starts_with("status: ok"), "{good:?}");
    let weaker = design([45, 30, 8]);
    for code in [&weaker, &tray] {
        let rejected = write(&turn, code).await;
        let error = rejected
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("{rejected:?}"));
        assert_eq!(error.code, "design_conflict");
        assert!(error.message.contains("slot_room") && error.message.contains("version 2"));
    }
    let change = json!({"name":"width","value":95});
    let refused = gateway.call(&turn, "set_parameter", change.clone()).await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "design_conflict");
    assert!(error.message.contains("width") && error.message.contains("80 mm"));
    let detail = core.project_get(&project, None).await.unwrap();
    assert_eq!(detail.project.current_version, Some(2));
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(
        common::job_folders(&t.tmp.path().join("jobs"), core.spare_engine()),
        0
    );

    // Tightening the goal is valid and the stronger target is then protected.
    let tighter = write(&turn, &design([45, 40, 13])).await;
    assert!(
        tighter.text_content().starts_with("status: ok"),
        "{tighter:?}"
    );
    assert_eq!(
        write(&turn, &goal).await.error.unwrap().code,
        "design_conflict"
    );

    // A new message alone cannot release a measurement. Direct UI edits are authoritative.
    let fresh = RunSession::new("run-b", &project, &project);
    let resized = gateway.call(&fresh, "set_parameter", change).await;
    assert_eq!(resized.error.as_ref().unwrap().code, "design_conflict");
    assert_eq!(
        write(&fresh, &weaker).await.error.unwrap().code,
        "design_conflict"
    );
    let latest = core.project_get(&project, None).await.unwrap();
    assert_eq!(latest.project.current_version, Some(3));
    let record: Value = serde_json::from_slice(
        &std::fs::read(
            t.tmp
                .path()
                .join("projects")
                .join(&project)
                .join("versions/3/design.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(record["parameters"]["width"]["value"], 80.0);
    assert_eq!(record["requirements"][0]["requirement"], "slot_room");
    let maker = core
        .parameter_set(&project, None, "width", 85.0)
        .await
        .unwrap();
    assert_eq!(maker.version.unwrap().params["width"], 85.0);
}

/// The same requirement id and digest can still point at a different resolved device.
#[tokio::test]
async fn a_design_turn_can_move_a_fitted_device_but_cannot_rebind_its_dimensions() {
    let test = "a_design_turn_can_move_a_fitted_device_but_cannot_rebind_its_dimensions";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let project = t.core.project_create("Fitted tray").await.unwrap().id;
    let turn = RunSession::new("run-fit", &project, &project);
    let gateway = t.core.gateway();
    let script = common::with_use(
        r#"
from build123d import *
PARAMS = {
    "bw": {"default": 60, "provenance": "measured"},
    "bh": {"default": 30, "provenance": "measured"},
    "bd": {"default": 8, "provenance": "measured"},
    "short": {"default": 50, "provenance": "measured"},
}
CONTRACT = {"name":"Tray","parts":["tray"],"requirements":[
    {"id":"seat","kind":"reference_fit","reference":"block","fit_class":"slide",
     "provenance":"measured","params":["bw","bh","bd"]}]}
def build(p,ctx):
    block = ctx.thing("block",width="bw",height="bh",depth="bd")
    pocket = block.reference.pocket("slide",ctx=ctx,name="block")
    at = Pos(0,0,0)
    shell = at * Pos(0,0,-2) * pocket.room(offset=pocket.offset+2,top=6)
    return {"tray":pocket.cut(shell,at=at)}
"#,
    );
    let write = async |code: &str| {
        gateway
            .call(&turn, "write_model_code", json!({"code":code}))
            .await
    };
    let moved = script.replace("at = Pos(0,0,0)", "at = Pos(7,0,0)");
    for code in [&script, &moved] {
        let built = write(code).await;
        assert!(built.text_content().starts_with("status: ok"), "{built:?}");
    }
    let rebound = moved.replace(r#"width="bw""#, r#"width="short""#);
    let refused = write(&rebound).await;
    let error = refused
        .error
        .as_ref()
        .unwrap_or_else(|| panic!("{refused:?}"));
    assert_eq!(error.code, "design_conflict");
    assert!(
        error.message.contains("block") && error.message.contains("60.0"),
        "{error:?}"
    );
    assert_eq!(t.core.versions_list(&project).await.unwrap().len(), 2);
}
