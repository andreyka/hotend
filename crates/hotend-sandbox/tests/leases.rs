//! Leases on CPUs: jobs that run at the same time are offered different CPUs, the launcher
//! alone holds the lease, and the kernel frees it when the launcher dies.
//!
//! Every test points the launcher at a runtime folder of its own (`XDG_RUNTIME_DIR` on the
//! launcher's command, never the program's), so the leases of other tests do not count.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{BufRead, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use common::*;
use hotend_sandbox::{Policy, Profile};

/// The CPUs of the tests' own mask.
fn own_cpus() -> usize {
    // SAFETY: a zeroed cpu_set_t is a valid empty set; the kernel fills it.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let result =
        unsafe { libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) };
    assert_eq!(result, 0);
    // SAFETY: reads bits within the set's size.
    (0..libc::CPU_SETSIZE as usize)
        .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
        .count()
}

/// A runtime folder of the test's own: a fresh 0700 folder under TMPDIR.
fn runtime_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn slots(runtime: &Path) -> PathBuf {
    runtime.join("hotend-cpus").join("slots")
}

/// Prints the program's mask, then `extra`'s output, then waits for the file `go` in its
/// job folder.
fn holding(extra: &str) -> String {
    format!(
        r#"
print("mask=" + ",".join(str(c) for c in sorted(os.sched_getaffinity(0))), flush=True)
{extra}
print("ready", flush=True)
while not os.path.exists("go"):
    time.sleep(0.02)
"#
    )
}

/// A job that runs until told to end.
struct Job {
    child: Child,
    job: tempfile::TempDir,
    lines: Vec<String>,
}

impl Job {
    fn start(policy_of: impl FnOnce(&Path) -> Policy, runtime: &Path, extra: &str) -> Self {
        let job = tempfile::tempdir().unwrap();
        let policy = policy_of(job.path());
        let mut command = python_command(&policy, &holding(extra));
        command
            .env("XDG_RUNTIME_DIR", runtime)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("cannot start the launcher");
        let mut lines = Vec::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        loop {
            let mut line = String::new();
            if stdout.read_line(&mut line).unwrap() == 0 {
                let status = child.wait().unwrap();
                panic!("the job ended before it was ready ({status}); printed {lines:?}");
            }
            let line = line.trim_end().to_owned();
            let ready = line == "ready";
            lines.push(line);
            if ready {
                break;
            }
        }
        Self { child, job, lines }
    }

    fn mask(&self) -> Vec<usize> {
        let line = self
            .lines
            .iter()
            .find_map(|line| line.strip_prefix("mask="))
            .unwrap_or_else(|| panic!("no mask: {:?}", self.lines));
        line.split(',').map(|cpu| cpu.parse().unwrap()).collect()
    }

    fn end(mut self) {
        std::fs::write(self.job.path().join("go"), "").unwrap();
        let status = self.child.wait().unwrap();
        assert_eq!(status.code(), Some(0), "{:?}", self.lines);
    }
}

impl Drop for Job {
    /// A test that failed before it ended its jobs leaves none running: the launcher is
    /// killed, and its watchdog ends the tree.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn engine(cpus: u64, namespaces: bool) -> impl FnOnce(&Path) -> Policy {
    move |job| {
        let mut policy = policy(Profile::Engine, job, namespaces);
        policy.limits.cpus = cpus;
        policy
    }
}

fn disjoint(masks: &[Vec<usize>]) -> bool {
    let mut seen = std::collections::HashSet::new();
    masks.iter().flatten().all(|cpu| seen.insert(*cpu))
}

/// Claims byte `cpu` (layer 0) of the lease file with a lock of its own; true when it got
/// it. Never waits.
fn claim_first_layer(file: &std::fs::File, cpu: usize) -> bool {
    // SAFETY: a zeroed flock is valid; l_pid must be 0 for an open file description lock.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock.l_start = cpu as libc::off_t;
    lock.l_len = 1;
    // SAFETY: passes a valid flock for a descriptor this test owns.
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &lock) == 0 }
}

