//! Local model replies, real saved drafts, readback, gateway and correction.
use super::*;

fn article(z: u32) -> String {
    let code = r#"from build123d import Box
PARAMS = {}
CONTRACT = {"name":"Stand","parts":["plate"],"requirements":[
    {"kind":"dimension","id":"height","name":"Height","part":"plate",
    "axis":"z","value":6,"tolerance":0.01,"provenance":"guessed"}]}
def build(p,ctx):
    return {"plate": Box(48, 28, HEIGHT)}
"#;
    crate::purpose::with_test_use(&code.replace("HEIGHT", &z.to_string()))
}

fn finding(fx: &Fixture, place: &str) {
    says(
        &fx.upstream,
        &json!({"verdict":"fix","findings":[
            {"row":"general","kind":"contradiction","doubt":"Height misses the design target.",
             "why":"Measured height 4 mm, expected 6 mm.","where":place},
            {"row":"general","kind":"risk","doubt":"A visual concern remains.",
             "why":"Aesthetic preference is unknown.","where":null}
        ]})
        .to_string(),
    );
}

#[tokio::test]
async fn selective_skips_a_checked_part_and_reports_visual_concerns_without_editing() {
    let Some(fx) = fixture("selective_skips_a_checked_part", |s| {
        s.review.selective = true
    })
    .await
    else {
        return;
    };
    designs(&fx.upstream, "toolu_ok", &article(6), "Sized the stand.");
    let run = fx.maker_says("Make a low plate for my stand.").await;
    assert!(matches!(
        run.review_result().await.unwrap(),
        Some(Step::Waiting {
            why: Waits::NotNeeded,
            ..
        })
    ));
    assert_eq!(fx.requests().len(), 2);
    designs(
        &fx.upstream,
        "toolu_visual",
        &article(6),
        "Here is the silhouette.",
    );
    finding(&fx, "test:1");
    let run = fx.maker_says("Check the silhouette and rebuild it.").await;
    let Some(Step::Ended { summary }) = run.review_result().await.unwrap() else {
        panic!("no review")
    };
    assert_eq!(summary.end, "advisory");
    assert_eq!((summary.fixes, summary.reviews, fx.current()), (0, 1, 2));
    assert_eq!(fx.requests().len(), 5);
}

#[tokio::test]
async fn selective_rechecks_the_original_height_once_and_keeps_other_concerns_open() {
    let Some(fx) = fixture("selective_rechecks_the_original_height", |s| {
        s.review.selective = true
    })
    .await
    else {
        return;
    };
    designs(
        &fx.upstream,
        "toolu_size",
        &article(4),
        "An estimated height.",
    );
    finding(&fx, "test:1");
    designs(
        &fx.upstream,
        "toolu_size2",
        &article(6),
        "Corrected the height.",
    );
    let run = fx
        .maker_says("Make a low stand with a rectangular plate.")
        .await;
    let Some(Step::Ended { summary }) = run.review_result().await.unwrap() else {
        panic!("no review")
    };
    assert_eq!(summary.end, "verified_correction", "{summary:?}");
    assert_eq!(
        (summary.from, summary.to, summary.reviews, summary.fixes),
        (1, 2, 1, 1)
    );
    assert_eq!(summary.answered.len(), 1);
    assert!(summary.open.iter().any(|s| s.contains("visual concern")));
    let req = fx.requests();
    assert_eq!(req.len(), 5);
    assert!(req[2].to_string().contains("test:1"));
    assert!(req[3].to_string().contains("Hotend selected test:1"));
    assert!(tools(&req[2]).is_empty());
    let allowed = tools(&req[3]);
    for name in ["plan_design", "compare_designs", "measure"] {
        assert!(allowed.contains(&name.to_owned()));
    }
    for name in ["web_search", "slice", "propose_print"] {
        assert!(!allowed.contains(&name.to_owned()));
    }
    let check = fx.core.version_get(&fx.project, 2).await.unwrap();
    assert!(check.result.checks.iter().any(|f| f.step_verified()));
    assert!(
        check
            .result
            .checks
            .iter()
            .any(|c| c.id == "contract" && c.data["met"] == true)
    );
}

