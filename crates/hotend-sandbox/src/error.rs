//! The error type shared by the library and the launcher.

use std::path::{Path, PathBuf};

/// Exit code of the launcher when the sandbox could not be applied. The program was not started.
pub const EXIT_SANDBOX_FAILED: i32 = 125;
/// Exit code of the launcher when it killed the process tree at the wall-clock limit.
pub const EXIT_WALL_CLOCK: i32 = 124;
/// Exit code of the launcher when it killed the process tree at its process, memory or disk
/// limit, or the job ended at the CPU-time limit of one of its processes; the reason is on
/// stderr (`hotend-sandbox: ... limit ...`).
pub const EXIT_LIMIT: i32 = 123;
/// Exit code of the launcher when the program exists but could not be executed.
pub const EXIT_NOT_EXECUTABLE: i32 = 126;
/// Exit code of the launcher when the program was not found.
pub const EXIT_NOT_FOUND: i32 = 127;

/// Why a sandboxed command could not be prepared or started.
///
/// Every variant means the program did not run. Messages never contain environment values.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    /// This operating system has no backend yet.
    #[error("sandboxing is not supported on {platform} yet: {detail}")]
    NotSupported {
        platform: &'static str,
        detail: &'static str,
    },

    /// The machine lacks a mechanism a guarantee depends on. Nothing weaker is used instead.
    #[error("the sandbox cannot be applied on this machine: {0}")]
    Unavailable(String),

    /// The policy or the command line is wrong; fix the caller.
    #[error("invalid sandbox policy: {0}")]
    InvalidPolicy(String),

    /// The launcher binary is missing.
    #[error(
        "sandbox launcher not found at {path}; it belongs next to the running program ({})",
        launcher_advice(path)
    )]
    LauncherNotFound { path: PathBuf },

    /// A confinement step failed while the child was being set up.
    #[error("sandbox setup failed at step `{step}`: {message}")]
    Setup { step: String, message: String },

    /// The sandbox was applied but the program could not be executed.
    #[error("cannot start `{program}`: {message}")]
    Exec {
        program: String,
        message: String,
        not_found: bool,
    },

    /// `hotend-sandbox probe` did not produce a usable report.
    #[error("sandbox probe failed: {0}")]
    Probe(String),
}

/// Where a launcher that is not at `path` comes from: Setup, or a build of the checkout.
fn launcher_advice(path: &Path) -> &'static str {
    if crate::in_setup_layout(path) {
        "run Hotend's Setup again"
    } else {
        "in a development checkout: `cargo build -p hotend-sandbox`"
    }
}

impl SandboxError {
    /// The launcher exit code for this error (PROTOCOL.md section 7).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Exec {
                not_found: true, ..
            } => EXIT_NOT_FOUND,
            Self::Exec { .. } => EXIT_NOT_EXECUTABLE,
            _ => EXIT_SANDBOX_FAILED,
        }
    }
}

/// Prints a launcher message to stderr. Unlike `eprintln!` it never panics: a closed stderr
/// must not change the launcher's exit code.
pub(crate) fn report(message: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "hotend-sandbox: {message}");
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// An installed Hotend is sent to Setup, a checkout to the build command.
    #[test]
    fn a_missing_launcher_says_where_it_comes_from() {
        let top = tempfile::tempdir().unwrap();
        let path = top.path().join("hotend/bin/hotend-sandbox");
        let text = || SandboxError::LauncherNotFound { path: path.clone() }.to_string();
        assert!(text().contains("cargo build -p hotend-sandbox"));
        std::fs::create_dir_all(top.path().join("hotend/bin")).unwrap();
        std::fs::write(top.path().join("hotend/hotend-payload.json"), "{}").unwrap();
        let installed = text();
        assert!(
            installed.contains("(run Hotend's Setup again)"),
            "{installed}"
        );
        assert!(!installed.contains("cargo"), "{installed}");
    }
}
