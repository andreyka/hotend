//! The spare engine (`hotend_core::spare`, `hotend_engine.warm`): a warm worker started
//! after the first build, used by the next one. Each test names the condition it checks.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use hotend_core::{Core, CoreConfig};
use serde_json::Value;

/// A core with the spare engine on, whatever the memory of the machine running the test.
fn warm_config() -> CoreConfig {
    let mut config = CoreConfig::default();
    config.jobs.warm_engine = true;
    config.jobs.spare_min_available_mb = 0;
    config
}

fn cold_config() -> CoreConfig {
    let mut config = CoreConfig::default();
    config.jobs.warm_engine = false;
    config
}

/// Waits until the spare engine has loaded its libraries: its worker sits in `/` and its
/// launcher's folder is sealed. Returns the launcher's pid and the folder.
async fn spare_ready(core: &Core) -> (u32, std::path::PathBuf) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(spare) = core.spare_engine() {
            return spare;
        }
        assert!(Instant::now() < deadline, "no spare engine was started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The job entries of the audit log, newest first.
async fn job_entries(core: &Core, project: &str) -> Vec<hotend_core::store::AuditEntry> {
    core.audit_log(Some(project), 200)
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == "job")
        .collect()
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| stat.split(") ").nth(1).is_some_and(|s| s.starts_with('Z')))
}

async fn gone(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    while alive(pid) {
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

/// A first build starts a spare; the next build uses it, says so in its audit entry, and
/// reports the import it did not pay as done before its start (conditions a, c, e).
#[tokio::test]
async fn the_build_after_the_first_runs_on_the_spare_and_says_so() {
    let test = "the_build_after_the_first_runs_on_the_spare_and_says_so";
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("block").await.unwrap();
    assert!(
        core.spare_engine().is_none(),
        "no spare before the first build"
    );
    let first = core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    assert!(first.version.is_some(), "{:?}", first.result.error);
    let (_, spare_dir) = spare_ready(core).await;
    let second = core
        .parameter_set(&project.id, None, "side", 70.0)
        .await
        .unwrap();
    assert!(second.version.is_some(), "{:?}", second.result.error);

    let jobs = job_entries(core, &project.id).await;
    let builds: Vec<&hotend_core::store::AuditEntry> =
        jobs.iter().filter(|entry| entry.name == "build").collect();
    assert_eq!(builds.len(), 2, "{jobs:#?}");
    // Newest first: the second build ran warm, in the spare's folder; the first cold.
    assert!(builds[0].detail.get("warm").is_some(), "{:#?}", builds[0]);
    assert_eq!(
        builds[0].detail["job_id"].as_str(),
        spare_dir.file_name().and_then(|n| n.to_str())
    );
    assert!(builds[1].detail.get("warm").is_none(), "{:#?}", builds[1]);
    let timings = &builds[0].detail["timings"];
    assert!(
        timings["prestart_import_s"].as_f64().unwrap() > 0.1,
        "{timings}"
    );

    let timeline = core.timeline_get(&project.id).await.unwrap();
    let names: Vec<&str> = timeline.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names
            .iter()
            .filter(|name| **name == "import before start")
            .count(),
        1,
        "{names:?}"
    );
    // A new spare waits for the next build.
    let (next, _) = spare_ready(core).await;
    assert!(alive(next));
}

/// Condition g: spares die with the core, at the idle limit and on project close.
#[tokio::test]
async fn spares_die_with_the_core_at_the_idle_limit_and_on_project_close() {
    let test = "spares_die_with_the_core_at_the_idle_limit_and_on_project_close";
    // Project close.
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let project = t.core.project_create("block").await.unwrap();
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, dir) = spare_ready(&t.core).await;
    t.core.project_closed(&project.id);
    assert!(gone(pid).await, "the spare outlived its project's close");
    assert!(t.core.spare_engine().is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    while dir.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!dir.exists(), "the spare's folder was left");

    // The core going away.
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, _) = spare_ready(&t.core).await;
    drop(t);
    assert!(gone(pid).await, "the spare outlived its core");

    // The idle limit.
    let mut config = warm_config();
    config.jobs.spare_idle_seconds = 2;
    let Some(t) = common::open_core(test, config).await else {
        return;
    };
    let project = t.core.project_create("block").await.unwrap();
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, _) = spare_ready(&t.core).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(gone(pid).await, "the spare outlived its idle limit");
    // Never recorded: one build job, no failure.
    let jobs = job_entries(&t.core, &project.id).await;
    assert_eq!(jobs.len(), 1, "{jobs:#?}");
    assert_eq!(jobs[0].outcome, "ok");
    // The next build starts cold, and a new spare follows it.
    let report = t
        .core
        .parameter_set(&project.id, None, "side", 70.0)
        .await
        .unwrap();
    assert!(report.version.is_some());
    let jobs = job_entries(&t.core, &project.id).await;
    assert!(jobs[0].detail.get("warm").is_none(), "{:#?}", jobs[0]);
}