#[tokio::test]
async fn selective_planner_can_use_a_miss_as_a_measurement_but_never_as_a_solution() {
    let Some(fx) = fixture("selective_planner", |s| s.review.selective = true).await else {
        return;
    };
    let code = r#"from build123d import Box,Pos,Cylinder
PARAMS={"gap":{"default":0.45,"min":0.10,"max":0.90,"provenance":"style"}}
CONTRACT={"name":"Coupling","parts":["pin","knob"],"requirements":[
 {"id":"drive","kind":"interface","between":["pin","knob"],"behavior":"drive",
  "max_play_deg":5,"provenance":"guessed","params":["gap"]}]}
USE={"kind":"other","purpose":"Turn the pin","characteristics":[
 {"id":"rotation","feature":"drive face","part":"knob","what":"Transfer rotation",
  "proof":{"requirement":"drive"}}]}
def profile(r,d,h):
    return Cylinder(r,h).cut(Pos(d+6,0,0)*Box(12,24,26))
def build(p,ctx):
    return {"pin":profile(4,3,16),"knob":Cylinder(10,8).cut(profile(4.1,3+p.gap,12))}
"#;

    designs(
        &fx.upstream,
        "toolu_drive",
        code,
        "The shaft has some free play.",
    );
    // The maker's own turn gets its existing local interface warning first.
    says(
        &fx.upstream,
        &format!("The gap still needs checking. {LOOKED}"),
    );
    says(
        &fx.upstream,
        &json!({"verdict":"fix","findings":[
            {"row":"general","kind":"contradiction","doubt":"Too much angular play.",
            "why":"Check the gap at the drive face.","where":"test:1"}
        ]})
        .to_string(),
    );
    fx.upstream.queue(answer(
        &[
            json!({"type":"tool_use","id":"toolu_plan","name":"plan_design",
        "input":{"code":code, "adjust":["gap"]}}),
        ],
        "tool_use",
    ));
    says(
        &fx.upstream,
        &format!("Leaving the original version. {LOOKED}"),
    );
    let run = fx.maker_says("Build a pin that turns this knob.").await;
    let Some(Step::Ended { summary }) = run.review_result().await.unwrap() else {
        panic!("no review")
    };
    let req = fx.requests();
    assert_eq!(req.len(), 6, "{summary:?}");
    assert_eq!(summary.end, "unchanged");
    assert!(summary.open.iter().any(|line| line.contains("Still unmet")));
    let response = req[5]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    for s in ["Measurement only", "Trial 2 (CAD) ok", "gap=0.1 mm"] {
        assert!(response.contains(s), "{s} missing: {response}");
    }
    assert_eq!(fx.current(), 1);
}

#[tokio::test]
async fn selective_repair_replays_an_inferred_square_drive_on_the_export() {
    let Some(fx) = fixture("selective_square_drive", |s| s.review.selective = true).await else {
        return;
    };
    let loose = crate::purpose::with_test_use(
        r#"
from build123d import Box, Cylinder
PARAMS = {}
def build(p, ctx):
    shaft = Box(5, 5, 12)
    knob = Cylinder(8, 6) - Box(7.2, 7.2, 10)
    return {"shaft": shaft, "knob": knob}
"#,
    );
    let keyed = loose.replace("7.2, 7.2", "5.2, 5.2");
    designs(&fx.upstream, "toolu_guess", &loose, "Aligned the parts.");
    says(&fx.upstream, &format!("Drive remains unresolved. {LOOKED}"));
    says(
        &fx.upstream,
        &json!({"verdict":"fix","findings":[
            {"row":"general","kind":"contradiction","doubt":"The square shaft can spin.",
             "why":"The diagonal clears this socket. Retest the angular stop.","where":"test:1"}
        ]})
        .to_string(),
    );
    designs(&fx.upstream, "toolu_key", &keyed, "Narrowed the socket.");
    let run = fx.maker_says("Make a knob that turns the shaft.").await;
    let Some(Step::Ended { summary }) = run.review_result().await.unwrap() else {
        panic!("no review")
    };
    assert_eq!(summary.end, "verified_correction", "{summary:?}");
    assert_eq!((summary.reviews, summary.fixes, fx.current()), (1, 1, 2));
    let requests = fx.requests();
    assert_eq!(requests.len(), 6);
    assert!(
        requests[4]
            .to_string()
            .contains("z axis through (0, 0, 0) mm")
    );
    let row = fx.core.files_read_back(&fx.project, 2).await.unwrap();
    assert!(row.step_verified());
    let report = &row.data["step_interfaces"][0];
    assert_eq!(report["parts"], json!(["shaft", "knob"]));
    assert_eq!(report["met"], true);
    assert_eq!(report["comparison"], "same");
    assert_eq!(report["measurements"]["rotation_axis"]["pin"], "shaft");
}
