//! Condition c: a spare that refuses to start warm (the launcher's exit code 125, as on a
//! file system that keeps no modes) means cold from then on for that data folder.
//!
//! Its own test binary: it puts a stand-in launcher in place for the whole process
//! (`HOTEND_SANDBOX_BIN`, honoured by debug builds), one that refuses every warm start and
//! runs the real launcher for everything else.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use hotend_core::CoreConfig;

#[tokio::test]
async fn a_spare_that_refuses_to_start_warm_means_cold_from_then_on() {
    let test = "a_spare_that_refuses_to_start_warm_means_cold_from_then_on";
    common::ensure_launcher();
    let exe = std::env::current_exe().unwrap();
    let real = exe
        .parent()
        .and_then(std::path::Path::parent)
        .unwrap()
        .join("hotend-sandbox");
    assert!(real.is_file(), "{}", real.display());
    let scripts = tempfile::tempdir().unwrap();
    let stand_in = scripts.path().join("refusing-launcher");
    std::fs::write(
        &stand_in,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" --start-fd \"*) echo 'hotend-sandbox: the \
             sandbox cannot be applied on this machine: the job folder cannot be closed' >&2; \
             exit 125;; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: this test binary has this one test; nothing else reads the environment now.
    unsafe { std::env::set_var("HOTEND_SANDBOX_BIN", &stand_in) };

    let mut config = CoreConfig::default();
    config.jobs.warm_engine = true;
    config.jobs.spare_min_available_mb = 0;
    let Some(t) = common::open_core(test, config).await else {
        return;
    };
    let core = &t.core;
    let project = core.project_create("block").await.unwrap();
    let build = || async {
        core.parameter_set(&project.id, None, "side", 70.0)
            .await
            .unwrap();
    };
    core.model_build(
        &project.id,
        None,
        &common::model("plain_block.py"),
        BTreeMap::new(),
        "",
    )
    .await
    .unwrap();
    // The spare started after that build has refused by now.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !core.warm_engine_refused(),
        "not known before a build looks"
    );
    build().await;
    assert!(core.warm_engine_refused());
    // Cold from then on: no spare is started again, and every build runs cold.
    assert!(core.spare_engine().is_none());
    build().await;
    assert!(core.spare_engine().is_none());
    let jobs: Vec<_> = core
        .audit_log(Some(&project.id), 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == "job" && entry.name == "build")
        .collect();
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|entry| entry.outcome == "ok"));
    assert!(jobs.iter().all(|entry| entry.detail.get("warm").is_none()));
}