/// A build that uses a device file runs on the spare as it does cold. The spare's processes
/// load their libraries before the job exists; the component loader (with its own imports,
/// `unicodedata` among them) and the job's `devices.json` are read after the go, when the
/// job folder is open, so the folder's seal is never opened for them. A synthetic device in
/// a temporary data directory.
#[tokio::test]
async fn a_build_with_a_device_file_runs_on_the_spare_as_it_does_cold() {
    let test = "a_build_with_a_device_file_runs_on_the_spare_as_it_does_cold";
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let core = &t.core;
    common::put_device(core, &common::synthetic_device("my_box"));
    let project = core.project_create("plate under a device").await.unwrap();
    let script = "from build123d import Box, Pos\n\
                  PARAMS = {'back': {'default': 2.0, 'min': 1.0, 'max': 3.0, 'unit': 'mm', \
                  'label': 'Back', 'provenance': 'style'}}\n\n\
                  def build(p, ctx):\n    \
                  box = ctx.component('my_box')\n    \
                  box.feature('flat')\n    \
                  pocket = box.reference.pocket('loose', ctx=ctx)\n    \
                  plate = Pos(0, 0, -pocket.gap - p.back / 2) * Box(100, 150, p.back)\n    \
                  pocket.place(Pos(0, 0, 0))\n    \
                  return {'plate': plate}\n";
    let first = core
        .model_build(&project.id, None, script, BTreeMap::new(), "")
        .await
        .unwrap();
    assert!(first.version.is_some(), "{:?}", first.result.error);
    let (_, spare_dir) = spare_ready(core).await;
    let second = core
        .parameter_set(&project.id, None, "back", 2.5)
        .await
        .unwrap();
    assert!(second.version.is_some(), "{:?}", second.result.error);

    let jobs = job_entries(core, &project.id).await;
    let builds: Vec<&hotend_core::store::AuditEntry> =
        jobs.iter().filter(|entry| entry.name == "build").collect();
    assert_eq!(builds.len(), 2, "{jobs:#?}");
    assert!(builds[0].detail.get("warm").is_some(), "{:#?}", builds[0]);
    assert_eq!(
        builds[0].detail["job_id"].as_str(),
        spare_dir.file_name().and_then(|n| n.to_str())
    );
    let question = "Device file \"Synthetic box\" asks: \"Is the flat area 20 mm square? \
                    Measure it.\"";
    for report in [&first, &second] {
        let [device_use] = report.result.components.as_slice() else {
            panic!("one component: {:?}", report.result.components);
        };
        assert_eq!(device_use.id, "my_box");
        assert_eq!(device_use.name, "\"Synthetic box\"");
        let asked = report.result.questions.as_deref().unwrap_or_default();
        assert!(
            asked
                .iter()
                .any(|q| q.requirement == "my_box_flat" && q.quoted && q.text == question),
            "{asked:?}"
        );
    }
}