/// Every target of `/proc/<pid>/fd` that names the lease file.
fn holds_lease_file(pid: i32, runtime: &Path) -> Vec<PathBuf> {
    let wanted = std::fs::canonicalize(slots(runtime)).unwrap();
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap_or_else(|e| panic!("cannot list the descriptors of {pid}: {e}"))
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|target| *target == wanted)
        .collect()
}

#[test]
fn two_concurrent_jobs_get_disjoint_cpus() {
    let _cpus = cpus_shared();
    if !sandbox_available("two_concurrent_jobs_get_disjoint_cpus") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    let runtime = runtime_folder();
    let modes = namespace_modes();
    for round in 0..20 {
        let namespaces = modes[round % modes.len()];
        let first = Job::start(engine(4, namespaces), runtime.path(), "");
        let second = Job::start(engine(4, namespaces), runtime.path(), "");
        let masks = [first.mask(), second.mask()];
        assert!(masks.iter().all(|mask| mask.len() == 4), "{masks:?}");
        assert!(disjoint(&masks), "round {round}: {masks:?}");
        first.end();
        second.end();
    }
}

#[test]
fn eight_concurrent_jobs_cover_distinct_cpus() {
    let _cpus = cpus_shared();
    if !sandbox_available("eight_concurrent_jobs_cover_distinct_cpus") {
        return;
    }
    if own_cpus() < 32 {
        eprintln!("SKIPPED: fewer than 32 CPUs");
        return;
    }
    let runtime = runtime_folder();
    let jobs: Vec<Job> = (0..8)
        .map(|_| Job::start(engine(4, true), runtime.path(), ""))
        .collect();
    let masks: Vec<Vec<usize>> = jobs.iter().map(Job::mask).collect();
    assert!(masks.iter().all(|mask| mask.len() == 4), "{masks:?}");
    assert!(disjoint(&masks), "{masks:?}");
    for job in jobs {
        job.end();
    }
}

#[test]
fn a_killed_launcher_frees_its_slots() {
    let _cpus = cpus_shared();
    if !sandbox_available("a_killed_launcher_frees_its_slots") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    let runtime = runtime_folder();
    let mut killed = Job::start(engine(4, true), runtime.path(), "");
    let mask = killed.mask();
    let marker = killed.job.path().to_string_lossy().into_owned();
    // SAFETY: signals the launcher this test started and has not yet waited for.
    unsafe { libc::kill(killed.child.id() as i32, libc::SIGKILL) };
    killed.child.wait().unwrap();
    // The moment the launcher is gone, its claims are: this test takes them itself.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(slots(runtime.path()))
        .unwrap();
    for cpu in &mask {
        assert!(
            claim_first_layer(&file, *cpu),
            "CPU {cpu} of {mask:?} is still held"
        );
    }
    drop(file);
    // And the next job gets them again.
    let next = Job::start(engine(4, true), runtime.path(), "");
    assert_eq!(next.mask(), mask);
    next.end();
    assert_no_processes_left(&marker);
}

#[test]
fn the_program_holds_no_lease() {
    let _cpus = cpus_shared();
    if !sandbox_available("the_program_holds_no_lease") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    for namespaces in namespace_modes() {
        let runtime = runtime_folder();
        let listing = r#"
for fd in os.listdir("/proc/self/fd"):
    try:
        print("fd " + fd + " " + os.readlink("/proc/self/fd/" + fd), flush=True)
    except OSError:
        pass
"#;
        let job = Job::start(engine(4, namespaces), runtime.path(), listing);
        assert!(slots(runtime.path()).exists(), "no lease was taken");
        let lease = std::fs::canonicalize(slots(runtime.path())).unwrap();
        let fds: Vec<&String> = job.lines.iter().filter(|l| l.starts_with("fd ")).collect();
        assert!(!fds.is_empty(), "{:?}", job.lines);
        assert!(
            !fds.iter()
                .any(|line| line.contains(lease.to_str().unwrap())),
            "{fds:?}"
        );
        job.end();
    }
}

