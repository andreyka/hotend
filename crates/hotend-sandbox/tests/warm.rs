//! Warm starts (`hotend_sandbox::warm`): a program started before its job, confined from
//! its first instruction, that waits for its parent's start signal. Each test names the
//! condition of the module documentation it checks.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::*;
use hotend_sandbox::error::{EXIT_LIMIT, EXIT_WALL_CLOCK};
use hotend_sandbox::{Policy, Profile, StartSignal, WarmLaunch};

/// Waits until the job folder can be listed, which it can from the go on.
const WAIT_FOR_THE_GO: &str = r#"
def opened():
    try:
        os.listdir(".")
        return True
    except PermissionError:
        return False
print("waiting", flush=True)
while not opened():
    time.sleep(0.01)
print("started", flush=True)
"#;

const ANSWER: Duration = Duration::from_secs(10);

/// A spare: the launcher, its start channel and what the program prints.
struct Spare {
    child: Child,
    start: StartSignal,
    lines: Receiver<String>,
    stderr: std::thread::JoinHandle<String>,
    spawned: Instant,
    seen: Vec<String>,
}

impl Spare {
    fn start(policy: &Policy, script: &str, idle_seconds: u64) -> Self {
        Self::start_in(policy, script, idle_seconds, None)
    }

    /// [`Spare::start`], with the launcher's `XDG_RUNTIME_DIR` set to `runtime`.
    fn start_in(policy: &Policy, script: &str, idle_seconds: u64, runtime: Option<&Path>) -> Self {
        let code = format!("{PRELUDE}\n{script}");
        let launch = hotend_sandbox::warm_command(
            policy,
            python(),
            ["-I", "-c", code.as_str()],
            idle_seconds,
        )
        .unwrap();
        let WarmLaunch::Warm { mut command, start } = launch else {
            panic!("Linux starts warm");
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(runtime) = runtime {
            command.env("XDG_RUNTIME_DIR", runtime);
        }
        let spawned = Instant::now();
        let mut child = command.spawn().unwrap();
        // The command holds the launcher's end of the start channel.
        drop(command);
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut stderr = child.stderr.take().unwrap();
        let stderr = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        Self {
            child,
            start,
            lines,
            stderr,
            spawned,
            seen: Vec::new(),
        }
    }

    /// Reads lines up to and including the first equal to `wanted`.
    fn until(&mut self, wanted: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    let done = line == wanted;
                    self.seen.push(line);
                    if done {
                        return;
                    }
                }
                Err(_) => panic!("no line `{wanted}`; seen {:?}", self.seen),
            }
        }
    }

    fn line_with(&self, prefix: &str) -> Option<&str> {
        self.seen
            .iter()
            .find(|line| line.starts_with(prefix))
            .map(String::as_str)
    }

    /// Asks the launcher to end (SIGTERM): it kills the tree and gives the job folder its
    /// mode back. Returns its exit code.
    fn stop(self) -> Option<i32> {
        // SAFETY: signals the launcher this test started and has not yet waited for.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.finish().0
    }

    /// Waits for the launcher to end. Returns its exit code, the rest of stdout, stderr.
    fn finish(mut self) -> (Option<i32>, Vec<String>, String) {
        let status = self.child.wait().unwrap();
        self.seen.extend(self.lines.iter());
        (status.code(), self.seen, self.stderr.join().unwrap())
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Condition 4: before the go the program can neither list, read nor add anything in its
/// job folder, and no other process of the user can add to it either; at the go it reads
/// what the parent left there, and the folder has its mode back afterwards.
#[test]
fn nothing_of_the_job_is_readable_before_the_go() {
    if !sandbox_available("nothing_of_the_job_is_readable_before_the_go") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        std::fs::write(job.path().join("request.json"), "secret-parameters").unwrap();
        let original = mode(job.path());
        let policy = policy(Profile::Engine, job.path(), namespaces);
        let script = format!(
            r#"
attempt("list", lambda: os.listdir("."))
attempt("read", lambda: open(os.path.join(os.getcwd(), "request.json")).read())
attempt("read_relative", lambda: open("request.json").read())
attempt("stat_inside", lambda: os.stat("request.json"))
attempt("write", lambda: open("planted", "w").write("x"))
attempt("home", lambda: os.listdir(os.environ["HOME"]))
attempt("tmp", lambda: open(os.path.join(os.environ["TMPDIR"], "x"), "w").write("x"))
{WAIT_FOR_THE_GO}
print("content=" + open("request.json").read(), flush=True)
"#
        );
        let mut spare = Spare::start(&policy, &script, 30);
        spare.until("waiting");
        for name in [
            "list",
            "read",
            "read_relative",
            "stat_inside",
            "write",
            "home",
            "tmp",
        ] {
            let line = spare.line_with(&format!("{name}=")).unwrap();
            assert!(line.starts_with(&format!("{name}=DENIED")), "{line}");
        }
        // Sealed for everyone: the parent cannot add or read anything before the go.
        assert_eq!(mode(job.path()), 0, "namespaces {namespaces}");
        let early = std::fs::write(job.path().join("early.json"), "x").unwrap_err();
        assert_eq!(early.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(std::fs::read(job.path().join("request.json")).is_err());

        spare.start.go(ANSWER).unwrap();
        assert_eq!(mode(job.path()), original);
        spare.until("started");
        let (code, lines, stderr) = spare.finish();
        assert_eq!(code, Some(0), "{lines:?}\n{stderr}");
        assert!(
            lines.iter().any(|line| line == "content=secret-parameters"),
            "{lines:?}"
        );
        assert!(!job.path().join("planted").exists());
        assert_eq!(mode(job.path()), original);
    }
}

/// Condition 1: the wall clock starts at the go. A spare that waited longer than its wall
/// limit still gets its go, and then lives its whole wall limit, not more.
#[test]
fn the_wall_clock_counts_from_the_go() {
    if !sandbox_available("the_wall_clock_counts_from_the_go") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        let mut policy = policy(Profile::Engine, job.path(), namespaces);
        policy.limits.wall_seconds = 2;
        let mut spare = Spare::start(&policy, &format!("{WAIT_FOR_THE_GO}\ntime.sleep(60)"), 30);
        spare.until("waiting");
        std::thread::sleep(Duration::from_secs(3));
        spare
            .start
            .go(ANSWER)
            .expect("the spare must still be there after waiting longer than its wall limit");
        let go = Instant::now();
        spare.until("started");
        let (code, lines, stderr) = spare.finish();
        let lived = go.elapsed();
        assert_eq!(code, Some(EXIT_WALL_CLOCK), "{lines:?}\n{stderr}");
        assert!(stderr.contains("wall-clock limit of 2 s"), "{stderr}");
        assert!(lived >= Duration::from_millis(1900), "{lived:?}");
        assert!(lived < Duration::from_secs(8), "{lived:?}");
    }
}

