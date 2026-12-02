//! A spare engine: a warm worker started before its job is known (`hotend_engine.warm`,
//! `hotend_sandbox::warm`), so that an edit does not pay for the engine's start and imports.
//!
//! What is decided here, in the core:
//! - Only when [`crate::jobs::JobConfig::warm_engine`] is set: in the long-lived cores of
//!   the window and of `hotend chat` ([`crate::jobs::JobConfig::long_lived`]) unless
//!   `HOTEND_SPARE_ENGINE=off`, never in a one-shot command. With it off nothing here runs
//!   and every job starts cold.
//! - [`crate::Core::project_closed`] discards the spare. The window does not tell the core
//!   when it leaves a project (no command does), so there a spare waits out its idle limit.
//! - No spare when a project opens. One is started after the first build (an edit is one)
//!   and after every build that used one; never more than one.
//! - None while less than [`crate::jobs::JobConfig::spare_min_available_mb`] of memory is
//!   available (6 GB by default): a spare holds about 0.8 GB.
//! - A spare waits at most [`crate::jobs::JobConfig::spare_idle_seconds`] (3 minutes) for
//!   its job; the launcher then kills it. It serves one build and is never reused.
//! - A spare is discarded when what it was started for no longer holds: another runtime,
//!   other engine settings (memory, wall-clock limit). The data revisions of a core are
//!   fixed for its lifetime, and a spare does not outlive its core.
//! - A spare holds nothing of any project: its folder is a new, empty job folder named by a
//!   fresh id, sealed by the launcher until the go; its arguments and environment are a
//!   cold worker's, with `hotend_engine.warm` in place of `hotend_engine.worker`.
//! - Using it: the go, then the job's files, then the line `go` on the worker's stdin.
//!   Any error from the go means the launcher may or may not have started the job: the
//!   spare is killed and the job starts cold. If the go succeeded but the line cannot be
//!   written (the worker went away in between), the launcher is stopped and the job is
//!   reported as crashed: the runner's existing restart runs it once more, and a restart
//!   never takes a spare, so it runs cold. The crash is kept and the person told, as for
//!   any crash.
//! - A spare that refuses to start warm (the launcher's exit code 125: a file system that
//!   keeps no modes) means cold from then on for this core's data folder; said once.
//! - A spare that ends unused (its idle limit, the core closing its end of the start
//!   channel, a project closing, being discarded) is no job and no failure: it leaves no
//!   audit entry and no timeline row.
//! - Its folder is removed once its launcher has gone. A launcher killed with SIGKILL while
//!   the folder was sealed leaves it at mode 000; [`remove_job_folder`] gives a folder the
//!   core created under its jobs folder its owner's rights back before removing it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hotend_sandbox::{StartSignal, WarmLaunch};
use tokio::process::Child;

use crate::paths::DataDir;
use crate::runtime::PythonRuntime;
use crate::util::{is_valid_id, new_id};

/// How long the launcher may take to answer the go.
pub(crate) const GO_TIMEOUT: Duration = Duration::from_secs(5);
/// The line that tells a warm worker its job is ready.
const GO_LINE: &[u8] = b"go\n";
/// The launcher's exit code when the sandbox, the seal among it, could not be applied.
const EXIT_SANDBOX_FAILED: i32 = 125;

/// What a spare was started for; a job that needs anything else starts cold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpareKey {
    pub python: PathBuf,
    pub read_only: Vec<PathBuf>,
    pub memory_mb: u64,
    pub wall_seconds: u64,
}

/// A warm worker waiting for its job.
pub(crate) struct Spare {
    pub id: String,
    pub dir: PathBuf,
    child: Option<Child>,
    start: Option<StartSignal>,
    key: SpareKey,
    spawned: Instant,
}

/// A spare whose job has started: its folder is open and its wall clock runs.
pub(crate) struct Started {
    pub child: Child,
    /// How long it waited, ready, before the job came.
    pub waited: Duration,
}

