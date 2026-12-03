//! Turns a [`Policy`] and a program into a ready-to-spawn command that runs the launcher.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::backend::unsupported_platform;
use crate::error::SandboxError;
use crate::policy::{Policy, prepare_job_dirs};
use crate::probe::ProbeReport;

/// Overrides where the launcher binary is looked up. Honoured in debug builds only: a
/// release build runs nothing but the launcher that was installed beside it.
pub const LAUNCHER_ENV: &str = "HOTEND_SANDBOX_BIN";

/// `HOTEND_UNSAFE_NO_SANDBOX=1` runs children unconfined. Honoured in debug builds only.
pub const UNSAFE_ENV: &str = "HOTEND_UNSAFE_NO_SANDBOX";

/// `HOTEND_SANDBOX_MACOS_UNTESTED=1` lets the launcher use the macOS backend, which is
/// not tested. The launcher reads it; see [`launcher_switches`].
pub const MACOS_OPT_IN_ENV: &str = "HOTEND_SANDBOX_MACOS_UNTESTED";

/// The process creation flag `CREATE_NO_WINDOW`: a console program started by a windowed
/// application on Windows gets no console window of its own.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The variables of this process that the launcher on `os` reads for itself, besides
/// what the policy allowlists. They stop at the launcher: it builds the sandboxed
/// program's environment from the policy alone.
fn launcher_switches(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &[MACOS_OPT_IN_ENV],
        // The user's runtime folder, where the launcher holds its job's CPU lease.
        "linux" => &[RUNTIME_DIR_ENV],
        _ => &[],
    }
}

/// The user's runtime folder (the XDG base directory specification): on Linux the launcher
/// keeps its CPU leases there.
const RUNTIME_DIR_ENV: &str = "XDG_RUNTIME_DIR";

/// A command that starts the launcher at `launcher` with nothing in its environment but
/// its own switches for `os`, and without a console window of its own on Windows.
fn launcher_command(
    launcher: PathBuf,
    os: &str,
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Command {
    let mut command = Command::new(launcher);
    command.env_clear();
    for name in launcher_switches(os) {
        if let Some(value) = lookup(name) {
            command.env(name, value);
        }
    }
    no_console_window(&mut command);
    command
}

/// On Windows, keeps `command` from opening a console window ([`CREATE_NO_WINDOW`]).
/// Nothing elsewhere.
pub fn no_console_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

/// Builds the command that runs `program` with `args` inside the sandbox described by `policy`.
///
/// The returned command starts the `hotend-sandbox` launcher. Its environment is already
/// reduced to the allowlisted variables, so secrets held by the caller do not even reach the
/// launcher; to pass a fixed value, allowlist the name and call `.env(name, value)` on the
/// result. Standard streams are left for the caller to configure. For async use, convert with
/// `tokio::process::Command::from(command)`.
///
/// The launcher exits with the program's exit code, 128+N if a signal killed it, 124 at the
/// wall-clock limit and 125 if the sandbox could not be applied (see [`crate::error`]).
///
/// Errors here mean no command can be built: an invalid policy, a platform without a backend
/// or a missing launcher. Whether the kernel can enforce the policy is decided by the launcher
/// at start; use [`probe`] to find out beforehand.
pub fn command<P, I, A>(policy: &Policy, program: P, args: I) -> Result<Command, SandboxError>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    let requested = unsafe_requested();
    command_inner(policy, program, args, requested, &mut std::io::stderr())
}

/// How a launch that asked to start warm ([`warm_command`]) starts.
#[cfg(unix)]
pub enum WarmLaunch {
    /// The launcher starts the program and lets it wait, confined, for [`StartSignal::go`].
    /// Drop `command` once it is spawned: it holds the launcher's end of the start channel.
    Warm {
        command: Command,
        start: StartSignal,
    },
    /// A warm start was refused; this command starts the program cold, at once.
    Cold { command: Command, reason: String },
}

/// The parent's end of a warm launch's start channel ([`crate::warm`]). Dropping it before
/// the go withdraws the spare: the launcher kills it.
#[cfg(unix)]
#[derive(Debug)]
pub struct StartSignal {
    stream: std::os::unix::net::UnixStream,
}

