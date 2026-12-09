//! The programs that Hotend's own programs start and look for beside themselves.
//!
//! This is the one list of them. The lookups take their file name from it, `hotend doctor`
//! checks every entry, and the payload build of the Windows installer reads it from this
//! file to know what to build and ship (`scripts/installer/helper_programs.py`). A new
//! helper is one more [`Helper::new`] in [`HELPERS`]; nothing else names it.
//!
//! Hotend's stand-in slicer is not a helper: only a build from a checkout has it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a helper called without arguments may take to end.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// A program beside Hotend's main programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Helper {
    /// Its name, without the platform's ending.
    pub program: &'static str,
    /// The cargo package that builds it.
    pub package: &'static str,
    /// Its exit code when it is called without arguments: it then does nothing else.
    pub usage_code: i32,
    /// What Hotend cannot do without it, after "Hotend cannot".
    pub needed_to: &'static str,
}

/// The sandbox launcher.
pub const LAUNCHER: Helper = Helper::new("hotend-sandbox", "hotend-sandbox", 125, "run any job");
/// The reader of the slicer's profiles.
pub const PROFILE_READER: Helper =
    Helper::new("hotend-profile-flatten", "hotend-slicer", 2, "slice");
/// The decoder of the camera's pictures.
pub const DECODER: Helper = Helper::new("hotend-decode", "hotend-decode", 2, "show the camera");

/// Every helper.
pub const HELPERS: [Helper; 3] = [LAUNCHER, PROFILE_READER, DECODER];

impl Helper {
    const fn new(
        program: &'static str,
        package: &'static str,
        usage_code: i32,
        needed_to: &'static str,
    ) -> Self {
        Self {
            program,
            package,
            usage_code,
            needed_to,
        }
    }

    /// The file name of its executable.
    pub fn file_name(&self) -> String {
        format!("{}{}", self.program, std::env::consts::EXE_SUFFIX)
    }

    /// Where it belongs: beside the running program. `None` when that is not known.
    pub fn beside(&self) -> Option<PathBuf> {
        Some(
            std::env::current_exe()
                .ok()?
                .parent()?
                .join(self.file_name()),
        )
    }

    /// Where it is: beside the running program, or one folder up when that runs from
    /// cargo's `deps` folder, as tests do. `None` when it is not there.
    pub fn locate(&self) -> Option<PathBuf> {
        self.locate_from(&std::env::current_exe().ok()?)
    }

    pub(crate) fn locate_from(&self, program: &Path) -> Option<PathBuf> {
        let dir = program.parent()?;
        let beside = dir.join(self.file_name());
        if beside.is_file() {
            return Some(beside);
        }
        let above = dir
            .parent()
            .filter(|_| dir.file_name().is_some_and(|name| name == "deps"))?;
        Some(above.join(self.file_name())).filter(|path| path.is_file())
    }

    /// Starts the helper at `path` without arguments, with an empty environment, and checks
    /// that it ends with [`Helper::usage_code`]: it is there for this computer, its
    /// libraries are too, and it is the program its name says. Otherwise why not, in words.
    pub fn check(&self, path: &Path) -> Result<(), String> {
        let mut command = Command::new(path);
        command
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::no_console_window(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("it does not start: {error}"))?;
        let deadline = Instant::now() + ANSWERS_WITHIN;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.code() == Some(self.usage_code) => return Ok(()),
                Ok(Some(status)) => {
                    return Err(format!("it does not answer as it should: {status}"));
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("it does not end".to_owned());
                }
                Err(error) => return Err(format!("it cannot be waited for: {error}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_helper_is_found_beside_the_program_or_above_cargos_deps_folder() {
        let top = tempfile::tempdir().unwrap();
        let deps = top.path().join("debug/deps");
        std::fs::create_dir_all(&deps).unwrap();
        let there = top.path().join("debug").join(PROFILE_READER.file_name());
        let find = |program: &str| PROFILE_READER.locate_from(&top.path().join(program));
        assert_eq!(find("debug/hotend"), None);
        assert_eq!(find("debug/deps/test-1"), None);
        std::fs::write(&there, "").unwrap();
        assert_eq!(find("debug/hotend"), Some(there.clone()));
        assert_eq!(find("debug/deps/test-1"), Some(there));
        // Only cargo's folder has the second place.
        std::fs::create_dir_all(top.path().join("debug/bin")).unwrap();
        assert_eq!(find("debug/bin/hotend"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_does_not_start_or_answers_otherwise_is_said_so() {
        use std::os::unix::fs::PermissionsExt;
        let top = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str, mode: u32| {
            let path = top.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let check = |path: &Path| DECODER.check(path);
        assert_eq!(check(&script("right", "exit 2", 0o755)), Ok(()));
        let other = check(&script("other", "exit 0", 0o755)).unwrap_err();
        assert!(other.contains("does not answer"), "{other}");
        let closed = check(&script("closed", "exit 2", 0o644)).unwrap_err();
        assert!(closed.contains("does not start"), "{closed}");
        assert!(check(&top.path().join("gone")).is_err());
    }
}
