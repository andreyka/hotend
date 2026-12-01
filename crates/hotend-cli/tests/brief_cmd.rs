//! `hotend brief`: prints the printer and material brief byte for byte as the core gives it
//! to a run (the block `Core::brief` returns, which is the `brief` parameter of a message).

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output};

fn hotend(data: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hotend"));
    command.arg("--data-dir").arg(data).args(args);
    command.env_remove("HOTEND_DATA_DIR");
    command.output().unwrap()
}

#[tokio::test]
async fn the_command_prints_the_brief_byte_for_byte() {
    let tmp = tempfile::tempdir().unwrap();
    let set = hotend(
        tmp.path(),
        &[
            "settings",
            "set",
            "--printer",
            "bambu-x2d",
            "--material",
            "pla-generic",
            "--plate-type",
            "textured-pei",
        ],
    );
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    let printed = hotend(tmp.path(), &["brief"]);
    assert!(
        printed.status.success(),
        "{}",
        String::from_utf8_lossy(&printed.stderr)
    );
    let core = hotend_core::Core::open(hotend_core::CoreConfig {
        data_dir: Some(tmp.path().to_path_buf()),
        secrets: hotend_core::SecretBackend::Custom(std::sync::Arc::new(
            hotend_core::MemorySecretStore::default(),
        )),
        ..hotend_core::CoreConfig::default()
    })
    .await
    .unwrap();
    let block = core.brief().await.unwrap();
    assert_eq!(printed.stdout, block.as_bytes());
    assert!(block.starts_with("[Hotend printer and material brief:"));
    // A project that does not exist is refused; the brief does not depend on one.
    let missing = hotend(tmp.path(), &["brief", "no-such-project"]);
    assert!(!missing.status.success());
}