#[test]
fn the_namespace_init_and_the_watchdog_hold_no_copy_of_the_lease() {
    let _cpus = cpus_shared();
    if !sandbox_available("the_namespace_init_and_the_watchdog_hold_no_copy") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    if !report().namespaces {
        eprintln!("NOTE: no namespace layer: the job's first process is the program itself");
    }
    let runtime = runtime_folder();
    let job = Job::start(engine(4, report().namespaces), runtime.path(), "");
    let launcher = job.child.id() as i32;
    // The launcher holds it: what this test looks for can be seen.
    assert_eq!(holds_lease_file(launcher, runtime.path()).len(), 1);
    let children: Vec<i32> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit(')')
                    .next()
                    .and_then(|rest| rest.split_whitespace().nth(1))
                    == Some(&launcher.to_string())
            })
        })
        .collect();
    // The watchdog and the job's first process (the namespace init, or the program).
    assert_eq!(children.len(), 2, "{children:?}");
    for child in children {
        assert!(
            holds_lease_file(child, runtime.path()).is_empty(),
            "process {child} ({}) holds the lease file",
            std::fs::read_to_string(format!("/proc/{child}/comm")).unwrap_or_default()
        );
    }
    job.end();
}

#[test]
fn the_lease_folder_is_out_of_the_sandboxs_reach() {
    let _cpus = cpus_shared();
    if !sandbox_available("the_lease_folder_is_out_of_the_sandboxs_reach") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    for namespaces in namespace_modes() {
        let runtime = runtime_folder();
        let holder = Job::start(engine(4, namespaces), runtime.path(), "");
        let file = slots(runtime.path());
        let attempts = format!(
            r#"attempt("read", lambda: open({file:?}).close())
attempt("write", lambda: open({file:?}, "r+").close())
attempt("list", lambda: os.listdir({folder:?}))"#,
            folder = runtime.path().join("hotend-cpus")
        );
        let job = Job::start(engine(4, namespaces), runtime.path(), &attempts);
        for name in ["read", "write", "list"] {
            let line = job
                .lines
                .iter()
                .find(|line| line.starts_with(&format!("{name}=")))
                .unwrap();
            assert!(line.starts_with(&format!("{name}=DENIED")), "{line}");
        }
        job.end();
        holder.end();
    }
}

#[test]
fn a_policy_that_reaches_the_lease_folder_takes_no_lease() {
    let _cpus = cpus_shared();
    if !sandbox_available("a_policy_that_reaches_the_lease_folder") {
        return;
    }
    if own_cpus() < 8 {
        eprintln!("SKIPPED: fewer than eight CPUs");
        return;
    }
    // A job holds the best CPUs; one whose policy lets it read the runtime folder takes no
    // lease, so it starts on the same CPUs as a job without leases would.
    let runtime = runtime_folder();
    let holder = Job::start(engine(4, true), runtime.path(), "");
    let reaching = runtime.path().to_path_buf();
    let job = Job::start(
        move |job| {
            let mut policy = engine(4, true)(job);
            policy.read_only.push(reaching);
            policy
        },
        runtime.path(),
        "",
    );
    assert_eq!(job.mask(), holder.mask());
    job.end();
    // Nothing is made in a runtime folder a policy reaches.
    let fresh = runtime_folder();
    let reaching = fresh.path().to_path_buf();
    let job = Job::start(
        move |job| {
            let mut policy = engine(4, true)(job);
            policy.read_only.push(reaching);
            policy
        },
        fresh.path(),
        "",
    );
    assert!(!fresh.path().join("hotend-cpus").exists());
    job.end();
    holder.end();
}

#[test]
fn the_probe_says_leases_are_on_with_a_usable_runtime_folder() {
    let runtime = runtime_folder();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_hotend-sandbox"))
        .arg("probe")
        .env("XDG_RUNTIME_DIR", runtime.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: hotend_sandbox::ProbeReport = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report.cpu_leases,
        hotend_sandbox::CpuLeases {
            on: true,
            reason: None
        }
    );
    assert!(
        !report
            .limitations
            .iter()
            .any(|line| line.contains("CPU leases")),
        "{:?}",
        report.limitations
    );
    // The probe made nothing.
    assert!(!runtime.path().join("hotend-cpus").exists());
}