/// Condition 3: a spare that never gets its go is killed at its idle limit, and the job
/// folder gets its mode back.
#[test]
fn a_spare_without_its_go_is_killed_at_the_idle_limit() {
    if !sandbox_available("a_spare_without_its_go_is_killed_at_the_idle_limit") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        let original = mode(job.path());
        let mut policy = policy(Profile::Engine, job.path(), namespaces);
        policy.limits.wall_seconds = 60;
        // The job path in the script marks every process of the tree.
        let marker = job.path().to_string_lossy().into_owned();
        let script = format!("# {marker}\nprint('waiting', flush=True)\ntime.sleep(30)");
        let mut spare = Spare::start(&policy, &script, 1);
        spare.until("waiting");
        let spawned = spare.spawned;
        let (code, lines, stderr) = spare.finish();
        let lived = spawned.elapsed();
        assert_eq!(code, Some(EXIT_WALL_CLOCK), "{lines:?}\n{stderr}");
        assert!(
            stderr.contains("no start signal within the idle limit of 1 s"),
            "{stderr}"
        );
        assert!(lived >= Duration::from_millis(900), "{lived:?}");
        assert!(lived < Duration::from_secs(10), "{lived:?}");
        assert_eq!(mode(job.path()), original);
        assert_no_processes_left(&marker);
    }
}