#[cfg(unix)]
impl StartSignal {
    /// Sends the go and waits up to `timeout` for the launcher to answer that the job folder
    /// is open and the wall clock runs. A second go is refused by the launcher.
    ///
    /// An error does not mean the job did not start: after a timeout, or an answer that is
    /// not the expected one, the launcher may still have taken the go and opened the folder.
    /// So the caller must treat the spare as unusable and kill the launcher. Dropping the
    /// signal after a go that succeeded changes nothing; dropping it before withdraws the
    /// spare.
    pub fn go(&mut self, timeout: std::time::Duration) -> Result<(), SandboxError> {
        self.send(crate::warm::GO, timeout)
    }

    /// Sends one byte and reads the launcher's answer.
    #[doc(hidden)]
    pub fn send(&mut self, byte: u8, timeout: std::time::Duration) -> Result<(), SandboxError> {
        use std::io::Read;
        let failed = |message: String| SandboxError::Setup {
            step: "start signal".into(),
            message,
        };
        let stream = &mut self.stream;
        stream
            .set_write_timeout(Some(timeout))
            .and_then(|()| stream.set_read_timeout(Some(timeout)))
            .and_then(|()| stream.write_all(&[byte]))
            .map_err(|e| failed(format!("the launcher cannot be told: {e}")))?;
        let mut answer = [0u8; 1];
        match stream.read(&mut answer) {
            Ok(1) if answer[0] == crate::warm::STARTED => Ok(()),
            Ok(1) => Err(failed("the launcher refused the start signal".into())),
            Ok(_) => Err(failed("the launcher is gone".into())),
            Err(e) => Err(failed(format!("no answer from the launcher: {e}"))),
        }
    }
}

/// Why a warm start cannot be asked of the launcher on `os`, if it cannot.
#[cfg(unix)]
fn warm_refusal(os: &str, unconfined: bool) -> Option<String> {
    if unconfined {
        return Some(format!(
            "{UNSAFE_ENV}=1 runs children without the sandbox, which has no warm start"
        ));
    }
    (os != "linux").then(|| {
        format!("a warm start is carried out by the Linux launcher only; on {os} it starts cold")
    })
}

/// The `hotend-sandbox run` arguments of a warm launch: those of the cold launch of the
/// same policy, with the start channel and the idle limit before the `--`.
fn warm_launcher_args(policy: &Policy, start_fd: i32, idle_seconds: u64) -> Vec<OsString> {
    let mut args = policy.launcher_args();
    let separator = args.pop();
    args.extend([
        "--start-fd".into(),
        start_fd.to_string().into(),
        "--idle-seconds".into(),
        idle_seconds.to_string().into(),
    ]);
    args.extend(separator);
    args
}

/// Builds the command that starts `program` warm: the launcher confines it at once, and it
/// waits for the parent's go ([`StartSignal::go`]) for at most `idle_seconds` (1 to
/// [`crate::warm::MAX_IDLE_SECONDS`]) before it is killed. Its wall-clock limit counts from
/// the go; every other limit counts from the start. See [`crate::warm`].
///
/// Where the launcher cannot start warm (every system but Linux, or an unconfined debug
/// run) the result is [`WarmLaunch::Cold`], a command that starts the program at once.
#[cfg(unix)]
pub fn warm_command<P, I, A>(
    policy: &Policy,
    program: P,
    args: I,
    idle_seconds: u64,
) -> Result<WarmLaunch, SandboxError>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    warm_command_on(std::env::consts::OS, policy, program, args, idle_seconds)
}