/// Same results warm as cold, file by file (condition b, 4).
#[tokio::test]
async fn every_sample_model_gives_the_same_result_warm_as_cold() {
    let test = "every_sample_model_gives_the_same_result_warm_as_cold";
    let Some(cold) = common::open_core(test, cold_config()).await else {
        return;
    };
    let Some(warm) = common::open_core(test, warm_config()).await else {
        return;
    };
    let models = sample_models();
    assert!(models.len() >= 8, "{models:?}");
    let mut compared = 0;
    for name in &models {
        let code = common::model(name);
        let cold_project = cold.core.project_create(name).await.unwrap();
        let cold_report = cold
            .core
            .model_build(&cold_project.id, None, &code, BTreeMap::new(), "")
            .await
            .unwrap();
        let warm_project = warm.core.project_create(name).await.unwrap();
        // A spare is ready for every model: the build before it started one.
        if warm.core.spare_engine().is_none() {
            warm.core
                .model_build(
                    &warm_project.id,
                    None,
                    &common::model("plain_block.py"),
                    BTreeMap::new(),
                    "",
                )
                .await
                .unwrap();
        }
        spare_ready(&warm.core).await;
        let warm_report = warm
            .core
            .model_build(&warm_project.id, None, &code, BTreeMap::new(), "")
            .await
            .unwrap();
        let last = job_entries(&warm.core, &warm_project.id).await;
        assert!(
            last[0].detail.get("warm").is_some(),
            "{name}: {:#?}",
            last[0]
        );
        assert_eq!(
            facts(&cold_report.result),
            facts(&warm_report.result),
            "{name}: the results differ"
        );
        if let (Some(cold_version), Some(warm_version)) =
            (&cold_report.version, &warm_report.version)
        {
            let cold_dir = cold
                .core
                .version_get(&cold_project.id, cold_version.number)
                .await
                .unwrap()
                .dir;
            let warm_dir = warm
                .core
                .version_get(&warm_project.id, warm_version.number)
                .await
                .unwrap()
                .dir;
            for file in ["model.step", "model.brep", "mesh.json", "model.parts.json"] {
                let a = normalised(&cold_dir.join(file));
                let b = normalised(&warm_dir.join(file));
                if a != b {
                    let (a, b) = (String::from_utf8_lossy(&a), String::from_utf8_lossy(&b));
                    let at = a
                        .lines()
                        .zip(b.lines())
                        .position(|(x, y)| x != y)
                        .unwrap_or(0);
                    let show = |text: &str| {
                        text.lines()
                            .skip(at.saturating_sub(1))
                            .take(3)
                            .collect::<Vec<_>>()
                            .join(" | ")
                    };
                    panic!(
                        "{name}: {file} differs warm from cold at line {at}:\n cold {}\n warm {}",
                        show(&a),
                        show(&b)
                    );
                }
            }
            compared += 1;
        }
    }
    assert!(compared >= 8, "only {compared} models built a version");
}

/// The program the job runs, inside a build: the model process's working directory, the
/// lookups and Python's temporary folder, with the job folder written as `<job>`.
const ENVIRONMENT_REPORT: &str = r#"
import os, tempfile
from build123d import *
PARAMS = {}

def build(p, ctx):
    job = os.getcwd()
    def shown(value):
        return "unset" if value is None else value.replace(job, "<job>")
    print("cwd=" + shown(os.getcwd()).replace(job, "<job>"))
    for name in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
        print(name + "=" + shown(os.environ.get(name)))
    print("tempdir=" + shown(tempfile.gettempdir()))
    return Box(10, 10, 10)
"#;

/// Condition 3: after the go, before any line of the job, the job sees what a cold job sees.
#[tokio::test]
async fn a_warm_job_sees_the_environment_of_a_cold_one() {
    let test = "a_warm_job_sees_the_environment_of_a_cold_one";
    let Some(cold) = common::open_core(test, cold_config()).await else {
        return;
    };
    let Some(warm) = common::open_core(test, warm_config()).await else {
        return;
    };
    let project = cold.core.project_create("env").await.unwrap();
    let cold_report = cold
        .core
        .model_build(&project.id, None, ENVIRONMENT_REPORT, BTreeMap::new(), "")
        .await
        .unwrap();
    let project = warm.core.project_create("env").await.unwrap();
    warm.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    spare_ready(&warm.core).await;
    let warm_report = warm
        .core
        .model_build(&project.id, None, ENVIRONMENT_REPORT, BTreeMap::new(), "")
        .await
        .unwrap();
    assert!(
        job_entries(&warm.core, &project.id).await[0]
            .detail
            .get("warm")
            .is_some()
    );
    let cold_lines = cold_report.result.stdout;
    assert!(cold_lines.contains("cwd=<job>"), "{cold_lines}");
    assert!(cold_lines.contains("tempdir=<job>/"), "{cold_lines}");
    assert!(!cold_lines.contains(".hotend-no-home"), "{cold_lines}");
    assert_eq!(cold_lines, warm_report.result.stdout);
}