/// Condition 2: the first go counts, a second is refused, reported and does not move the
/// wall clock.
#[test]
fn the_start_signal_is_accepted_once() {
    if !sandbox_available("the_start_signal_is_accepted_once") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        let mut policy = policy(Profile::Engine, job.path(), namespaces);
        policy.limits.wall_seconds = 3;
        let mut spare = Spare::start(&policy, &format!("{WAIT_FOR_THE_GO}\ntime.sleep(60)"), 30);
        spare.until("waiting");
        spare.start.go(ANSWER).unwrap();
        let go = Instant::now();
        spare.until("started");
        std::thread::sleep(Duration::from_secs(2));
        let second = spare.start.go(ANSWER);
        assert!(second.is_err(), "a second go was accepted");
        let (code, lines, stderr) = spare.finish();
        let lived = go.elapsed();
        assert_eq!(code, Some(EXIT_WALL_CLOCK), "{lines:?}\n{stderr}");
        assert!(
            stderr.contains("a start signal after the first was refused"),
            "{stderr}"
        );
        // Three seconds from the first go, not from the second.
        assert!(lived < Duration::from_millis(4500), "{lived:?}");
    }
}

/// Condition 2: the program holds no handle on the start channel, and cannot reach the
/// launcher's handles through `/proc`.
#[test]
fn the_program_holds_no_handle_on_the_start_channel() {
    if !sandbox_available("the_program_holds_no_handle_on_the_start_channel") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        let policy = policy(Profile::Engine, job.path(), namespaces);
        let script = format!(
            r#"
{WAIT_FOR_THE_GO}
for name in sorted(os.listdir("/proc/self/fd"), key=int):
    try:
        print(f"fd={{name}}:{{os.readlink('/proc/self/fd/' + name)}}", flush=True)
    except OSError:
        pass
parent = os.getppid()
if parent > 0:
    attempt("launcher_fds", lambda: os.listdir(f"/proc/{{parent}}/fd"))
    for number in range(3, 64):
        attempt(f"launcher_fd_{{number}}", lambda: os.open(f"/proc/{{parent}}/fd/{{number}}", os.O_WRONLY))
"#
        );
        let mut spare = Spare::start(&policy, &script, 30);
        spare.until("waiting");
        spare.start.go(ANSWER).unwrap();
        let (code, lines, stderr) = spare.finish();
        assert_eq!(code, Some(0), "{lines:?}\n{stderr}");
        let fds: Vec<&String> = lines
            .iter()
            .filter(|line| line.starts_with("fd="))
            .collect();
        assert!(!fds.is_empty(), "{lines:?}");
        assert!(
            !fds.iter().any(|line| line.contains("socket:")),
            "the program holds a socket: {fds:?}"
        );
        for line in lines.iter().filter(|line| line.starts_with("launcher_fd")) {
            assert!(line.contains("=DENIED"), "{line}");
        }
    }
}

/// Condition 2, the second barrier: the child's sweep of inherited descriptors
/// (`close_range` before `execve`). The test hands the launcher an inheritable pipe of its
/// own, which is not the start channel; the program must not hold it, started cold or warm.
/// (The first barrier, close-on-exec on the start channel where the launcher takes it, is
/// `the_start_channel_is_close_on_exec_where_it_is_taken` in `src/linux/warm.rs`.)
#[test]
fn an_inherited_descriptor_never_reaches_the_program() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    if !sandbox_available("an_inherited_descriptor_never_reaches_the_program") {
        return;
    }
    let listing = r#"
for name in sorted(os.listdir("/proc/self/fd"), key=int):
    try:
        print(f"fd={name}:{os.readlink('/proc/self/fd/' + name)}", flush=True)
    except OSError:
        pass
"#;
    for namespaces in namespace_modes() {
        for warm in [false, true] {
            let job = tempfile::tempdir().unwrap();
            let policy = policy(Profile::Engine, job.path(), namespaces);
            let (read, _write) = std::io::pipe().unwrap();
            let inode = std::fs::File::from(std::os::fd::OwnedFd::from(read.try_clone().unwrap()))
                .metadata()
                .map(|meta| std::os::unix::fs::MetadataExt::ino(&meta))
                .unwrap();
            let inherited = read.as_raw_fd();
            let script = if warm {
                format!("{PRELUDE}\n{WAIT_FOR_THE_GO}\n{listing}")
            } else {
                format!("{PRELUDE}\n{listing}")
            };
            let args = ["-I", "-c", script.as_str()];
            let (mut command, start) = if warm {
                match hotend_sandbox::warm_command(&policy, python(), args, 30).unwrap() {
                    WarmLaunch::Warm { command, start } => (command, Some(start)),
                    WarmLaunch::Cold { .. } => panic!("Linux starts warm"),
                }
            } else {
                (
                    hotend_sandbox::command(&policy, python(), args).unwrap(),
                    None,
                )
            };
            // SAFETY: runs in the forked child before `execve` and makes one
            // async-signal-safe call: the test's pipe becomes inheritable in that child alone.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(inherited, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let child = command.spawn().unwrap();
            drop(command);
            if let Some(mut start) = start {
                start.go(ANSWER).unwrap();
            }
            let output = child.wait_with_output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.code(),
                Some(0),
                "warm {warm}: {stdout}\n{stderr}"
            );
            assert!(stdout.contains("fd=0:"), "warm {warm}: {stdout}");
            assert!(
                !stdout.contains(&format!("pipe:[{inode}]")),
                "warm {warm}, namespaces {namespaces}: the program holds the inherited \
                 descriptor: {stdout}"
            );
            drop(read);
        }
    }
}