/// [`warm_command`] as it decides on the system `os`.
#[cfg(unix)]
fn warm_command_on<P, I, A>(
    os: &str,
    policy: &Policy,
    program: P,
    args: I,
    idle_seconds: u64,
) -> Result<WarmLaunch, SandboxError>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    if idle_seconds == 0 || idle_seconds > crate::warm::MAX_IDLE_SECONDS {
        return Err(SandboxError::InvalidPolicy(format!(
            "the idle limit must be between 1 and {} seconds, got {idle_seconds}",
            crate::warm::MAX_IDLE_SECONDS
        )));
    }
    let requested = unsafe_requested();
    let unconfined = requested && cfg!(debug_assertions);
    if let Some(reason) = warm_refusal(os, unconfined) {
        let command = command_inner(policy, program, args, requested, &mut std::io::stderr())?;
        return Ok(WarmLaunch::Cold { command, reason });
    }
    let (parent, launcher) =
        std::os::unix::net::UnixStream::pair().map_err(|e| SandboxError::Setup {
            step: "create the start channel".into(),
            message: e.to_string(),
        })?;
    let launcher = above_stdio(OwnedFd::from(launcher)).map_err(|e| SandboxError::Setup {
        step: "move the start channel above the standard streams".into(),
        message: e.to_string(),
    })?;
    let fd = launcher.as_raw_fd();
    let mut command = launch_command(
        policy,
        program,
        args,
        requested,
        Some((fd, idle_seconds)),
        &mut std::io::stderr(),
    )?;
    // SAFETY: runs in the forked child before `execve` and makes one async-signal-safe
    // call: it clears close-on-exec on the launcher's end, which the child inherited, so
    // that the launcher receives it as `--start-fd`. Nothing is allocated.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(launcher.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(WarmLaunch::Warm {
        command,
        start: StartSignal { stream: parent },
    })
}

/// `fd`, or, when it is one of the standard streams (a parent started without them gets
/// its new descriptors from 0 up), a close-on-exec duplicate from 3 up. The spawn's
/// standard-stream setup would otherwise overwrite it before the launcher could take it.
#[cfg(unix)]
fn above_stdio(fd: std::os::fd::OwnedFd) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    if fd.as_raw_fd() > 2 {
        return Ok(fd);
    }
    // SAFETY: duplicates a descriptor this process owns; the result is checked. The
    // original is closed when `fd` drops.
    let moved = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
    if moved < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `moved` was just created and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(moved) })
}

fn unsafe_requested() -> bool {
    std::env::var_os(UNSAFE_ENV).is_some_and(|v| v == "1")
}

/// How [`command`] starts a child in this process right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confinement {
    /// Through the launcher at this path.
    Sandboxed {
        launcher: PathBuf,
        /// The path came from `HOTEND_SANDBOX_BIN` (debug builds only), not from the
        /// folder of the running program.
        launcher_overridden: bool,
    },
    /// `HOTEND_UNSAFE_NO_SANDBOX=1` in a debug build: children run unconfined.
    Unconfined,
}

