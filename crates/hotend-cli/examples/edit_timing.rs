//! Development only: several size edits in one process, for `scripts/edit-timing.py
//! --in-process`. Not part of the `hotend` command.
//!
//! ```text
//! cargo build -p hotend-cli --examples
//! target/debug/examples/edit_timing --data-dir DIR --project NAME --name SIZE \
//!     --values 81,80,81 [--pause SECONDS] [--warm]
//! ```
//!
//! It opens the core on DIR with the configuration the `hotend` command uses (the data
//! folder, the secret store named by the environment, the print verdict's data revisions),
//! then sets the size to each value in turn through `Core::parameter_set`, `--pause` seconds
//! apart, and prints one line of JSON per edit: the value, how long the edit took, whether
//! it made a version and the last timeline row it left, so the script can tell each edit's
//! rows apart. One process keeps one core, so a spare engine (`--warm`) started by one edit
//! can serve the next.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use hotend_core::engine::EngineStatus;
use hotend_core::modeling::VerdictOptions;
use hotend_core::{Core, CoreConfig, SecretBackend};

struct Args {
    data_dir: PathBuf,
    project: String,
    name: String,
    values: Vec<f64>,
    pause: f64,
    warm: bool,
}

fn args() -> Result<Args, String> {
    let mut data_dir = None;
    let mut project = None;
    let mut name = None;
    let mut values = None;
    let mut pause = 0.0;
    let mut warm = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(value()?)),
            "--project" => project = Some(value()?),
            "--name" => name = Some(value()?),
            "--values" => {
                values = Some(
                    value()?
                        .split(',')
                        .map(|v| v.trim().parse::<f64>().map_err(|e| format!("{v}: {e}")))
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
            "--pause" => pause = value()?.parse().map_err(|e| format!("--pause: {e}"))?,
            "--warm" => warm = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Args {
        data_dir: data_dir.ok_or("--data-dir is required")?,
        project: project.ok_or("--project is required")?,
        name: name.ok_or("--name is required")?,
        values: values.ok_or("--values is required")?,
        pause,
        warm,
    })
}

async fn run(args: Args) -> Result<bool, String> {
    let mut config = CoreConfig {
        data_dir: Some(args.data_dir),
        secrets: SecretBackend::from_env(),
        verdict: VerdictOptions {
            data_revisions: hotend_slicer::verdict_data_revisions().map_err(|e| e.to_string())?,
            ..VerdictOptions::default()
        },
        ..CoreConfig::default()
    };
    config.jobs.warm_engine = args.warm;
    let core = Core::open(config).await.map_err(|e| e.to_string())?;
    let project = core
        .projects_list()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|project| project.name == args.project || project.id == args.project)
        .ok_or(format!("no project `{}`", args.project))?;
    let mut all_ok = true;
    for (index, value) in args.values.iter().copied().enumerate() {
        if index > 0 && args.pause > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(args.pause.min(600.0))).await;
        }
        let started = Instant::now();
        let outcome = core
            .parameter_set(&project.id, None, &args.name, value)
            .await
            .map_err(|e| e.to_string())?;
        let seconds = started.elapsed().as_secs_f64();
        let ok = outcome.version.is_some() && outcome.result.status == EngineStatus::Ok;
        all_ok &= ok;
        let last_seq = core
            .timeline_get(&project.id)
            .await
            .map_err(|e| e.to_string())?
            .rows
            .iter()
            .map(|row| row.seq)
            .max();
        let line = serde_json::json!({"timing": {
            "value": value, "seconds": seconds, "ok": ok, "last_seq": last_seq,
        }});
        println!("{line}");
    }
    Ok(all_ok)
}

#[tokio::main]
async fn main() {
    let code = match args() {
        Err(message) => {
            eprintln!("edit_timing: {message}");
            2
        }
        Ok(args) => match run(args).await {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(message) => {
                eprintln!("edit_timing: {message}");
                1
            }
        },
    };
    std::process::exit(code);
}