/// The parent closing its end before the go withdraws the spare: it is killed and the
/// folder gets its mode back.
#[test]
fn closing_the_start_channel_before_the_go_withdraws_the_spare() {
    if !sandbox_available("closing_the_start_channel_before_the_go_withdraws_the_spare") {
        return;
    }
    for namespaces in namespace_modes() {
        let job = tempfile::tempdir().unwrap();
        let original = mode(job.path());
        let policy = policy(Profile::Engine, job.path(), namespaces);
        let mut spare = Spare::start(&policy, &format!("{WAIT_FOR_THE_GO}\ntime.sleep(60)"), 30);
        spare.until("waiting");
        let Spare {
            child,
            start,
            lines,
            stderr,
            spawned,
            seen,
        } = spare;
        drop(start);
        let mut child = child;
        let status = child.wait().unwrap();
        let stderr = stderr.join().unwrap();
        assert_eq!(status.code(), Some(128 + libc::SIGHUP), "{stderr}");
        assert!(stderr.contains("withdrawn"), "{stderr}");
        assert!(spawned.elapsed() < Duration::from_secs(20));
        assert!(!lines.iter().chain(seen).any(|line| line == "started"));
        assert_eq!(mode(job.path()), original);
    }
}

/// Condition 5: the limits hold from the program's first instruction, before any go.
#[test]
fn limits_hold_before_the_go() {
    if !sandbox_available("limits_hold_before_the_go") {
        return;
    }
    for namespaces in namespace_modes() {
        // Memory and network, in one run.
        let job = tempfile::tempdir().unwrap();
        let mut policy = policy(Profile::Engine, job.path(), namespaces);
        policy.limits.memory_mb = 256;
        let script = r#"
try:
    block = bytearray(1 << 30)
    print("memory=ALLOWED", flush=True)
except MemoryError:
    print("memory=DENIED", flush=True)
attempt("socket", lambda: socket.socket(socket.AF_INET, socket.SOCK_STREAM))
attempt("unix_socket", lambda: socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
print("waiting", flush=True)
time.sleep(30)
"#;
        let mut spare = Spare::start(&policy, script, 30);
        spare.until("waiting");
        for name in ["memory", "socket", "unix_socket"] {
            let line = spare.line_with(&format!("{name}=")).unwrap();
            assert!(line.starts_with(&format!("{name}=DENIED")), "{line}");
        }
        assert_eq!(spare.stop(), Some(128 + libc::SIGTERM));
        assert_eq!(mode(job.path()) & 0o700, 0o700);

        // CPU time: the kernel kills a busy loop that never got its go, and the launcher
        // reports the limit. 5 s leaves the regular walk half a second to see it there.
        let job = tempfile::tempdir().unwrap();
        let mut policy = common::policy(Profile::Engine, job.path(), namespaces);
        policy.limits.cpu_seconds = 5;
        let spare = Spare::start(&policy, "while True:\n    pass\n", 30);
        let spawned = spare.spawned;
        let (code, lines, stderr) = spare.finish();
        assert_eq!(code, Some(EXIT_LIMIT), "{lines:?}\n{stderr}");
        assert!(
            stderr.contains("CPU time limit of 5 s reached by one process"),
            "{stderr}"
        );
        assert!(spawned.elapsed() < Duration::from_secs(20));

        // Processes: the job holds what its process cap promises in this mode, and the
        // supervisor kills a tree that reaches its process limit. The program says its
        // own `RLIMIT_NPROC` and each thread it started.
        let job = tempfile::tempdir().unwrap();
        let mut policy = common::policy(Profile::Engine, job.path(), namespaces);
        policy.limits.max_processes = 8;
        let script = r#"
import resource, threading
print("nproc=%d,%d" % resource.getrlimit(resource.RLIMIT_NPROC), flush=True)
threads = []
try:
    for _ in range(64):
        thread = threading.Thread(target=time.sleep, args=(30,))
        thread.start()
        threads.append(thread)
        print("thread=ALLOWED", flush=True)
    print("threads=ALLOWED", flush=True)
except RuntimeError:
    print("threads=DENIED", flush=True)
time.sleep(30)
"#;
        let spare = Spare::start(&policy, script, 30);
        let spawned = spare.spawned;
        let (code, lines, stderr) = spare.finish();
        // Killed, and reported as the process limit in the launcher's words and code.
        assert_eq!(code, Some(EXIT_LIMIT), "{lines:?}\n{stderr}");
        assert!(
            stderr.contains("process limit of 8 reached")
                && stderr.contains("the process tree was killed"),
            "{stderr}"
        );
        assert!(spawned.elapsed() < Duration::from_secs(20));
        let cap = process_cap(namespaces, None);
        let name = format!("namespaces {namespaces}, {}", cap.enforcement);
        let limits = || {
            let line = lines.iter().find_map(|line| line.strip_prefix("nproc="))?;
            let (soft, hard) = line.split_once(',')?;
            Some((soft.parse().ok()?, hard.parse().ok()?))
        };
        let bound = process_bound(&cap, 8, None, limits, &name);
        if cap.enforcement == "kernel-exact" {
            // The kernel stops the job at its limit: it never gets all its threads.
            assert!(
                !lines.iter().any(|line| line == "threads=ALLOWED"),
                "{name}: {lines:?}"
            );
        } else {
            // The job may pass its limit until the supervisor's count kills it, but never
            // what the kernel allows in this mode: the program and the threads it started,
            // one task more than the threads.
            let started = lines
                .iter()
                .filter(|line| *line == "thread=ALLOWED")
                .count() as u64;
            assert!(
                started < bound,
                "{name}: {started} threads started, the kernel allows {bound} tasks: {lines:?}"
            );
        }
    }
}

/// A spare takes its CPU lease when it is launched and holds it while it waits for its go:
/// a cold job started meanwhile is offered other CPUs.
#[test]
fn a_spare_holds_its_lease_from_launch() {
    if !sandbox_available("a_spare_holds_its_lease_from_launch") {
        return;
    }
    // SAFETY: a zeroed cpu_set_t is a valid empty set; the kernel fills it.
    let mut own: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut own) };
    // SAFETY: reads bits within the set size.
    if (0..libc::CPU_SETSIZE as usize)
        .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &own) })
        .count()
        < 8
    {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let print_mask = "print(\"mask=\" + \",\".join(str(c) for c in sorted(os.sched_getaffinity(0))), flush=True)\n";
    let mask = |line: &str| -> Vec<usize> {
        line.trim_start_matches("mask=")
            .split(',')
            .map(|cpu| cpu.parse().unwrap())
            .collect()
    };
    let job = tempfile::tempdir().unwrap();
    let mut policy = policy(Profile::Engine, job.path(), true);
    policy.limits.cpus = 4;
    let mut spare = Spare::start_in(
        &policy,
        &format!("{print_mask}{WAIT_FOR_THE_GO}"),
        30,
        Some(runtime.path()),
    );
    spare.until("waiting");
    let spare_mask = mask(spare.line_with("mask=").unwrap());
    let cold = tempfile::tempdir().unwrap();
    let mut cold_policy = common::policy(Profile::Engine, cold.path(), true);
    cold_policy.limits.cpus = 4;
    let mut command = python_command(&cold_policy, print_mask);
    command.env("XDG_RUNTIME_DIR", runtime.path());
    let run = run(command);
    assert_eq!(run.code, Some(0), "{run}");
    let cold_mask = mask(
        run.stdout
            .lines()
            .find(|line| line.starts_with("mask="))
            .unwrap(),
    );
    assert_eq!((spare_mask.len(), cold_mask.len()), (4, 4));
    assert!(
        spare_mask.iter().all(|cpu| !cold_mask.contains(cpu)),
        "spare {spare_mask:?}, cold {cold_mask:?}"
    );
    spare.stop();
}
