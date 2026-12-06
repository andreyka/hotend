//! The window's core keeps a spare engine (`hotend_core::JobConfig::long_lived`): size edits
//! made through the window's own commands (`ipc::dispatch`, as Tauri calls them) run on it.
//! The window itself is never started.

#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test stops at the first surprise"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hotend_core::{Core, CoreConfig, MemorySecretStore, SecretBackend};
use hotend_desktop::confirm::{Answer, ConfirmationPrompt, ConfirmationText};
use hotend_desktop::grants::Pickers;
use hotend_desktop::ipc;
use hotend_desktop::links::LinkOpener;
use hotend_desktop::shell::{Desktop, Shell};
use serde_json::{Value, json};
use url::Url;

struct Refuses;

impl ConfirmationPrompt for Refuses {
    fn ask(&self, _text: &ConfirmationText) -> Answer {
        Answer::Cancel
    }
}

struct PicksNothing;

impl Pickers for PicksNothing {
    fn pick_folder(&self, _title: &str) -> Option<PathBuf> {
        None
    }

    fn pick_file(&self, _title: &str) -> Option<PathBuf> {
        None
    }
}

struct OpensNothing;

impl LinkOpener for OpensNothing {
    fn open(&self, _url: &Url) -> Result<(), String> {
        Ok(())
    }
}

/// A core opened as the window opens its own, with the window's job configuration, in
/// `data_dir`, behind a shell that answers commands as the window's does.
async fn window_shell(data_dir: &Path, jobs: hotend_core::JobConfig) -> (Shell, Core) {
    support::ensure_tools();
    let core = Core::open(CoreConfig {
        data_dir: Some(data_dir.to_path_buf()),
        secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
        jobs,
        ..CoreConfig::default()
    })
    .await
    .expect("the core opens");
    let shell = Shell::new(
        Ok(core.clone()),
        Desktop {
            prompt: Arc::new(Refuses),
            can_confirm: false,
            pickers: Arc::new(PicksNothing),
            links: Arc::new(OpensNothing),
        },
    );
    (shell, core)
}

async fn call(shell: &Shell, command: &str, args: Value) -> Value {
    match ipc::dispatch(shell, command, args).await {
        Ok(answer) => answer,
        Err(error) => panic!("{command} failed: {error:?}"),
    }
}

/// Builds the cable box through the window's commands and makes `edits` size edits,
/// `pause` apart. Returns the seconds of each edit and whether it ran on a spare.
async fn edits(shell: &Shell, core: &Core, edits: usize, pause: Duration) -> Vec<(f64, bool)> {
    let project = call(shell, "project_create", json!({"name": "Cable box"})).await;
    let id = project["id"].as_str().unwrap().to_owned();
    let code = support::cable_box_code();
    let built = call(
        shell,
        "model_build",
        json!({"projectId": id, "chatId": id, "code": code, "params": {}, "note": "first"}),
    )
    .await;
    assert!(built["version"].is_object(), "{built}");
    let spec = built["result"]["param_specs"]
        .as_object()
        .and_then(|specs| {
            specs
                .iter()
                .find(|(_, spec)| spec["min"].is_number() && spec["max"].is_number())
        })
        .map(|(name, spec)| (name.clone(), spec.clone()))
        .expect("the cable box has a size with a range");
    let (name, spec) = spec;
    let low = spec["min"].as_f64().unwrap();
    let high = spec["max"].as_f64().unwrap();
    let values = [low + (high - low) * 0.4, low + (high - low) * 0.6];
    let mut out = Vec::new();
    for index in 0..edits {
        tokio::time::sleep(pause).await;
        let started = Instant::now();
        let report = call(
            shell,
            "parameter_set",
            json!({"projectId": id, "chatId": id, "name": name, "value": values[index % 2]}),
        )
        .await;
        let seconds = started.elapsed().as_secs_f64();
        assert!(report["version"].is_object(), "{report}");
        let last = core
            .audit_log(Some(&id), 20)
            .await
            .unwrap()
            .into_iter()
            .find(|entry| entry.kind == "job" && entry.name == "build")
            .unwrap();
        out.push((seconds, last.detail.get("warm").is_some()));
    }
    out
}

/// The window's core keeps a spare, and the edits after the first build run on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_in_the_window_run_on_the_spare_engine() {
    if std::env::var_os(hotend_core::jobs::SPARE_ENGINE_ENV).is_some() {
        eprintln!("SKIPPED: HOTEND_SPARE_ENGINE is set in this environment");
        return;
    }
    let jobs = hotend_desktop::app::window_jobs();
    assert!(jobs.warm_engine, "the window's core keeps a spare engine");
    let data = tempfile::tempdir().unwrap();
    let (shell, core) = window_shell(data.path(), jobs).await;
    let made = edits(&shell, &core, 2, Duration::from_secs(3)).await;
    assert!(made.iter().all(|(_, warm)| *warm), "{made:?}");
    assert!(
        core.spare_engine().is_some(),
        "a new spare waits for the next edit"
    );
}

/// The figure: size edits through the window's commands, cold (spare engine off) and warm
/// (the window's configuration), five each after the first build. Run on purpose:
/// `cargo test -p hotend-desktop --test spare -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, run on purpose"]
async fn measure_edits_through_the_window() {
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    let mut cold_jobs = hotend_desktop::app::window_jobs();
    cold_jobs.warm_engine = false;
    for (mode, jobs) in [
        ("cold", cold_jobs),
        ("warm", hotend_desktop::app::window_jobs()),
    ] {
        let data = tempfile::tempdir().unwrap();
        let (shell, core) = window_shell(data.path(), jobs).await;
        let made = edits(&shell, &core, 6, Duration::from_secs(3)).await;
        // The first edit of each is left out: in the warm core it starts the spare.
        let seconds: Vec<f64> = made[1..].iter().map(|(s, _)| *s).collect();
        let warm = made[1..].iter().filter(|(_, warm)| *warm).count();
        let max = seconds.iter().copied().fold(0.0, f64::max);
        println!(
            "{mode}: median {:.3} s, max {max:.3} s over {} edits ({warm} on a spare)",
            median(seconds.clone()),
            seconds.len()
        );
    }
}
