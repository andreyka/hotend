//! A build whose model runs out of CPU time, through the product's path: the real worker in
//! the real sandbox, with a tiny CPU allowance. The core reports the limit (not a crash),
//! does not restart the job, keeps no crash folder and tells the person.
//!
//! Its own test binary: it puts a stand-in launcher in place for the whole process
//! (`HOTEND_SANDBOX_BIN`, honoured by debug builds) that runs the real launcher with every
//! `--cpu-seconds` set to 5, so that a spinning model reaches the limit within seconds.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use hotend_core::engine::{BuildRequest, EngineRequest};
use hotend_core::jobs::{JobConfig, JobError, JobFile, JobRunner, JobScope};
use hotend_core::paths::DataDir;
use hotend_core::store::Store;

/// A model that spins until the kernel stops it.
const SPIN: &str = "from build123d import *\nPARAMS = {}\n\ndef build(p, ctx):\n    \
                    while True:\n        pass\n";

#[tokio::test]
async fn a_model_that_runs_out_of_cpu_time_is_a_limit_not_a_crash() {
    let test = "a_model_that_runs_out_of_cpu_time_is_a_limit_not_a_crash";
    common::ensure_launcher();
    let exe = std::env::current_exe().unwrap();
    let real = exe
        .parent()
        .and_then(std::path::Path::parent)
        .unwrap()
        .join("hotend-sandbox");
    assert!(real.is_file(), "{}", real.display());
    let scripts = tempfile::tempdir().unwrap();
    let stand_in = scripts.path().join("small-cpu-launcher");
    std::fs::write(
        &stand_in,
        format!(
            "#!/bin/sh\nprevious=\nfor argument do\n  shift\n  if [ \"$previous\" = \
             --cpu-seconds ]; then argument=5; fi\n  set -- \"$@\" \"$argument\"\n  \
             previous=$argument\ndone\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: this test binary has this one test; nothing else reads the environment now.
    unsafe { std::env::set_var("HOTEND_SANDBOX_BIN", &stand_in) };

    let Some(runtime) = common::sandboxed_python(test).await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let data = DataDir::resolve(Some(tmp.path())).unwrap();
    let store = Arc::new(Store::open(&data.db_path()).unwrap());
    let runner = JobRunner::new(
        data.clone(),
        runtime,
        Arc::clone(&store),
        JobConfig::default(),
    );
    let scope = JobScope {
        run_id: Some("run-1".into()),
        ..JobScope::default()
    };
    let mut notices = runner.notices().subscribe();
    let mut request = BuildRequest {
        model_path: "model.py".into(),
        ..BuildRequest::default()
    };
    request.limits.wall_seconds = 60;
    let error = runner
        .run(
            &scope,
            &EngineRequest::Build(request),
            vec![("model.py", JobFile::Bytes(SPIN.as_bytes().to_vec()))],
        )
        .await
        .unwrap_err();
    let JobError::LimitReached { reason } = &error else {
        panic!("expected the CPU-time limit, got {error:?}");
    };
    assert_eq!(reason, "CPU time limit of 5 s reached by one process");
    assert_eq!(error.code(), "limit_reached");
    // What the assistant's tool error says.
    assert_eq!(
        error.to_string(),
        "the engine job ran out of computing time (CPU time limit of 5 s reached by one \
         process); it was not restarted. Fewer settings at once, a lighter model or a simpler \
         check may fit"
    );
    // Run once, not restarted, nothing kept, and the person is told.
    let jobs: Vec<String> = store
        .list_audit(None, 10)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == "job")
        .map(|entry| entry.outcome)
        .collect();
    assert_eq!(jobs, ["limit_reached"]);
    assert!(!data.root().join("crashes").exists());
    let notice = notices.try_recv().expect("the person is told");
    assert_eq!(
        notice.text,
        "[Hotend: the modelling engine ran out of computing time while running `build` (CPU \
         time limit of 5 s reached by one process); it was not restarted.]"
    );
    assert!(notices.try_recv().is_err());
}