/// Condition a: a line that comes before the folder is open fails the job; it starts no
/// work and writes no result.
#[tokio::test]
async fn a_line_sent_before_the_go_fails_and_starts_no_work() {
    use hotend_sandbox::{Policy, Profile, WarmLaunch};
    use tokio::io::AsyncWriteExt;
    let test = "a_line_sent_before_the_go_fails_and_starts_no_work";
    let Some(runtime) = common::sandboxed_python(test).await else {
        return;
    };
    let job = tempfile::tempdir().unwrap();
    let mut policy = Policy::new(Profile::Engine, job.path());
    for path in &runtime.read_only {
        policy = policy.read_only(path);
    }
    let launch = hotend_sandbox::warm_command(
        &policy,
        &runtime.python,
        [
            "-I".as_ref(),
            "-m".as_ref(),
            "hotend_engine.warm".as_ref(),
            job.path().as_os_str(),
        ],
        60,
    )
    .unwrap();
    let WarmLaunch::Warm { command, start } = launch else {
        panic!("Linux starts warm");
    };
    let mut command = tokio::process::Command::from(command);
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    drop(command);
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"go\n").await.unwrap();
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("the worker did not end")
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_ne!(output.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("PermissionError"), "{stderr}");
    drop(start);
    assert!(!job.path().join("result.json").exists());
    assert!(!job.path().join(".engine-scratch").exists());
}

/// Change 2 of the start signal: an error from the go makes the core kill the spare's
/// launcher and run the job cold.
#[tokio::test]
async fn an_error_from_the_go_kills_the_spare_and_runs_the_job_cold() {
    let test = "an_error_from_the_go_kills_the_spare_and_runs_the_job_cold";
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let project = t.core.project_create("block").await.unwrap();
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, dir) = spare_ready(&t.core).await;
    // A launcher that cannot answer: stopped.
    // SAFETY: signals the spare's launcher, a process this test's core started.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGSTOP) }, 0);
    let report = t
        .core
        .parameter_set(&project.id, None, "side", 70.0)
        .await
        .unwrap();
    assert!(report.version.is_some(), "{:?}", report.result.error);
    let jobs = job_entries(&t.core, &project.id).await;
    assert!(jobs[0].detail.get("warm").is_none(), "{:#?}", jobs[0]);
    assert_ne!(
        jobs[0].detail["job_id"].as_str(),
        None,
        "the cold job has its own entry"
    );
    assert!(gone(pid).await, "the stopped launcher was not killed");
    assert_eq!(jobs.iter().filter(|e| e.name == "build").count(), 2);
    assert!(!dir.exists() || dir.read_dir().is_ok());
}

/// Condition d: a launcher killed with SIGKILL leaves its folder sealed; the core's cleanup
/// gives it back its rights and removes it, and no process of the spare is left.
#[tokio::test]
async fn a_spare_killed_with_sigkill_is_cleaned_up() {
    use std::os::unix::fs::PermissionsExt;
    let test = "a_spare_killed_with_sigkill_is_cleaned_up";
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let project = t.core.project_create("block").await.unwrap();
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, dir) = spare_ready(&t.core).await;
    // SAFETY: signals the spare's launcher, a process this test's core started.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
    assert!(gone(pid).await);
    let marker = dir.to_string_lossy().into_owned();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !processes_mentioning(&marker).is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(processes_mentioning(&marker), Vec::<u32>::new());
    let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0, "the killed launcher left the folder open");
    t.core.project_closed(&project.id);
    let deadline = Instant::now() + Duration::from_secs(15);
    while dir.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!dir.exists(), "the sealed folder was not removed");
}

