//! The agent's read-only tools change nothing: called with arguments their schemas accept,
//! they leave every file of the project (its versions, layouts, plan records and slices) and
//! what the store says about it byte for byte as it was.
//!
//! These tests need `python/.venv`, like the other integration tests. No test makes a model
//! request.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use hotend_core::gateway::RunSession;
use hotend_core::{Core, CoreConfig};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The tools of the registry that change something. Every other tool of the registry is
/// read-only and is called by the test below; a new tool lands in one list or the other on
/// purpose. (`web_search` and `web_fetch` are read-only too, but exist only in a run with
/// web research through a search service, and store nothing.)
const CHANGING: [&str; 6] = [
    "edit_features",
    "write_model_code",
    "set_parameter",
    "slice",
    "propose_print",
    // Writes a snapshot's name and nothing else: no version, no file (tested below).
    "snapshot_model",
];
const READ_ONLY: [&str; 13] = [
    "list_features",
    "plan_design",
    "compare_designs",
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
];

fn arguments(tool: &str) -> Value {
    match tool {
        "list_features" => json!({}),
        "plan_design" => json!({"adjust":["span"],"sizes_only":true,"code":r#"
PARAMS = {"span":{"default":40, "min":20, "max":80, "provenance":"style"}}
LAWS = {"require":{"room":"span >= 42 * mm"}}
"#}),
        "compare_designs" => json!({"candidates": [
            {"code": common::with_use(&common::model("box.py"))},
            {"code": common::with_use(&common::model("box.py").replace("80.0", "81.0"))}
        ]}),
        "sweep_parameters" => json!({"params": [{"name": "width", "values": [70, 90]}]}),
        "run_checks" => json!({}),
        "render_views" => json!({"views": ["iso", "top"]}),
        "measure" => json!({"queries": [{"kind": "volume"}]}),
        "read_docs" => json!({"query": "fillet"}),
        "list_cards" => json!({}),
        "list_components" => json!({}),
        "list_kinds" => json!({}),
        "list_print_profiles" => json!({}),
        "print_plan" => json!({"explain": true}),
        other => panic!("add arguments for the read-only tool `{other}` to this test"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every file under `dir` (by its path relative to `dir`) with the SHA-256 of its bytes;
/// folders are listed too, so an added empty folder counts as a change.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                out.insert(format!("{name}/"), String::new());
                walk(root, &path, out);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                out.insert(name, hex(&Sha256::digest(&bytes)));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// What the project is, on disk and in the store: its folder, its versions and current
/// version, its stored layouts, slices and print jobs.
async fn state(core: &Core, data: &Path, project_id: &str) -> (BTreeMap<String, String>, Value) {
    let project_path = data.join("projects").join(project_id);
    // A comparison can precede version 1. Creating even an empty project
    // directory would be observable in that case.
    let files = if project_path.try_exists().unwrap() {
        tree(&project_path)
    } else {
        BTreeMap::from([(String::from("<no project folder>"), String::new())])
    };
    let detail = core.project_get(project_id, None).await.unwrap();
    let mut layouts = Vec::new();
    for version in &detail.versions {
        layouts.push(json!({
            "preparation": serde_json::to_value(core.preparation_get(project_id, version.number).await.unwrap()).unwrap(),
            "slice": serde_json::to_value(core.slice_get(project_id, Some(version.number)).await.unwrap()).unwrap(),
        }));
    }
    let store = json!({
        "project": serde_json::to_value(&detail.project).unwrap(),
        "versions": serde_json::to_value(&detail.versions).unwrap(),
        "layouts": layouts,
        "jobs": serde_json::to_value(core.print_jobs(project_id).await.unwrap()).unwrap(),
    });
    (files, store)
}

/// Calls every read-only tool once and checks that the project is byte for byte unchanged.
/// Returns the outcomes' error codes by tool.
async fn call_every_read_only_tool(
    core: &Core,
    data: &Path,
    project_id: &str,
    run: &str,
) -> BTreeMap<&'static str, Option<String>> {
    let before = state(core, data, project_id).await;
    let gateway = core.gateway();
    let session = RunSession::new(run, project_id, project_id);
    let mut codes = BTreeMap::new();
    for tool in READ_ONLY {
        let outcome = gateway.call(&session, tool, arguments(tool)).await;
        codes.insert(tool, outcome.error.map(|error| error.code));
        let after = state(core, data, project_id).await;
        let added: Vec<_> = after
            .0
            .keys()
            .filter(|k| !before.0.contains_key(*k))
            .collect();
        let changed: Vec<_> = after
            .0
            .iter()
            .filter(|(k, v)| before.0.get(*k).is_some_and(|old| old != *v))
            .map(|(k, _)| k)
            .collect();
        let removed: Vec<_> = before
            .0
            .keys()
            .filter(|k| !after.0.contains_key(*k))
            .collect();
        assert!(
            added.is_empty() && changed.is_empty() && removed.is_empty(),
            "`{tool}` changed the project's files: added {added:?}, changed {changed:?}, removed {removed:?}"
        );
        assert_eq!(
            after.1, before.1,
            "`{tool}` changed what the store says about the project"
        );
    }
    codes
}

#[tokio::test]
async fn the_read_only_tools_leave_the_project_byte_for_byte_unchanged() {
    let test = "the_read_only_tools_leave_the_project_byte_for_byte_unchanged";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let data = t.tmp.path();

    // The registry is exactly the changing tools and the read-only ones.
    let mut registry: Vec<&str> = core.tool_specs().iter().map(|spec| spec.name).collect();
    registry.sort_unstable();
    let mut classified: Vec<&str> = CHANGING.iter().chain(READ_ONLY.iter()).copied().collect();
    classified.sort_unstable();
    assert_eq!(registry, classified, "classify the new tool in this test");

    let project = core.project_create("read only").await.unwrap();
    let built = core
        .model_build(
            &project.id,
            None,
            &common::model("box.py"),
            Default::default(),
            "",
        )
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = Some("textured-pei".into());
    core.settings_set(settings).await.unwrap();

    // Not laid out yet: `print_plan` says so instead of laying the version out.
    let codes = call_every_read_only_tool(core, data, &project.id, "run-unprepared").await;
    for (tool, code) in &codes {
        let expected = (*tool == "print_plan").then(|| "not_prepared".to_owned());
        assert_eq!(code, &expected, "{tool}");
    }
    assert_eq!(core.preparation_get(&project.id, 1).await.unwrap(), None);

    // Laid out, with a stored plan record; then the settings change so that the record is
    // not the plan of the settings any more. `print_plan` shows the new plan and leaves the
    // record (which a pending job's review compares with) as it was.
    core.prepare_run(&project.id, None, Default::default())
        .await
        .unwrap();
    let stored = core.print_plan_get(&project.id, None, None).await.unwrap();
    assert!(stored.blocked.is_none(), "{:?}", stored.blocked);
    let mut settings = core.settings_get().await.unwrap();
    settings.plate_type = None;
    core.settings_set(settings).await.unwrap();
    let codes = call_every_read_only_tool(core, data, &project.id, "run-prepared").await;
    assert!(codes.values().all(Option::is_none), "{codes:?}");
    let session = RunSession::new("run-plan", &project.id, &project.id);
    let plan = core.gateway().call(&session, "print_plan", json!({})).await;
    assert!(plan.error.is_none(), "{plan:?}");
    assert!(
        plan.text_content().contains("bed_type_not_chosen")
            || plan.text_content().contains("which plate is on the bed"),
        "the plan of the settings as they are now: {}",
        plan.text_content()
    );
}

/// `snapshot_model`, called by the agent in a scripted conversation, names the current
/// version and changes nothing else: every file of the project, its versions and its current
/// version stay exactly as they were. It has no path, version or folder argument, refuses a
/// name the project already uses, and the label is on the audit log as the agent's.
#[tokio::test]
async fn the_agents_snapshot_writes_only_the_label() {
    let test = "the_agents_snapshot_writes_only_the_label";
    let Some(t) = common::open_core(test, CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let data = t.tmp.path();
    let project = core.project_create("snapshot by the agent").await.unwrap();
    for width in [None, Some(70.0)] {
        let params = width
            .map(|w| BTreeMap::from([("width".to_owned(), w)]))
            .unwrap_or_default();
        let built = core
            .model_build(&project.id, None, &common::model("box.py"), params, "")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
    }
    // The person names version 1; the agent then names the current one, version 2.
    core.snapshot_create(&project.id, "first", Some(1), "")
        .await
        .unwrap();
    let before = state(core, data, &project.id).await;

    let steps = json!([
        {"tool": "snapshot_model", "args": {"name": "Lid fits", "note": "the maker's words"}},
        {"tool": "snapshot_model", "args": {"name": "lid FITS"}},
        {"tool": "snapshot_model", "args": {"name": "elsewhere", "folder": "/tmp/out"}},
        {"tool": "snapshot_model", "args": {"name": "two\nlines"}},
        {"say": "Saved this state as a snapshot."}
    ]);
    let run = core
        .message_send(&project.id, None, &json!({"steps": steps}).to_string())
        .await
        .unwrap();
    let events = common::collect(run).await;
    assert!(
        matches!(
            events.last().unwrap(),
            hotend_core::RunEvent::Finished { error: None, .. }
        ),
        "{events:?}"
    );

    let after = state(core, data, &project.id).await;
    assert_eq!(after.0, before.0, "the agent's snapshot changed a file");
    assert_eq!(after.1, before.1, "the agent's snapshot changed the store");
    let snapshots = core.snapshots_list(&project.id).await.unwrap();
    let named: Vec<(&str, u32, &str)> = snapshots
        .iter()
        .map(|s| (s.name.as_str(), s.version, s.note.as_str()))
        .collect();
    assert_eq!(
        named,
        [("first", 1, ""), ("Lid fits", 2, "the maker's words")]
    );

    // What the agent was told, call by call.
    let tools: Vec<_> = core
        .audit_log(Some(&project.id), 100)
        .await
        .unwrap()
        .into_iter()
        .rev()
        .filter(|entry| entry.kind == "tool" && entry.name == "snapshot_model")
        .map(|entry| entry.outcome)
        .collect();
    assert_eq!(
        tools,
        ["ok", "name_taken", "invalid_arguments", "invalid_name"]
    );
    let labels: Vec<_> = core
        .audit_log(Some(&project.id), 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == "snapshot")
        .collect();
    assert_eq!(labels.len(), 2, "{labels:?}");
    assert_eq!(labels[0].name, "create");
    assert_eq!(labels[0].detail["by"], "agent");
    assert_eq!(labels[0].detail["snapshot"], "Lid fits");
    assert!(labels[0].run_id.is_some());
    assert_eq!(labels[1].detail["by"], "person");
}

fn plate(width: f64, maximum: f64) -> String {
    format!(
        r#"from build123d import Box
PARAMS = {{}}
USE = {{"kind": "other", "purpose": "Fits the shelf", "characteristics": [
    {{"id": "fits", "part": "plate", "what": "Fits shelf", "feature": "body",
     "proof": {{"requirement": "shelf"}}}}
]}}
CONTRACT = {{"name": "Plate", "parts": ["plate"], "requirements": [
    {{"id":"shelf", "kind":"outer_max", "part":"plate", "size":[{maximum},30,15],
     "provenance":"measured"}}
]}}
def build(p, ctx):
    return {{"plate": Box({width}, 20, 10)}}
"#
    )
}

fn pair(a: &str, b: &str) -> Value {
    json!({"candidates":[{"code":a},{"code":b}]})
}

#[tokio::test]
async fn compare_designs_returns_distinct_views_and_evidence_without_saving() {
    use hotend_core::gateway::ContentItem;
    let Some(t) = common::open_core(
        "compare_designs_returns_distinct_views_and_evidence_without_saving",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Review two concepts").await.unwrap();
    let session = RunSession::new("compare-pair", &project.id, &project.id);
    let gateway = core.gateway();
    let before = state(core, t.tmp.path(), &project.id).await;
    let a = plate(40., 45.);
    let b = plate(50., 45.);
    let first = gateway
        .call(&session, "compare_designs", pair(&a, &b))
        .await;
    let text = first.text_content();
    assert!(first.ok, "{:?}", first.error);
    assert!(
        text.contains("Only A cleared") && text.contains("No version saved"),
        "{text}"
    );
    assert!(
        text.contains("40.000 x 20.000 x 10.000") && text.contains("50.000 x 20.000 x 10.000"),
        "{text}"
    );
    assert!(
        text.contains("check_error") && text.contains("shelf"),
        "{text}"
    );
    let images = first
        .content
        .iter()
        .filter_map(|item| match item {
            ContentItem::Image {
                path,
                media_type,
                data_b64,
            } => {
                assert_eq!(media_type, "image/png");
                assert!(data_b64.starts_with("iVBOR"));
                Some((path.as_str(), data_b64))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        images.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
        [
            "views/A-iso.png",
            "views/A-top.png",
            "views/A-front.png",
            "views/B-iso.png",
            "views/B-top.png",
            "views/B-front.png"
        ]
    );
    assert_ne!(images[0].1, images[3].1);
    assert!(
        text.contains("X +10.000, Y +0.000, Z +0.000 mm overall"),
        "{text}"
    );
    let different = gateway
        .call(&session, "compare_designs", pair(&a, &plate(50., 55.)))
        .await;
    assert!(
        different.text_content().contains("No ranking"),
        "{}",
        different.text_content()
    );
    assert_eq!(
        gateway
            .call(&session, "compare_designs", pair(&a, &b))
            .await
            .error
            .unwrap()
            .code,
        "rate_limited"
    );
    assert_eq!(before, state(core, t.tmp.path(), &project.id).await);
    // A comparison also leaves the run's design baseline alone. Only the first
    // accepted write establishes it. A subsequent preview cannot bypass it.
    let written = gateway
        .call(&session, "write_model_code", json!({"code": &a}))
        .await;
    assert!(written.ok, "{:?}", written.error);
    let stored = state(core, t.tmp.path(), &project.id).await;
    let again = RunSession::new("compare-after-write", &project.id, &project.id);
    let conflict = gateway
        .call(
            &again,
            "compare_designs",
            pair(&plate(36., 45.), &plate(50., 55.)),
        )
        .await;
    assert!(
        conflict
            .text_content()
            .contains("conflicts with the saved design"),
        "{}",
        conflict.text_content()
    );
    let broken = gateway
        .call(
            &again,
            "compare_designs",
            pair("not python.", "another broken script."),
        )
        .await;
    assert!(
        broken
            .text_content()
            .contains("Neither candidate qualifies"),
        "{}",
        broken.text_content()
    );
    assert_eq!(stored, state(core, t.tmp.path(), &project.id).await);
}

#[tokio::test]
async fn compare_designs_requires_two_distinct_scripts_and_is_hidden_from_fixes() {
    let Some(t) = common::open_core(
        "compare_designs_requires_two_distinct_scripts_and_is_hidden_from_fixes",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let p = t.core.project_create("preview limits").await.unwrap();
    let g = t.core.gateway();
    let session = RunSession::new("check-args", &p.id, &p.id);
    for invalid in [
        json!({"candidates":[{"code":"x"}]}),
        json!({"candidates":[{"code":"x"},{"code":"y"},{"code":"z"}]}),
        json!({"candidates":[{"code":"x"},{"code":"y","path":"out"}]}),
        json!({"candidates":[{"code":"x"},{"code":"y"}],"save":true}),
        pair("x", " x "),
    ] {
        assert_eq!(
            g.call(&session, "compare_designs", invalid)
                .await
                .error
                .unwrap()
                .code,
            "invalid_arguments"
        );
    }
    let fix = RunSession::new("fix", &p.id, &p.id).with_fix(true);
    assert_eq!(
        g.call(&fix, "compare_designs", pair("x", "y"))
            .await
            .error
            .unwrap()
            .code,
        "unknown_tool"
    );
}

#[tokio::test]
async fn plan_design_rebuilds_independent_extent_counterexamples_without_saving() {
    let Some(t) = common::open_core(
        "plan_design_rebuilds_independent_extent_counterexamples_without_saving",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let p = core.project_create("Size a sleeve").await.unwrap();
    let session = RunSession::new("plan", &p.id, &p.id);
    let gateway = core.gateway();
    let before = state(core, t.tmp.path(), &p.id).await;
    let code = r#"from build123d import Box
PARAMS = {"width":{"default":30, "min":20, "max":80, "provenance":"style"},
          "instrument":{"default":32, "provenance":"measured"}}
LAWS = {"tolerances":{"instrument":0.2}, "require":{"room":"width >= instrument"}}
CONTRACT = {"name":"Gauge","parts":["gauge"], "requirements":[
    {"kind":"dimension","id":"span","name":"Length","axis":"x","part":"gauge",
     "params":["width"],"value":80,"tolerance":0.02,"provenance":"measured"}]}
USE = {"kind":"other","purpose":"A sizing gauge", "characteristics":[
    {"id":"length","feature":"span","part":"gauge","what":"The gauge spans the gap",
     "proof":{"requirement":"span"}}]}
def build(p, ctx):
    return {"gauge": Box(p.width * 2, 15, 8)}
"#;
    let planned = gateway
        .call(
            &session,
            "plan_design",
            json!({"code":code,"adjust":["width"],"goal":"min"}),
        )
        .await;
    assert!(planned.ok, "{:?}", planned.error);
    let text = planned.text_content();
    for s in [
        "Trial 1 (CAD) check_error",
        "width=32.2 mm",
        "Trial 3 (CAD) ok",
        "width=40 mm",
        "CAD checks completed",
        "No version saved",
    ] {
        assert!(text.contains(s), "{s} absent in {text}");
    }
    // Each probe must preserve the earlier correction on the other axis.
    let two_axes = code
        .replace(r#""instrument":{"default""#, r#""depth":{"default":15, "min":10, "max":40, "provenance":"style"}, "instrument":{"default""#)
        .replace("p.width * 2, 15", "p.width, p.depth")
        .replace(r#""value":80"#, r#""value":40"#)
        .replace(r#""requirements":["#, r#""requirements":[
    {"kind":"dimension","id":"reach","name":"Depth","axis":"y","part":"gauge",
     "params":["depth"],"value":25,"tolerance":0.02,"provenance":"measured"},"#);
    let both = gateway
        .call(
            &RunSession::new("two-axes", &p.id, &p.id),
            "plan_design",
            json!({"code":two_axes, "adjust":["width","depth"]}),
        )
        .await;
    let report = both.text_content();
    assert!(
        both.ok && report.contains("Trial 3 (CAD) ok. width=40 mm, depth=25 mm"),
        "{report}"
    );
    // Passing geometry must not bury a second request with no measurement.
    let unmapped = code.replace("p.width * 2", "80").replace(
        r#""requirements":["#,
        r#""requirements":[{"kind":"dimension","id":"feature","name":"Fit detail",
        "value":12,"part":"gauge","provenance":"measured"},"#,
    );
    let unverified = gateway
        .call(
            &RunSession::new("missing-evidence", &p.id, &p.id),
            "plan_design",
            json!({"code":unmapped, "adjust":["width"]}),
        )
        .await;
    let report = unverified.text_content();
    assert!(
        unverified.ok
            && report.contains("No verified candidate. Evidence gap: unmet or unmeasured contract")
            && !report.contains("CAD checks completed"),
        "{report}"
    );
    let disconnected = code.replace("p.width * 2", "65");
    let bad = gateway
        .call(
            &session,
            "plan_design",
            json!({"code":disconnected,"adjust":["width"]}),
        )
        .await;
    let text = bad.text_content();
    assert!(
        bad.ok && text.contains("No verified candidate") && !text.contains("CAD checks completed"),
        "{text}"
    );
    let locked = gateway
        .call(
            &session,
            "plan_design",
            json!({"code":code,"adjust":["instrument"]}),
        )
        .await;
    assert!(
        locked.text_content().contains("bounded style"),
        "{}",
        locked.text_content()
    );
    let fix = RunSession::new("fix-plan", &p.id, &p.id).with_fix(true);
    let refused = gateway
        .call(&fix, "plan_design", arguments("plan_design"))
        .await;
    assert!(!refused.ok);
    assert_eq!(before, state(core, t.tmp.path(), &p.id).await);
}

#[tokio::test]
async fn layout_before_cad_and_local_offset_probe_leave_no_versions() {
    let Some(t) = common::open_core(
        "layout_before_cad_and_local_offset_probe_leave_no_versions",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let p = core.project_create("Stand and panel").await.unwrap();
    let gateway = core.gateway();
    let session = RunSession::new("layout", &p.id, &p.id);
    let before = state(core, t.tmp.path(), &p.id).await;
    let spec = r#"
PARAMS = {"lift":{"default":8, "min":4, "max":16, "provenance":"style"}}
CONTRACT = {"name":"Spacing","parts":["stand","panel"],"requirements":[
    {"kind":"position","id":"top","part":"stand","bound":"max","axis":"z","value":4,"provenance":"measured"},
    {"kind":"position","id":"bottom","part":"panel","bound":"min","axis":"z","value":10,"provenance":"measured"},
    {"kind":"offset","id":"gap","between":["stand","panel"],"bounds":["max","min"],
     "axis":"z","value":6,"params":["lift"],"provenance":"measured"}]}
"#;
    for (source, expected) in [
        (spec.to_owned(), "Nominal targets are jointly consistent"),
        (
            spec.replace(r#""value":10"#, r#""value":13"#),
            "Incompatible envelope targets",
        ),
    ] {
        let result = gateway
            .call(
                &session,
                "plan_design",
                json!({"code":source,"sizes_only":true,"adjust":[]}),
            )
            .await;
        assert!(
            result.ok && result.text_content().contains(expected),
            "{:?} {}",
            result.error,
            result.text_content()
        );
    }
    let code = format!(
        "{spec}{}",
        r#"
from build123d import Box, Pos
LAWS = {"require":{"rise":"lift >= 5 * mm"}}
USE = {"kind":"other","purpose":"Keep panels apart","characteristics":[
    {"id":"spacing","feature":"gap","part":"panel","what":"Panel clears the stand",
     "proof":{"requirement":"gap"}}]}
def build(p, ctx):
    return {"stand": Pos(0,0,2)*Box(30,20,4), "panel": Pos(0,0,p.lift+1)*Box(30,20,2)}
"#
    );
    let result = gateway
        .call(
            &session,
            "plan_design",
            json!({"code":code,"adjust":["lift"]}),
        )
        .await;
    let report = result.text_content();
    assert!(
        result.ok
            && report.contains("Trial 1 (CAD) check_error")
            && report.contains("Trial 2 (CAD) ok")
            && report.contains("lift=10 mm")
            && report.contains("panel.min - stand.max is 6 mm"),
        "{:?} {report}",
        result.error
    );
    assert_eq!(before, state(core, t.tmp.path(), &p.id).await);
}

#[tokio::test]
async fn interface_repair_rebuilds_actual_bodies_and_keeps_the_original_goal() {
    let Some(t) = common::open_core(
        "interface_repair_rebuilds_actual_bodies",
        CoreConfig::default(),
    )
    .await
    else {
        return;
    };
    let core = &t.core;
    let p = core.project_create("Adjust fit").await.unwrap();
    let session = RunSession::new("fit-plan", &p.id, &p.id);
    let before = state(core, t.tmp.path(), &p.id).await;
    let code = r#"from build123d import Box,Pos,Cylinder
PARAMS={"gap":{"default":0.45,"min":0.10,"max":0.90,"provenance":"style"}}
CONTRACT={"name":"Coupling","parts":["pin","knob"],"requirements":[
 {"id":"drive","kind":"interface","between":["pin","knob"],"behavior":"drive",
  "max_play_deg":5,"provenance":"measured","params":["gap"]}]}
USE={"kind":"other","purpose":"Turn the pin","characteristics":[
 {"id":"rotation","feature":"drive face","part":"knob","what":"Transfer rotation",
  "proof":{"requirement":"drive"}}]}
def profile(r,d,h):
    return Cylinder(r,h).cut(Pos(d+6,0,0)*Box(12,24,26))
def build(p,ctx):
    return {"pin":profile(4,3,16),"knob":Cylinder(10,8).cut(profile(4.1,3+p.gap,12))}
"#;
    let plan = core
        .gateway()
        .call(
            &session,
            "plan_design",
            json!({"code":code,"adjust":["gap"]}),
        )
        .await;
    let text = plan.text_content();
    assert!(plan.ok, "{:?}", plan.error);
    for piece in [
        "Trial 1 (CAD) check_error",
        "Trial 2 (CAD) ok",
        "gap=0.1 mm",
        "Interface check",
        "CAD checks completed",
    ] {
        assert!(text.contains(piece), "{piece} missing in {text}");
    }
    assert_eq!(state(core, t.tmp.path(), &p.id).await, before);

    // An actual first write can be a check_error with no passing ancestor.
    // A retry must still meet the original play limit.
    let session = &session;
    let write = |src: String| async move {
        core.gateway()
            .call(session, "write_model_code", json!({"code":src}))
            .await
    };
    let miss = write(code.to_owned()).await;
    assert!(miss.ok, "{:?}", miss.error);
    assert!(
        miss.text_content().contains("repair: functional_interface"),
        "{}",
        miss.text_content()
    );
    let weaker = write(code.replace("\"max_play_deg\":5", "\"max_play_deg\":20")).await;
    assert!(!weaker.ok, "{}", weaker.text_content());
    assert_eq!(weaker.error.unwrap().code, "design_conflict");
    let fixed = write(code.replace("0.45", "0.10")).await;
    assert!(fixed.ok, "{:?}", fixed.error);
    assert!(
        fixed.text_content().starts_with("status: ok"),
        "{}",
        fixed.text_content()
    );
}

#[tokio::test]
async fn joint_profile_measures_the_saved_pair_without_changing_the_design() {
    let Some(t) = common::open_core("joint_profile", CoreConfig::default()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("Inspect the guide").await.unwrap();
    let id = &project.id;
    let session = RunSession::new("measure-profile", id, id);
    let code = r#"from build123d import Box, Pos
PARAMS={}
CONTRACT={"name":"Guide","parts":["bar","rail"],"requirements":[
    {"id":"slide","kind":"interface","between":["bar","rail"],"behavior":"slide",
     "axis":"x","travel_mm":-3,"profile_limits":{"side_gap":[0.1,0.35]},"provenance":"guessed"}]}
USE={"kind":"other","purpose":"Guide a moving bar","characteristics":[
    {"id":"guided","feature":"slot","part":"rail","what":"Travel freely","proof":{"requirement":"slide"}}]}
def build(p,ctx):
    return {"bar":Pos(0,0.08,0)*Box(12,4,5), "rail":Box(28,12,12)-Box(32,4.5,5.5)}
"#;
    let build = core
        .gateway()
        .call(&session, "write_model_code", json!({"code":code}))
        .await;
    assert!(build.ok, "{:?}", build.error);
    let before = state(core, t.tmp.path(), id).await;
    let out = core
        .gateway()
        .call(
            &session,
            "measure",
            json!({"queries":[
        {"kind":"joint_profile","moving":"bar","fixed":"rail","axis":"x"},
        {"kind":"segment","start":[0,-7,0],"end":[0,7,0]},
        {"kind":"segment","start":[0,-2.2,0],"end":[0,-2,0],"expect":"void"},
        {"kind":"segment","start":[0,2,0],"end":[0,2.2,0],"expect":"void"}]}),
        )
        .await;
    let text = out.text_content();
    assert!(
        out.ok && text.contains("prismatic") && text.contains("gaps_mm"),
        "{text}"
    );
    let line = text.lines().next().unwrap().strip_prefix("1. ").unwrap();
    let row: Value = serde_json::from_str(line).unwrap();
    let path = |n: usize| -> Value {
        let line = text.lines().nth(n).unwrap().split_once(". ").unwrap().1;
        serde_json::from_str(line).unwrap()
    };
    let stack = path(1);
    assert_eq!(stack["material_mm"], 11.5, "{text}");
    assert_eq!(stack["intervals"][1]["parts"], json!(["rail"]));
    assert_eq!(stack["intervals"][3]["parts"], json!(["bar"]));
    assert_eq!(path(2)["matches"], true);
    assert_eq!(path(3)["matches"], false);
    for (side, expected) in [("-y", 0.33), ("+y", 0.17)] {
        assert!((row["gaps_mm"][side].as_f64().unwrap() - expected).abs() < 1e-6);
    }
    assert_eq!(before, state(core, t.tmp.path(), id).await);
}