impl Spare {
    /// Starts a spare for builds under `key`: a warm worker in a new, empty job folder.
    /// `None` when no warm start can be made here (not Linux, an unconfined debug run).
    pub fn spawn(
        data: &DataDir,
        runtime: &PythonRuntime,
        key: &SpareKey,
        idle_seconds: u64,
    ) -> std::io::Result<Option<Self>> {
        let id = new_id();
        let dir = data.job_dir(&id).map_err(std::io::Error::other)?;
        std::fs::create_dir(&dir)?;
        // The policy a cold build in this folder gets (`crate::jobs::engine_policy`).
        let policy =
            crate::jobs::engine_policy(&dir, key.wall_seconds, key.memory_mb, &key.read_only);
        let launch = hotend_sandbox::warm_command(
            &policy,
            &runtime.python,
            [
                "-I".as_ref(),
                "-m".as_ref(),
                "hotend_engine.warm".as_ref(),
                dir.as_os_str(),
            ],
            idle_seconds,
        )
        .map_err(std::io::Error::other);
        let (command, start) = match launch {
            Ok(WarmLaunch::Warm { command, start }) => (command, start),
            Ok(WarmLaunch::Cold { .. }) => {
                let _ = std::fs::remove_dir(&dir);
                return Ok(None);
            }
            Err(error) => {
                let _ = std::fs::remove_dir(&dir);
                return Err(error);
            }
        };
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let spawned = command.spawn();
        // The command holds the launcher's end of the start channel: only the launcher may.
        drop(command);
        let child = match spawned {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir(&dir);
                return Err(error);
            }
        };
        Ok(Some(Self {
            id,
            dir,
            child: Some(child),
            start: Some(start),
            key: key.clone(),
            spawned: Instant::now(),
        }))
    }

    /// The launcher's exit code, if it has ended.
    fn exited(&mut self) -> Option<Option<i32>> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => Some(status.code()),
            Ok(None) => None,
            Err(_) => Some(None),
        }
    }

    /// Gives the job its go. On success the folder is open and the worker waits for its
    /// line ([`write_go_line`]). On any error the spare is killed and its folder removed
    /// before this returns: the launcher may have taken the go or not, so it is never used.
    pub async fn start(mut self) -> Option<Started> {
        let mut signal = self.start.take()?;
        let answered = tokio::task::spawn_blocking(move || {
            let answer = signal.go(GO_TIMEOUT);
            (answer, signal)
        })
        .await;
        match answered {
            Ok((Ok(()), signal)) => {
                // Kept until the job ends: dropping it after the go changes nothing.
                drop(signal);
                let child = self.child.take()?;
                // The folder now belongs to the job, and is removed with it.
                self.dir = PathBuf::new();
                Some(Started {
                    child,
                    waited: self.spawned.elapsed(),
                })
            }
            _ => {
                // Killed and its folder gone before this returns, so the job can start cold
                // in a folder of the same name.
                if let Some(mut child) = self.child.take() {
                    let _ = child.kill().await;
                }
                remove_job_folder(&self.dir);
                self.dir = PathBuf::new();
                None
            }
        }
    }
}

impl Drop for Spare {
    /// Withdraws a spare that was not used: its start channel closes, so the launcher kills
    /// its tree and gives the folder its mode back; the folder is removed once the launcher
    /// has gone (on a thread, since a drop cannot wait).
    fn drop(&mut self) {
        drop(self.start.take());
        let dir = std::mem::take(&mut self.dir);
        let Some(mut child) = self.child.take() else {
            if !dir.as_os_str().is_empty() {
                remove_job_folder(&dir);
            }
            return;
        };
        let reaper = std::thread::Builder::new()
            .name("hotend-spare-reaper".to_owned())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match child.try_wait() {
                        Ok(None) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Ok(None) => {
                            let _ = child.start_kill();
                            let deadline = Instant::now() + Duration::from_secs(5);
                            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline
                            {
                                std::thread::sleep(Duration::from_millis(20));
                            }
                            break;
                        }
                        _ => break,
                    }
                }
                remove_job_folder(&dir);
            });
        drop(reaper);
    }
}