/// Condition f: a spare has nothing a cold worker would not have, and nothing of a project.
#[tokio::test]
async fn a_spare_holds_no_secret_and_nothing_of_a_project() {
    let test = "a_spare_holds_no_secret_and_nothing_of_a_project";
    let Some(t) = common::open_core(test, warm_config()).await else {
        return;
    };
    let project = t.core.project_create("block").await.unwrap();
    t.core
        .model_build(
            &project.id,
            None,
            &common::model("plain_block.py"),
            BTreeMap::new(),
            "",
        )
        .await
        .unwrap();
    let (pid, dir) = spare_ready(&t.core).await;
    let read = |path: String| std::fs::read(path).unwrap_or_default();
    // The launcher: no environment of its own, as for a cold job, but the user's runtime
    // folder, where it keeps its CPU lease (the launcher reads it; the program never
    // gets it).
    let environ = read(format!("/proc/{pid}/environ"));
    let expected = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| {
            let mut entry = b"XDG_RUNTIME_DIR=".to_vec();
            entry.extend_from_slice(std::os::unix::ffi::OsStrExt::as_bytes(dir.as_os_str()));
            entry.push(0);
            entry
        })
        .unwrap_or_default();
    assert_eq!(
        String::from_utf8_lossy(&environ),
        String::from_utf8_lossy(&expected)
    );
    let cmdline = String::from_utf8_lossy(&read(format!("/proc/{pid}/cmdline"))).into_owned();
    let args: Vec<&str> = cmdline.split('\0').filter(|a| !a.is_empty()).collect();
    assert!(!cmdline.contains(&project.id), "{args:?}");
    assert!(!cmdline.contains(common::TEST_KEY), "{args:?}");
    let program = args.iter().position(|a| *a == "--").unwrap();
    assert_eq!(
        &args[program + 2..],
        ["-I", "-m", "hotend_engine.warm", dir.to_str().unwrap()]
    );
    for flag in ["--start-fd", "--idle-seconds", "--job"] {
        assert!(args.contains(&flag), "{args:?}");
    }
    // The job folder is the only path of the job: a new folder under the jobs folder.
    assert_eq!(dir.parent(), Some(t.tmp.path().join("jobs").as_path()));
    // The launcher's arguments are those of a cold build of the same folder, with the start
    // channel and the idle limit added and the warm module in place of the worker module.
    // The launcher builds the program's environment from those arguments alone (its own
    // holds only the runtime folder, above), so the spare gets exactly the environment a
    // cold worker gets.
    let runtime = common::sandboxed_python(test).await.unwrap();
    let mut policy = hotend_sandbox::Policy::new(hotend_sandbox::Profile::Engine, &dir);
    let wall_seconds = hotend_core::engine::EngineLimits::default().wall_seconds;
    policy.limits = hotend_sandbox::Limits {
        wall_seconds,
        cpu_seconds: wall_seconds * policy.limits.cpus,
        memory_mb: hotend_core::JobConfig::default().memory_mb,
        ..hotend_sandbox::Profile::Engine.default_limits()
    };
    for path in &runtime.read_only {
        policy = policy.read_only(path);
    }
    let cold = hotend_sandbox::command(
        &policy,
        &runtime.python,
        [
            "-I".as_ref(),
            "-m".as_ref(),
            "hotend_engine.worker".as_ref(),
            dir.as_os_str(),
        ],
    )
    .unwrap();
    let cold: Vec<String> = cold
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut warm: Vec<String> = args[1..].iter().map(|arg| (*arg).to_owned()).collect();
    for flag in ["--start-fd", "--idle-seconds"] {
        let at = warm.iter().position(|arg| arg == flag).unwrap();
        warm.drain(at..at + 2);
    }
    let module = warm
        .iter()
        .position(|arg| arg == "hotend_engine.warm")
        .unwrap();
    warm[module] = "hotend_engine.worker".to_owned();
    assert_eq!(warm, cold);
}

/// The ids of live processes whose command line mentions `marker`.
fn processes_mentioning(marker: &str) -> Vec<u32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|line| String::from_utf8_lossy(&line).contains(marker))
                && alive(*pid)
        })
        .collect()
}