/// Whether `path` is on a filesystem without stable inodes: 9p, which WSL2 uses for
/// Windows drives (`/mnt/c`, ...). The sandbox's file rules hold there only because the
/// launcher keeps the granted folders open for as long as the job runs; callers use this
/// to tell the user that such a place is slower and less well tested than the Linux
/// filesystem. Always false where the sandbox is not the Linux one.
pub fn on_9p(path: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::linux::on_9p(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// Reports how [`command`] would start a child, so that callers can record it with every
/// job: a job that ran without the sandbox, or under a substituted launcher, must be
/// visible in more places than stderr.
pub fn confinement() -> Result<Confinement, SandboxError> {
    if unsafe_requested() && cfg!(debug_assertions) {
        return Ok(Confinement::Unconfined);
    }
    if let Some(error) = unsupported_platform() {
        return Err(error);
    }
    let overridden = launcher_override(cfg!(debug_assertions), &mut std::io::stderr());
    let launcher_overridden = overridden.is_some();
    let exe = std::env::current_exe().ok();
    Ok(Confinement::Sandboxed {
        launcher: resolve_launcher(overridden, exe.as_deref())?,
        launcher_overridden,
    })
}

fn command_inner<P, I, A>(
    policy: &Policy,
    program: P,
    args: I,
    unsafe_requested: bool,
    warnings: &mut dyn Write,
) -> Result<Command, SandboxError>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    launch_command(policy, program, args, unsafe_requested, None, warnings)
}

/// [`command_inner`] for a cold launch (`warm` is `None`) or a warm one: the launcher's
/// end of the start channel and the idle limit.
fn launch_command<P, I, A>(
    policy: &Policy,
    program: P,
    args: I,
    unsafe_requested: bool,
    warm: Option<(i32, u64)>,
    warnings: &mut dyn Write,
) -> Result<Command, SandboxError>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    policy.validate()?;
    let program = program.as_ref();

    if unsafe_requested && cfg!(debug_assertions) {
        // Warnings are best effort: a closed stderr must not turn into a different behaviour.
        let _ = writeln!(
            warnings,
            "hotend-sandbox: WARNING: {UNSAFE_ENV}=1 is set. Running `{}` WITHOUT A SANDBOX: \
             it has full network and file access as your user. Debug builds only; \
             never use this with code you did not write.",
            program.to_string_lossy()
        );
        prepare_job_dirs(&policy.job_dir)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(&policy.job_dir)
            .env_clear()
            .envs(policy.child_env(&policy.job_dir, |name| std::env::var_os(name)));
        no_console_window(&mut command);
        return Ok(command);
    }
    if unsafe_requested {
        let _ = writeln!(
            warnings,
            "hotend-sandbox: {UNSAFE_ENV} is ignored in release builds; the sandbox stays on."
        );
    }

    if let Some(error) = unsupported_platform() {
        return Err(error);
    }
    let mut command = launcher_command(launcher_path()?, std::env::consts::OS, |name| {
        std::env::var_os(name)
    });
    let launcher_args = match warm {
        None => policy.launcher_args(),
        Some((fd, idle_seconds)) => warm_launcher_args(policy, fd, idle_seconds),
    };
    command.args(launcher_args).arg(program).args(args);
    for name in &policy.env_allowlist {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    Ok(command)
}

/// Asks the launcher which sandbox mechanisms this machine offers.
///
/// The probe runs in the launcher process because it has to fork, which a multi-threaded
/// application must not do itself.
pub fn probe() -> Result<ProbeReport, SandboxError> {
    let output = launcher_command(launcher_path()?, std::env::consts::OS, |name| {
        std::env::var_os(name)
    })
    .arg("probe")
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .output()
    .map_err(|e| SandboxError::Probe(format!("cannot run the launcher: {e}")))?;
    if !output.status.success() {
        return Err(SandboxError::Probe(format!(
            "the launcher exited with {}",
            output.status
        )));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| SandboxError::Probe(format!("unreadable probe report: {e}")))
}

/// The value of `HOTEND_SANDBOX_BIN` when this build honours it. A release build ignores
/// the variable and says so: whatever it names would run in place of the sandbox.
fn launcher_override(debug_build: bool, warnings: &mut dyn Write) -> Option<PathBuf> {
    let path = std::env::var_os(LAUNCHER_ENV).filter(|value| !value.is_empty())?;
    if debug_build {
        return Some(PathBuf::from(path));
    }
    let _ = writeln!(
        warnings,
        "hotend-sandbox: {LAUNCHER_ENV} is ignored in release builds; the launcher beside \
         the running program is used."
    );
    None
}

/// The launcher: `hotend-sandbox` next to the current executable (or one folder up when
/// running from cargo's `deps` folder, as tests do). In debug builds `HOTEND_SANDBOX_BIN`
/// names another one.
fn launcher_path() -> Result<PathBuf, SandboxError> {
    let overridden = launcher_override(cfg!(debug_assertions), &mut std::io::stderr());
    let exe = std::env::current_exe().ok();
    resolve_launcher(overridden, exe.as_deref())
}

fn resolve_launcher(
    overridden: Option<PathBuf>,
    current_exe: Option<&std::path::Path>,
) -> Result<PathBuf, SandboxError> {
    if let Some(path) = overridden {
        return if path.is_file() {
            Ok(path)
        } else {
            Err(SandboxError::LauncherNotFound { path })
        };
    }
    let name = format!("hotend-sandbox{}", std::env::consts::EXE_SUFFIX);
    let exe = current_exe.ok_or_else(|| SandboxError::LauncherNotFound {
        path: PathBuf::from(&name),
    })?;
    let dir = exe.parent().unwrap_or(std::path::Path::new("."));
    let beside = dir.join(&name);
    if beside.is_file() {
        return Ok(beside);
    }
    if dir.file_name().is_some_and(|n| n == "deps")
        && let Some(above) = dir.parent().map(|d| d.join(&name))
        && above.is_file()
    {
        return Ok(above);
    }
    Err(SandboxError::LauncherNotFound { path: beside })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::policy::Profile;

    /// The macOS backend runs only when the person opted in, and the launcher is the one
    /// that reads the opt-in: it must reach the launcher, and only there.
    #[test]
    fn the_macos_opt_in_reaches_the_launcher_and_nothing_else_does() {
        let environment = |name: &str| match name {
            MACOS_OPT_IN_ENV => Some(std::ffi::OsString::from("1")),
            RUNTIME_DIR_ENV => Some(std::ffi::OsString::from("/run/user/1000")),
            "ANTHROPIC_API_KEY" | "HOME" | "PATH" => Some(std::ffi::OsString::from("secret")),
            _ => None,
        };
        let envs = |command: &Command| -> Vec<(String, Option<String>)> {
            command
                .get_envs()
                .map(|(name, value)| {
                    (
                        name.to_string_lossy().into_owned(),
                        value.map(|v| v.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };
        let mac = launcher_command(PathBuf::from("/x/hotend-sandbox"), "macos", environment);
        assert_eq!(
            envs(&mac),
            [(MACOS_OPT_IN_ENV.to_owned(), Some("1".to_owned()))]
        );
        // Not set: not invented.
        let unset = launcher_command(PathBuf::from("/x/hotend-sandbox"), "macos", |_| None);
        assert!(envs(&unset).is_empty());
        // On Linux the runtime folder, for the CPU leases, and nothing else.
        let linux = launcher_command(PathBuf::from("/x/hotend-sandbox"), "linux", environment);
        assert_eq!(
            envs(&linux),
            [(
                RUNTIME_DIR_ENV.to_owned(),
                Some("/run/user/1000".to_owned())
            )]
        );
        // On the systems whose launcher has no such switch, nothing is passed at all.
        let other = launcher_command(PathBuf::from("/x/hotend-sandbox"), "windows", environment);
        assert!(envs(&other).is_empty());
        // The sandboxed program's environment comes from the policy alone.
        let job = tempfile::tempdir().unwrap();
        let policy = Policy::new(Profile::Engine, job.path());
        let child = policy.child_env(job.path(), environment);
        assert!(
            !child.iter().any(|(name, _)| name == MACOS_OPT_IN_ENV),
            "{child:?}"
        );
    }

    #[test]
    fn unsafe_override_is_loud_and_only_works_in_debug_builds() {
        let job = tempfile::tempdir().unwrap();
        let policy = Policy::new(Profile::Engine, job.path());
        let mut warnings = Vec::new();
        let result = command_inner(&policy, "/bin/true", ["x"], true, &mut warnings);
        let text = String::from_utf8(warnings).unwrap();
        assert!(text.contains(UNSAFE_ENV), "no warning printed: {text:?}");
        if cfg!(debug_assertions) {
            let command = result.unwrap();
            assert!(text.contains("WITHOUT A SANDBOX"));
            assert_eq!(command.get_program(), OsStr::new("/bin/true"));
            let names: Vec<_> = command.get_envs().map(|(k, _)| k.to_owned()).collect();
            assert!(names.iter().any(|n| n == "HOME"));
        } else {
            assert!(text.contains("ignored"));
            if let Ok(command) = result {
                assert_ne!(command.get_program(), OsStr::new("/bin/true"));
            }
        }
    }

    /// Serialises the tests that change this process's environment.
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_launcher_override_is_ignored_by_release_builds_and_says_so() {
        let _guard = ENV.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let stand_in = dir.path().join("not-a-sandbox");
        std::fs::write(&stand_in, "#!/bin/sh\nexec \"$@\"\n").unwrap();
        let saved = std::env::var_os(LAUNCHER_ENV);
        // SAFETY: the tests that read or write this variable hold `ENV`.
        unsafe { std::env::set_var(LAUNCHER_ENV, &stand_in) };

        let mut warnings = Vec::new();
        assert_eq!(launcher_override(false, &mut warnings), None);
        let text = String::from_utf8(warnings).unwrap();
        assert!(
            text.contains(LAUNCHER_ENV) && text.contains("ignored"),
            "{text:?}"
        );
        // What a release build then runs is the launcher beside the program, never the
        // file the variable names.
        let exe = dir.path().join("hotend");
        let beside = dir
            .path()
            .join(format!("hotend-sandbox{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&beside, "").unwrap();
        let ignored = launcher_override(false, &mut Vec::new());
        assert_eq!(resolve_launcher(ignored, Some(&exe)).unwrap(), beside);

        // A debug build honours it, silently, and reports it through `confinement`.
        let mut warnings = Vec::new();
        assert_eq!(
            launcher_override(true, &mut warnings),
            Some(stand_in.clone())
        );
        assert!(warnings.is_empty());
        assert_eq!(
            resolve_launcher(Some(stand_in.clone()), Some(&exe)).unwrap(),
            stand_in
        );
        let missing = resolve_launcher(Some(dir.path().join("gone")), Some(&exe));
        assert!(matches!(
            missing,
            Err(SandboxError::LauncherNotFound { .. })
        ));

        // SAFETY: as above.
        unsafe {
            match saved {
                Some(value) => std::env::set_var(LAUNCHER_ENV, value),
                None => std::env::remove_var(LAUNCHER_ENV),
            }
        }
    }

    #[test]
    fn invalid_policy_is_rejected_before_anything_is_looked_up() {
        let policy = Policy::new(Profile::Engine, "/definitely/not/here");
        let mut sink = Vec::new();
        let error = command_inner(&policy, "/bin/true", [""; 0], false, &mut sink).unwrap_err();
        assert!(matches!(error, SandboxError::InvalidPolicy(_)));
        assert_eq!(error.exit_code(), 125);
    }

    /// A warm launch differs from the cold launch of the same policy by its start channel
    /// and idle limit alone: every field of the policy, every limit among them, reaches the
    /// launcher as it does cold. The destructuring names every field, so a new one cannot
    /// be left out of this comparison.
    #[test]
    fn a_warm_launch_carries_the_cold_policy_field_by_field() {
        use crate::policy::Limits;
        use crate::warm::WarmOptions;
        let job = tempfile::tempdir().unwrap();
        let mut policy = Policy::new(Profile::Slicer, job.path())
            .read_only(job.path())
            .allow_env("LC_ALL");
        policy.namespaces = false;
        policy.limits = Limits {
            wall_seconds: 11,
            cpu_seconds: 12,
            memory_mb: 13,
            max_processes: 14,
            max_file_mb: 15,
            max_disk_mb: 16,
            max_open_files: 17,
            cpus: 18,
        };
        let cold = policy.launcher_args();
        let warm = warm_launcher_args(&policy, 9, 30);
        // The same arguments, with two options before the `--`.
        let added: Vec<OsString> = ["--start-fd", "9", "--idle-seconds", "30"]
            .map(OsString::from)
            .to_vec();
        assert_eq!(warm[..cold.len() - 1], cold[..cold.len() - 1]);
        assert_eq!(warm[cold.len() - 1..warm.len() - 1], added[..]);
        assert_eq!(warm.last(), cold.last());

        let parse = |args: Vec<OsString>| {
            let mut args = args;
            args.push("program".into());
            crate::cli::parse(args.into_iter().skip(1)).unwrap()
        };
        let (cold, warm) = (parse(cold), parse(warm));
        assert_eq!(
            (cold.warm, warm.warm),
            (
                None,
                Some(WarmOptions {
                    start_fd: 9,
                    idle_seconds: 30
                })
            )
        );
        for parsed in [&cold, &warm] {
            let Policy {
                profile,
                job_dir,
                read_only,
                limits,
                env_allowlist,
                namespaces,
            } = &parsed.policy;
            assert_eq!(*profile, policy.profile);
            assert_eq!(*job_dir, policy.job_dir);
            assert_eq!(*read_only, policy.read_only);
            assert_eq!(*env_allowlist, policy.env_allowlist);
            assert_eq!(*namespaces, policy.namespaces);
            let Limits {
                wall_seconds,
                cpu_seconds,
                memory_mb,
                max_processes,
                max_file_mb,
                max_disk_mb,
                max_open_files,
                cpus,
            } = *limits;
            assert_eq!(cpus, policy.limits.cpus);
            assert_eq!(wall_seconds, policy.limits.wall_seconds);
            assert_eq!(cpu_seconds, policy.limits.cpu_seconds);
            assert_eq!(memory_mb, policy.limits.memory_mb);
            assert_eq!(max_processes, policy.limits.max_processes);
            assert_eq!(max_file_mb, policy.limits.max_file_mb);
            assert_eq!(max_disk_mb, policy.limits.max_disk_mb);
            assert_eq!(max_open_files, policy.limits.max_open_files);
            assert_eq!(parsed.program, OsString::from("program"));
        }
    }

    /// The macOS launcher is never asked for a warm start: the request is refused before
    /// any launcher is involved, and the program starts cold.
    #[cfg(unix)]
    #[test]
    fn a_warm_request_on_macos_starts_cold() {
        let refusal = warm_refusal("macos", false).unwrap();
        assert!(refusal.contains("Linux launcher only"), "{refusal}");
        assert!(refusal.contains("starts cold"), "{refusal}");
        assert_eq!(warm_refusal("linux", false), None);
        assert!(warm_refusal("linux", true).is_some());
        // The request itself, decided as on macOS: a cold command, the plain one, with no
        // start channel and nothing to hand a launcher.
        let job = tempfile::tempdir().unwrap();
        let policy = Policy::new(Profile::Engine, job.path());
        let launch = warm_command_on("macos", &policy, "/bin/true", ["x"], 30).unwrap();
        let WarmLaunch::Cold { command, reason } = launch else {
            panic!("a warm request on macOS must start cold");
        };
        assert_eq!(reason, refusal);
        let cold = command_inner(&policy, "/bin/true", ["x"], false, &mut Vec::new()).unwrap();
        let args = |command: &Command| command.get_args().map(OsStr::to_owned).collect::<Vec<_>>();
        assert_eq!(args(&command), args(&cold));
        assert!(
            !args(&command)
                .iter()
                .any(|arg| arg == "--start-fd" || arg == "--idle-seconds")
        );
        // Decided as on Linux, the same request is a warm one.
        let launch = warm_command_on("linux", &policy, "/bin/true", ["x"], 30).unwrap();
        let WarmLaunch::Warm { command, .. } = launch else {
            panic!("a warm request on Linux must start warm");
        };
        assert!(args(&command).iter().any(|arg| arg == "--start-fd"));
    }

    /// A start channel that landed on a standard stream is moved above them, close-on-exec,
    /// and the standard-stream number is given back; one above them is left as it is.
    #[cfg(unix)]
    #[test]
    fn a_start_channel_on_a_standard_stream_is_moved_above_them() {
        let _forks = crate::warm::tests::forks();
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let (_parent, high) = std::os::unix::net::UnixStream::pair().unwrap();
        let number = high.as_raw_fd();
        assert!(number > 2);
        assert_eq!(
            above_stdio(OwnedFd::from(high)).unwrap().as_raw_fd(),
            number
        );

        // A process without standard input, as a parent started without its streams: the
        // pair's first end is descriptor 0. Done in a forked child so the test's own
        // streams stay; the child makes system calls only and reports through its exit code.
        // SAFETY: the child calls async-signal-safe functions and `above_stdio`, which only
        // calls fcntl and close, then exits without unwinding; the parent waits for it.
        unsafe {
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                libc::close(0);
                let mut pair = [-1; 2];
                if libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) != 0 {
                    libc::_exit(10);
                }
                if pair[0] != 0 {
                    libc::_exit(11);
                }
                let code = match above_stdio(OwnedFd::from_raw_fd(pair[0])) {
                    Ok(moved) => {
                        let flags = libc::fcntl(moved.as_raw_fd(), libc::F_GETFD);
                        if moved.as_raw_fd() <= 2 {
                            12
                        } else if flags & libc::FD_CLOEXEC == 0 {
                            13
                        } else if libc::fcntl(0, libc::F_GETFD) != -1 {
                            14
                        } else {
                            0
                        }
                    }
                    Err(_) => 15,
                };
                libc::_exit(code);
            }
            let mut status = 0;
            libc::waitpid(pid, &mut status, 0);
            assert!(libc::WIFEXITED(status), "status {status}");
            assert_eq!(libc::WEXITSTATUS(status), 0);
        }
    }
}