/// Tells a started warm worker that its job is ready.
pub(crate) async fn write_go_line(child: &mut Child) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("the warm worker has no stdin"))?;
    stdin.write_all(GO_LINE).await?;
    stdin.shutdown().await
}

/// Removes a job folder the core created under its jobs folder, after [`unseal`].
pub(crate) fn remove_job_folder(dir: &Path) {
    unseal(dir);
    let _ = std::fs::remove_dir_all(dir);
}

/// Gives a job folder that a killed launcher left sealed (mode 000) its owner's rights back,
/// so it can be removed. Only a real folder named by a job id is touched, never through a
/// link; anything else is left as it is.
pub(crate) fn unseal(dir: &Path) {
    #[cfg(unix)]
    if dir
        .file_name()
        .is_some_and(|name| is_valid_id(&name.to_string_lossy()))
        && let Ok(meta) = std::fs::symlink_metadata(dir)
        && meta.is_dir()
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o700 != 0o700 {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// The memory the kernel says is available, in megabytes (`MemAvailable`).
fn available_mb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024)
}

/// The one spare of a job runner, and whether warm starts are possible at all.
#[derive(Default)]
pub(crate) struct SparePool {
    slot: Mutex<Option<Spare>>,
    /// A spare refused to start warm here; every job starts cold from now on.
    refused: AtomicBool,
}

impl std::fmt::Debug for SparePool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SparePool")
            .field("refused", &self.refused.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl SparePool {
    /// Takes the spare for a job under `key`, if there is a live one that fits. A spare
    /// that has ended, or that was started for something else, is discarded.
    pub fn take(&self, key: &SpareKey) -> Option<Spare> {
        let mut spare = self.slot.lock().ok()?.take()?;
        if let Some(code) = spare.exited() {
            self.note_refusal(code);
            return None;
        }
        (spare.key == *key).then_some(spare)
    }

    /// Discards the spare, if any (a project closed).
    pub fn discard(&self) {
        let spare = self.slot.lock().ok().and_then(|mut slot| slot.take());
        drop(spare);
    }

    /// Starts a spare for `key` unless there is one, warm starts are refused here, or too
    /// little memory is available.
    pub fn replenish(
        &self,
        data: &DataDir,
        runtime: &PythonRuntime,
        key: &SpareKey,
        idle_seconds: u64,
        min_available_mb: u64,
    ) {
        if self.refused.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut slot) = self.slot.lock() else {
            return;
        };
        if let Some(spare) = slot.as_mut() {
            match spare.exited() {
                None if spare.key == *key => return,
                None => {}
                Some(code) => self.note_refusal(code),
            }
            *slot = None;
            if self.refused.load(Ordering::Relaxed) {
                return;
            }
        }
        if available_mb().is_none_or(|mb| mb < min_available_mb) {
            return;
        }
        if let Ok(Some(spare)) = Spare::spawn(data, runtime, key, idle_seconds) {
            *slot = Some(spare);
        }
    }

    /// A spare that ended by itself with the launcher's sandbox failure refused the warm
    /// start: cold from now on, said once.
    fn note_refusal(&self, code: Option<i32>) {
        if code == Some(EXIT_SANDBOX_FAILED) && !self.refused.swap(true, Ordering::Relaxed) {
            eprintln!(
                "hotend: the engine cannot start warm in this data folder (the sandbox could \
                 not close a waiting job's folder: its file system may keep no permissions); \
                 every job starts cold"
            );
        }
    }

    /// Whether warm starts were refused here.
    pub fn is_refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }

    /// The process id of the spare's launcher and its folder, for tests.
    pub fn launcher(&self) -> Option<(u32, PathBuf)> {
        let slot = self.slot.lock().ok()?;
        let spare = slot.as_ref()?;
        Some((spare.child.as_ref()?.id()?, spare.dir.clone()))
    }
}