/// The sample models, the broken ones among them (their errors must be the same too), but
/// not the one that is random on purpose: it differs from itself cold as well.
fn sample_models() -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../python/tests/models");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".py") && name != "broken_nondeterministic.py")
        .collect();
    names.sort();
    assert!(
        names.iter().any(|name| name == "text_plate.py"),
        "{names:?}"
    );
    names
}

/// A result without what differs from run to run: timings and the job's own paths.
fn facts(result: &hotend_core::EngineResult) -> Value {
    let mut value = serde_json::to_value(result).unwrap();
    if let Some(map) = value.as_object_mut() {
        map.remove("timings");
    }
    value
}

/// A file's bytes as compared; a STEP file in its [`step_canonical`] form.
fn normalised(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap_or_default();
    if path.extension().is_some_and(|e| e == "step") {
        return step_canonical(&String::from_utf8_lossy(&bytes)).into_bytes();
    }
    bytes
}

/// The entity that opens a STEP file's presentation section.
const PRESENTATION_START: &str = "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION(";

/// A STEP file as compared, warm against cold.
///
/// - Everything before the first entity whose body begins with
///   `MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION(` (the presentation section) is
///   kept byte for byte, the header among it: the export writes a fixed timestamp
///   (`1970-01-01T00:00:00`), so its `FILE_NAME(` line is the same in every build.
/// - The presentation section, from that entity to the last entity of the data, is kept as
///   trees: each entity of the section is written with every reference to another entity of
///   the section replaced by that entity, written the same way, and every reference before
///   the section (the geometry) kept as its number, which is the same in both files since
///   that part is the same byte for byte. The trees that nothing else in the section refers
///   to (one per part: its colour block) are sorted. So which part or shape a colour belongs
///   to, every colour value and every style survive; only the order in which the blocks are
///   written, and the numbers that order gives them, do not. That order varies between two
///   cold builds as well (two orders seen in six cold builds of cable_box and of lidded_box).
/// - What follows the last entity (`ENDSEC;`, `END-ISO-10303-21;`) is kept as it is.
fn step_canonical(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines
        .iter()
        .position(|line| entity_body(line).is_some_and(|b| b.starts_with(PRESENTATION_START)))
    else {
        return lines.join("\n");
    };
    let first_id = entity_id(lines[start]).unwrap_or(u64::MAX);
    // The section's entities, each joined into one string up to its closing `;`.
    let mut entities: BTreeMap<u64, String> = BTreeMap::new();
    let mut trailer = Vec::new();
    let mut current = String::new();
    for line in &lines[start..] {
        if current.is_empty() && entity_id(line).is_none() {
            trailer.push(*line);
            continue;
        }
        current.push_str(line.trim());
        if current.ends_with(';') {
            let id = entity_id(&current).unwrap_or(0);
            let body = entity_body(&current).unwrap_or_default().to_owned();
            entities.insert(id, body);
            current.clear();
        }
    }
    let in_section = |id: u64| id >= first_id && entities.contains_key(&id);
    let mut referenced = std::collections::BTreeSet::new();
    for body in entities.values() {
        for id in references(body) {
            if in_section(id) {
                referenced.insert(id);
            }
        }
    }
    fn render(id: u64, entities: &BTreeMap<u64, String>, first_id: u64, depth: usize) -> String {
        let body = &entities[&id];
        if depth > 64 {
            return body.clone();
        }
        let mut out = String::new();
        let mut rest = body.as_str();
        while let Some(at) = rest.find('#') {
            out.push_str(&rest[..at]);
            let digits: String = rest[at + 1..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let reference = digits.parse::<u64>().ok();
            match reference {
                Some(target) if target >= first_id && entities.contains_key(&target) => {
                    out.push('{');
                    out.push_str(&render(target, entities, first_id, depth + 1));
                    out.push('}');
                }
                _ => {
                    out.push('#');
                    out.push_str(&digits);
                }
            }
            rest = &rest[at + 1 + digits.len()..];
        }
        out.push_str(rest);
        out
    }
    let mut roots: Vec<String> = entities
        .keys()
        .filter(|id| !referenced.contains(id))
        .map(|id| render(*id, &entities, first_id, 0))
        .collect();
    roots.sort();
    let mut out = lines[..start].join("\n");
    out.push_str("\n-- presentation blocks, sorted --\n");
    out.push_str(&roots.join("\n"));
    out.push('\n');
    out.push_str(&trailer.join("\n"));
    out
}

/// The number of an entity line `#N = ...`.
fn entity_id(line: &str) -> Option<u64> {
    let rest = line.trim_start().strip_prefix('#')?;
    let (number, after) = rest.split_once('=')?;
    let _ = after;
    number.trim().parse().ok()
}

/// What follows `=` on an entity line.
fn entity_body(line: &str) -> Option<&str> {
    entity_id(line)?;
    Some(line.split_once('=')?.1.trim())
}

/// The entity numbers a body refers to.
fn references(body: &str) -> Vec<u64> {
    body.split('#')
        .skip(1)
        .filter_map(|part| {
            part.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .collect()
}

/// A small STEP file with two parts' colour blocks, in either order (and numbered the way
/// that order numbers them), and with an optional change.
fn sample_step(swap_order: bool, change: &dyn Fn(String) -> String) -> String {
    let head = "ISO-10303-21;\nHEADER;\nFILE_NAME('x','2026-12-01T10:00:00',(''),(''),'','','');\n\
                ENDSEC;\nDATA;\n#1 = CARTESIAN_POINT('',(0.,0.,0.));\n#2 = MANIFOLD_SOLID_BREP('a',#1);\n\
                #3 = MANIFOLD_SOLID_BREP('b',#1);\n#4 = GEOMETRIC_REPRESENTATION_CONTEXT(3);\n\
                #5 = GEOMETRIC_REPRESENTATION_CONTEXT(3);\n";
    let block = |first: u64, item: u64, context: u64, rgb: &str| {
        format!(
            "#{a} = MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',(\n    #{b}),#{context});\n\
             #{b} = STYLED_ITEM('color',(#{c}),#{item});\n#{c} = PRESENTATION_STYLE_ASSIGNMENT((#{d}));\n\
             #{d} = SURFACE_STYLE_USAGE(.BOTH.,#{e});\n#{e} = COLOUR_RGB('',{rgb});\n",
            a = first,
            b = first + 1,
            c = first + 2,
            d = first + 3,
            e = first + 4
        )
    };
    let (orange, blue) = ("0.96,0.52,0.09", "0.29,0.47,0.65");
    let blocks = if swap_order {
        block(6, 3, 5, blue) + &block(11, 2, 4, orange)
    } else {
        block(6, 2, 4, orange) + &block(11, 3, 5, blue)
    };
    change(format!("{head}{blocks}ENDSEC;\nEND-ISO-10303-21;\n"))
}

#[test]
fn the_step_comparison_ignores_only_the_order_of_the_colour_blocks() {
    let same = |text: String| text;
    let reference = step_canonical(&sample_step(false, &same));
    // The same blocks in the other order, numbered by it: equal.
    assert_eq!(step_canonical(&sample_step(true, &same)), reference);
    // Another timestamp: different, since the header is compared byte for byte too.
    let later = sample_step(false, &|t| t.replace("10:00:00", "11:30:00"));
    assert_ne!(step_canonical(&later), reference);
    // One geometry entity changed: different.
    let geometry = sample_step(false, &|t| t.replace("(0.,0.,0.)", "(0.,0.,1.)"));
    assert_ne!(step_canonical(&geometry), reference);
    // One colour value changed: different.
    let colour = sample_step(false, &|t| t.replace("0.96,0.52,0.09", "0.96,0.52,0.10"));
    assert_ne!(step_canonical(&colour), reference);
    // The two parts' colours swapped: different, in either order of the blocks.
    let swap = |t: String| {
        t.replace("0.96,0.52,0.09", "@")
            .replace("0.29,0.47,0.65", "0.96,0.52,0.09")
            .replace('@', "0.29,0.47,0.65")
    };
    assert_ne!(step_canonical(&sample_step(false, &swap)), reference);
    assert_ne!(step_canonical(&sample_step(true, &swap)), reference);
    // A colour block moved to the other part's context: different.
    let context = sample_step(false, &|t| t.replace("#7),#4);", "#7),#5);"));
    assert_ne!(step_canonical(&context), reference);
}
