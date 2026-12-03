//! The launcher's side while the program runs: wall clock, tree-wide limits, the size of
//! the job folder and cleanup.
//!
//! The process tree is addressed through its process group. The child starts a new session
//! and the seccomp filter denies `setsid` and `setpgid`, so no descendant can leave the
//! group, and `kill(-pgid, SIGKILL)` reaches all of them. The kernel does not let a `fork`
//! complete while that signal is pending, so a fork bomb cannot outrun it.
//!
//! The number of tasks is capped by the kernel before the supervisor ever looks
//! (`super::ProcessCap`). What the supervisor adds is the exact count and the verdict: a
//! job that reaches its process limit is killed and reported, instead of being left to
//! run into refused forks. It looks often without costing much: every tick it reads one
//! small file that tells whether anything forked (the task count of the job's cgroup, or
//! else the last process id the kernel handed out), and it walks `/proc` only on its
//! regular schedule or when that file shows a burst of new processes.
//!
//! Where the cap is the job's `RLIMIT_NPROC` on the total of its user
//! (`super::nproc::cap_user_total`), the supervisor also keeps that limit where it
//! belongs: once a second it counts what the user runs outside the job and sets the soft
//! limit of every process of the job to that count plus the job's allowance, so that a
//! long job does not lose the ability to fork because the user opened other programs,
//! and does not keep room that other programs have given back. See [`Recentring`].

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::time::{Duration, Instant};

use super::cgroup::JobCgroup;
use super::warm::{Received, Warm};
use super::watchdog::Watchdog;
use super::{disk, nproc};
use crate::error::{EXIT_LIMIT, EXIT_SANDBOX_FAILED, EXIT_WALL_CLOCK, report};
use crate::policy::Limits;
use crate::unix::{self, cvt};
use crate::warm::{GO, MAX_IDLE_SECONDS, REFUSED, STARTED, idle_limit};

/// Where a warm start stands, inside [`Supervisor::watch_warm`].
struct WarmState {
    /// When the go came. Accepted once.
    go: Option<Instant>,
    /// The parent has not closed its end of the start channel.
    channel_open: bool,
    /// Start signals refused so far.
    refused: u64,
}

/// How often the tree-wide limits are checked when nothing calls for more.
const CHECK_INTERVAL: Duration = Duration::from_millis(100);
/// The interval once the tree has used half of a limit, to shorten the overshoot. Also the
/// shortest time between two walks of `/proc`.
const CLOSE_CHECK_INTERVAL: Duration = Duration::from_millis(10);
/// How often the cheap sign of new processes is read.
const TICK: Duration = Duration::from_millis(10);
/// The same once nothing has forked for [`IDLE_AFTER`]: a job that only computes, or an
/// agent that waits for its model, wakes the launcher twenty times a second.
const IDLE_TICK: Duration = Duration::from_millis(50);
const IDLE_AFTER: Duration = Duration::from_secs(2);
/// Process ids handed out within one tick, anywhere on the machine, below which the
/// supervisor never recounts early. The number is the machine's, not the job's, so it is
/// only a floor: what counts as a burst is measured against the machine's own recent
/// rate ([`ForkSignal`]).
const FORK_BURST: u64 = 8;
/// A tick is a burst when it brought more than this many times the recent average.
const BURST_FACTOR: u64 = 3;
/// How often the cap on the user's total is moved along with the user's other programs.
const RECENTRE_INTERVAL: Duration = Duration::from_secs(1);

/// Tells a burst of forks from the rate at which the machine forks anyway.
///
/// The last process id is a signal of the whole machine: a build or a shell loop
/// elsewhere moves it hundreds of times a second for as long as it runs. Recounting on
/// every tick that brought [`FORK_BURST`] new ids would make each launcher walk `/proc`
/// all the time on such a machine. So a tick counts as a burst only when it brought
/// several times the running average of the ticks before it: steady activity raises the
/// average and stops triggering after a few ticks, a fork bomb that starts on top of it
/// still stands out.
#[derive(Debug, Default)]
struct ForkSignal {
    seen: Option<u64>,
    /// Sixteen times the running average of new process ids per tick.
    average: u64,
}

impl ForkSignal {
    /// Takes the last process id of this tick. Returns whether anything forked since the
    /// tick before, and whether that was a burst.
    fn tick(&mut self, last_pid: u64) -> (bool, bool) {
        let new = match self.seen.replace(last_pid) {
            None => 0,
            Some(seen) if last_pid >= seen => (last_pid - seen).min(1 << 20),
            // The ids wrapped around: something forked, how much is unknown.
            Some(_) => 1,
        };
        let burst = new >= FORK_BURST && new * 16 > self.average * BURST_FACTOR;
        self.average = self.average - self.average / 8 + new * 2;
        (new != 0, burst)
    }
}

/// Where the process cap is the job's soft `RLIMIT_NPROC`: what the supervisor needs to
/// keep it at the user's other tasks plus the job's allowance.
///
/// The count of the user's other tasks is taken from `/proc` (every process of the user
/// that is not in the job's process group), not with the kernel's own check as at the
/// start: the job cannot change what `/proc` shows outside its group, while it could time
/// forks of its own against a measurement that counts them. What `/proc` does not show
/// here (processes of the same user id in other PID namespaces) is taken from the
/// difference at the start and assumed constant.
struct Recentring {
    uid: libc::uid_t,
    /// The job's hard limit: the furthest the cap may go.
    hard: u64,
    /// Tasks the kernel counted for the user at the start that `/proc` did not show.
    unseen: u64,
    next: Instant,
    /// The line about a job that cannot fork has been printed.
    reported: bool,
}

pub(crate) struct Supervisor {
    /// The first process of the tree; its pid is also the process group id.
    pid: libc::pid_t,
    pidfd: OwnedFd,
    launcher_parent: libc::pid_t,
    /// The job folder, whose contents are added up against the disk limit.
    job: OwnedFd,
    /// Handles on the policy's read-only paths, held open while the tree lives (`fs::pin`).
    _pins: Vec<OwnedFd>,
    watchdog: Watchdog,
    /// The job's cgroup, when that is what caps its processes.
    cgroup: Option<JobCgroup>,
    /// `/proc/loadavg`, read for the last process id when there is no cgroup to ask.
    loadavg: Option<File>,
    /// The user whose total the job's process cap is set on, where that is the cap.
    user_total: Option<libc::uid_t>,
}

/// Kills every process of the tree.
pub(crate) fn kill_tree(pid: libc::pid_t, cgroup: Option<&JobCgroup>) {
    // SAFETY: signals the child's process group and the child itself. While the child is
    // unreaped its pid cannot be reused, so nothing else can be hit.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
        libc::kill(pid, libc::SIGKILL);
    }
    if let Some(cgroup) = cgroup {
        cgroup.kill();
    }
}

/// A handle on the process `pid` that becomes readable when it exits.
pub(crate) fn pidfd_open(pid: libc::pid_t) -> io::Result<OwnedFd> {
    // SAFETY: pidfd_open takes a pid and flags; the result is checked.
    let fd =
        cvt(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0 as libc::c_uint) } as libc::c_int)?;
    // SAFETY: `fd` was just opened and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The last process id the kernel handed out, the fifth field of `/proc/loadavg`. It moves
/// whenever anything on the machine forks.
fn last_pid(loadavg: &File) -> Option<u64> {
    let mut buffer = [0u8; 128];
    let read = loadavg.read_at(&mut buffer, 0).ok()?;
    std::str::from_utf8(&buffer[..read])
        .ok()?
        .split_ascii_whitespace()
        .nth(4)?
        .parse()
        .ok()
}

impl Supervisor {
    pub fn new(
        pid: libc::pid_t,
        pidfd: OwnedFd,
        launcher_parent: libc::pid_t,
        job: OwnedFd,
        pins: Vec<OwnedFd>,
        watchdog: Watchdog,
        cgroup: Option<JobCgroup>,
    ) -> Self {
        let loadavg = match cgroup {
            Some(_) => None,
            None => File::open("/proc/loadavg").ok(),
        };
        Self {
            pid,
            pidfd,
            launcher_parent,
            job,
            _pins: pins,
            watchdog,
            cgroup,
            loadavg,
            user_total: None,
        }
    }

    /// For a job whose process cap is its `RLIMIT_NPROC` on the total of the user `uid`:
    /// makes the supervisor keep that cap in step with the user's other programs.
    pub fn following_the_user(mut self, uid: libc::uid_t) -> Self {
        self.user_total = Some(uid);
        self
    }

    /// Kills the tree and collects the first process. Returns its wait status.
    fn kill_and_reap(&self) -> libc::c_int {
        kill_tree(self.pid, self.cgroup.as_ref());
        self.reap()
    }

    /// Ends a job whose program never started: kills the tree and releases the watchdog.
    pub fn abandon(self) {
        self.kill_and_reap();
        self.finish();
    }

    /// The tree has been killed: removes its cgroup and releases the watchdog.
    fn finish(self) {
        if let Some(cgroup) = &self.cgroup
            && let Err(e) = cgroup.remove()
        {
            report(format_args!(
                "the job's cgroup {} could not be removed: {e}",
                cgroup.dir().display()
            ));
        }
        self.watchdog.disarm();
    }

    fn reap(&self) -> libc::c_int {
        let mut status = 0;
        loop {
            // SAFETY: waits for the launcher's own child.
            let result = unsafe { libc::waitpid(self.pid, &mut status, 0) };
            if result == self.pid || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
            {
                return status;
            }
        }
    }

    /// Waits up to `timeout` for the first process to exit, without reaping it. With
    /// `also`, the wait also ends when that descriptor becomes readable (a warm start's
    /// channel); only the exit makes the answer true.
    fn exited_within(&self, timeout: Duration, also: Option<BorrowedFd<'_>>) -> bool {
        let mut polls = [
            libc::pollfd {
                fd: self.pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: also.map_or(-1, |fd| fd.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let count: libc::nfds_t = if also.is_some() { 2 } else { 1 };
        // Rounded up, so that a wait for less than a millisecond does not turn into a spin.
        let millis = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int;
        // SAFETY: polls the first `count` entries, valid descriptors. A signal interrupts the
        // wait, which is wanted.
        unsafe { libc::poll(polls.as_mut_ptr(), count, millis) > 0 && polls[0].revents != 0 }
    }

    /// Watches the program until it ends or a limit is hit. Returns the launcher's exit code.
    /// The whole tree is gone when this returns.
    pub fn watch(self, limits: &Limits) -> i32 {
        let code = self.watch_tree(limits, None);
        self.finish();
        code
    }

    /// [`Supervisor::watch`] for a warm start ([`crate::warm`]): the same limits from the
    /// start, the idle limit until the go, the wall clock from the go. The job folder has its
    /// permissions back when this returns, whatever happened.
    pub fn watch_warm(self, limits: &Limits, mut warm: Warm) -> i32 {
        let code = self.watch_tree(limits, Some(&mut warm));
        if let Err(e) = warm.seal.open() {
            report(format_args!(
                "the job folder could not be given its permissions back: {e}"
            ));
        }
        self.finish();
        code
    }

    /// Reads what the parent sent on the start channel. The first go opens the job folder,
    /// starts the wall clock (`deadline`) and is answered; every other byte is refused,
    /// answered and reported. Returns the exit code when the job must end: the parent
    /// withdrew the spare, or the folder could not be opened.
    fn take_start_signals(
        &self,
        warm: &mut Warm,
        state: &mut WarmState,
        deadline: &mut Instant,
        limits: &Limits,
    ) -> Option<i32> {
        let bytes = match warm.channel.receive() {
            Received::Nothing => return None,
            Received::Bytes(bytes) => bytes,
            Received::Closed => {
                state.channel_open = false;
                if state.go.is_some() {
                    return None;
                }
                self.kill_and_reap();
                report(format_args!(
                    "the start channel was closed before the start signal; the spare was \
                     withdrawn and its process tree killed"
                ));
                return Some(128 + libc::SIGHUP);
            }
        };
        for byte in bytes {
            if state.go.is_none() && byte == GO {
                if let Err(e) = warm.seal.open() {
                    self.kill_and_reap();
                    report(format_args!(
                        "the job folder could not be opened at the start signal ({e}); the \
                         process tree was killed"
                    ));
                    return Some(EXIT_SANDBOX_FAILED);
                }
                let now = Instant::now();
                state.go = Some(now);
                *deadline = now + Duration::from_secs(limits.wall_seconds);
                warm.channel.answer(STARTED);
            } else {
                state.refused += 1;
                if state.go.is_some() {
                    report(format_args!(
                        "a start signal after the first was refused (refusal {}); the job runs \
                         on the clock of the first",
                        state.refused
                    ));
                } else {
                    report(format_args!(
                        "a byte that is not the start signal was refused on the start channel"
                    ));
                }
                warm.channel.answer(REFUSED);
            }
        }
        None
    }

    /// Reads the cap the job's first process gave itself and what `/proc` shows of the
    /// user now. `None` when the job is already gone.
    fn recentring(&self, uid: libc::uid_t, limits: &Limits) -> Option<Recentring> {
        let (soft, hard) = process_limit_of(self.pid).ok()?;
        let usage = tree_usage(self.pid, Some(uid));
        // Below its ceiling the cap is the kernel's count of the user's other tasks plus
        // the job's allowance, so the count can be read back from it.
        let counted = (soft < hard)
            .then(|| soft.saturating_sub(nproc::recentred_cap(0, limits.max_processes, u64::MAX)));
        Some(Recentring {
            uid,
            hard,
            unseen: counted.map_or(0, |counted| counted.saturating_sub(usage.others)),
            next: Instant::now() + RECENTRE_INTERVAL,
            reported: false,
        })
    }

    /// `warm` is `None` for a cold start. For a warm one the deadline is the idle limit
    /// until the go, and the go plus the wall-clock limit after it.
    fn watch_tree(&self, limits: &Limits, mut warm: Option<&mut Warm>) -> i32 {
        let started = Instant::now();
        let mut deadline = match &warm {
            None => started + Duration::from_secs(limits.wall_seconds),
            // Clamped once more here: no launch waits longer than the hard maximum.
            Some(warm) => started + warm.idle.min(idle_limit(MAX_IDLE_SECONDS)),
        };
        let mut warm_state = WarmState {
            go: None,
            channel_open: true,
            refused: 0,
        };
        let memory_cap = limits.memory_mb.saturating_mul(1024 * 1024);
        let disk_cap = limits.max_disk_mb.saturating_mul(1024 * 1024);
        let mut next_disk_check = started;
        // The next walk of /proc, and the earliest moment a burst of forks may bring it
        // forward to.
        let mut next_walk = started + CLOSE_CHECK_INTERVAL;
        let mut earliest_walk = started;
        let mut forks = ForkSignal::default();
        let mut seen_tasks = None;
        let mut last_fork = started;
        let mut recentring = self.user_total.and_then(|uid| self.recentring(uid, limits));
        let mut cpu_watch = CpuWatch::new(limits);
        loop {
            let now = Instant::now();
            let tick = if now.duration_since(last_fork) < IDLE_AFTER {
                TICK
            } else {
                IDLE_TICK
            };
            let wait = deadline
                .saturating_duration_since(now)
                .min(next_walk.saturating_duration_since(now))
                .min(tick);
            let channel = warm
                .as_ref()
                .filter(|_| warm_state.channel_open)
                .map(|warm| warm.channel.as_fd());
            if self.exited_within(wait, channel) {
                // Asked while the first process is a zombie and the tree still stands, so the
                // kernel's own accounting of both can be read.
                let cpu_limit = self.cpu_limit_reached(&cpu_watch);
                // Stragglers are killed while the zombie still reserves the group's id.
                kill_tree(self.pid, self.cgroup.as_ref());
                let code = unix::exit_code(self.reap());
                if cpu_limit {
                    report(format_args!(
                        "{}; the process tree was killed",
                        cpu_limit_reason(limits)
                    ));
                    return EXIT_LIMIT;
                }
                return code;
            }
            if let Some(signal) = unix::termination_signal() {
                self.kill_and_reap();
                return 128 + signal;
            }
            // SAFETY: getppid cannot fail.
            if unsafe { libc::getppid() } != self.launcher_parent {
                self.kill_and_reap();
                return 128 + libc::SIGHUP;
            }
            if let Some(warm) = warm.as_deref_mut()
                && warm_state.channel_open
                && let Some(code) =
                    self.take_start_signals(warm, &mut warm_state, &mut deadline, limits)
            {
                return code;
            }
            let now = Instant::now();
            if now >= deadline {
                self.kill_and_reap();
                if let (Some(warm), None) = (&warm, warm_state.go) {
                    report(format_args!(
                        "no start signal within the idle limit of {} s; the spare's process \
                         tree was killed",
                        warm.idle.as_secs()
                    ));
                } else {
                    report(format_args!(
                        "wall-clock limit of {} s reached; the process tree was killed",
                        limits.wall_seconds
                    ));
                }
                return EXIT_WALL_CLOCK;
            }

            // Every tick: did anything fork? With a cgroup the answer is the exact count.
            let mut exceeded = None;
            if let Some(cgroup) = &self.cgroup {
                let tasks = cgroup.tasks();
                if tasks != seen_tasks {
                    seen_tasks = tasks;
                    last_fork = now;
                }
                if let Some(tasks) = tasks.filter(|tasks| *tasks >= limits.max_processes) {
                    exceeded = Some(process_limit(limits, tasks));
                }
            } else if let Some(pid) = self.loadavg.as_ref().and_then(last_pid) {
                let (forked, burst) = forks.tick(pid);
                if forked {
                    last_fork = now;
                }
                if burst {
                    next_walk = next_walk.min(earliest_walk);
                }
            }

            if exceeded.is_none() && now >= next_walk {
                let walk = Instant::now();
                let recentre = recentring.as_mut().filter(|state| walk >= state.next);
                let usage = tree_usage(self.pid, recentre.as_ref().map(|state| state.uid));
                let took = walk.elapsed();
                cpu_watch.walked(&usage.cpu, walk);
                // Without a cgroup this is the count. With one, the cgroup's own count,
                // read above, is never smaller: every process of the group is in it.
                if usage.tasks >= limits.max_processes {
                    exceeded = Some(process_limit(limits, usage.tasks));
                } else if usage.resident_bytes >= memory_cap {
                    exceeded = Some(format!(
                        "memory limit of {} MB reached by the process tree",
                        limits.memory_mb
                    ));
                }
                if let (None, Some(state)) = (&exceeded, recentre) {
                    state.apply(self.pid, &usage, limits);
                    state.next = Instant::now() + RECENTRE_INTERVAL;
                }
                let close = usage.tasks.saturating_mul(2) >= limits.max_processes
                    || usage.resident_bytes.saturating_mul(2) >= memory_cap;
                let interval = if close {
                    CLOSE_CHECK_INTERVAL
                } else {
                    CHECK_INTERVAL
                };
                // A burst of forks brings the next walk forward, but never so far that
                // walking takes more than a tenth of the launcher's time, and a slow walk
                // (a loaded machine) never pushes the regular one back.
                let finished = Instant::now();
                earliest_walk = finished + CLOSE_CHECK_INTERVAL.max(took * 9).min(CHECK_INTERVAL);
                next_walk = finished + interval;
            }

            if exceeded.is_none() && Instant::now() >= next_disk_check {
                let started = Instant::now();
                let found = disk::usage(self.job.as_fd(), disk_cap);
                // A large folder is walked less often, so the walk never becomes the load.
                next_disk_check = Instant::now() + (started.elapsed() * 4).max(CHECK_INTERVAL);
                exceeded = match found {
                    disk::Usage::Within(_) => None,
                    disk::Usage::TooManyBytes => Some(format!(
                        "disk limit of {} MB reached in the job folder",
                        limits.max_disk_mb
                    )),
                    disk::Usage::TooManyEntries => Some(format!(
                        "disk limit reached: more than {} files in the job folder",
                        disk::MAX_ENTRIES
                    )),
                    disk::Usage::TooDeep => Some(
                        "disk limit reached: folders in the job folder are nested too deep"
                            .to_owned(),
                    ),
                };
            }
            if let Some(reason) = exceeded {
                self.kill_and_reap();
                report(format_args!("{reason}; the process tree was killed"));
                // A code of its own, so the caller can tell a limit from a crash.
                return EXIT_LIMIT;
            }
        }
    }
}

impl Supervisor {
    /// Whether the job ended at its CPU-time limit (`RLIMIT_CPU`), by the kernel's own
    /// accounting and never by a process's word. Asked once the first process has exited and
    /// before it is reaped. An exit 0 is never a limit. Otherwise it is one when
    /// 1. the first process was killed by SIGKILL or SIGXCPU and its own CPU time, read from
    ///    its zombie, is within a second of the limit; or
    /// 2. a process of the tree was seen at the limit by the regular walk ([`CpuWatch`]), is
    ///    gone or a zombie now, and ended at the limit: a zombie by its own CPU time, a
    ///    process that is gone by its CPU time at the last walk that found it plus what it
    ///    burnt per second then (taken over at least 100 ms), until the first walk that no
    ///    longer found it, with a tenth more for the error of that rate. The job failed
    ///    after it.
    ///
    /// A process that is still alive, or that ended below the limit (as every process of a
    /// PID namespace does when its first process exits), is no limit. A sighting the walk
    /// missed falls back to the exit as it is. One case is reported as the limit on purpose
    /// although the process was not killed by it: a process seen near the limit that ended on
    /// its own within a walk of reaching it, before a job that failed for another reason.
    ///
    /// Every CPU time here is the one on the clock the kernel compares with the limit
    /// ([`limit_ticks`]), so the margins can stay a second and a tenth of a second whatever
    /// else runs on the job's CPUs.
    fn cpu_limit_reached(&self, watch: &CpuWatch) -> bool {
        let Some(ended) = peek_exit(self.pid) else {
            return false;
        };
        let now = Instant::now();
        match ended {
            Ended::Exited(0) => false,
            Ended::Killed(signal) if signal == libc::SIGKILL || signal == libc::SIGXCPU => {
                let own = process_stat(self.pid).is_some_and(|stat| {
                    watch.seconds(limit_ticks(self.pid, &stat)) + 1.0 >= watch.cpu_seconds
                });
                own || watch.sighted_and_ended_at_the_limit(now)
            }
            Ended::Exited(_) | Ended::Killed(_) => watch.sighted_and_ended_at_the_limit(now),
        }
    }
}

/// The launcher's line for a job that ended at its CPU-time limit (without the tail that
/// says the tree was killed).
fn cpu_limit_reason(limits: &Limits) -> String {
    format!(
        "CPU time limit of {} s reached by one process",
        limits.cpu_seconds
    )
}

/// How the first process ended, as `waitid` tells it without reaping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Exited(i32),
    Killed(i32),
}

/// How the exited process `pid`, a child of the launcher, ended; it stays a zombie.
fn peek_exit(pid: libc::pid_t) -> Option<Ended> {
    // SAFETY: a zeroed siginfo_t is valid for the kernel to fill.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: waits for the launcher's own child without reaping it (WNOWAIT, WNOHANG).
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    // SAFETY: si_pid and si_status are set for a child that changed state.
    if result != 0 || unsafe { info.si_pid() } != pid {
        return None;
    }
    // SAFETY: as above.
    let status = unsafe { info.si_status() };
    match info.si_code {
        libc::CLD_EXITED => Some(Ended::Exited(status)),
        libc::CLD_KILLED | libc::CLD_DUMPED => Some(Ended::Killed(status)),
        _ => None,
    }
}

/// The share of a second, of one CPU, a process may still use between two walks: a
/// process is seen at its limit when its CPU time reaches the limit less this many seconds
/// for every CPU it burns (the job's CPUs, or more where it widened its mask), plus one.
const SIGHTING_WINDOW_SECONDS: f64 = 0.25;

/// The CPU time at which a process counts as seen at its limit: the limit less a margin of
/// `max(cpus, rate) × 0.25 s + 1 s`, where `rate` is the CPUs it burnt over the last walk,
/// and never below nine tenths of the limit (a small limit is not all margin).
fn sighting_threshold(cpu_seconds: f64, cpus: f64, rate: f64) -> f64 {
    let margin = cpus.max(rate) * SIGHTING_WINDOW_SECONDS + 1.0;
    (cpu_seconds - margin).max(0.9 * cpu_seconds)
}

/// How close to its limit a process that ended must have come to have ended at it: the
/// kernel kills it on the clock tick (10 ms) that takes it past the limit.
const ENDED_AT_THE_LIMIT_SECONDS: f64 = 0.1;
/// The share of what a process that is gone is reckoned to have burnt since it was last seen
/// that is allowed for the error of its rate.
const RATE_ERROR: f64 = 0.1;
/// The shortest time a rate is taken over: walks come every 10 ms near the memory or process
/// limit, and over one clock tick a rate reads 0 or double.
const RATE_WINDOW: Duration = Duration::from_millis(100);

/// What a walk last saw of one process seen at the limit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sighting {
    pid: libc::pid_t,
    start: u64,
    ticks: u64,
    at: Instant,
    /// CPUs it burnt over at least [`RATE_WINDOW`] before.
    rate: f64,
    /// The first walk that no longer found it.
    missing_at: Option<Instant>,
}

/// The rate of one process: its CPU ticks at the start of the window it is taken over, and
/// the last rate taken.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Track {
    base_ticks: u64,
    base_at: Instant,
    rate: f64,
}

/// What the regular walk of `/proc` sees of the CPU time of each process of the tree.
struct CpuWatch {
    ticks_per_second: f64,
    cpu_seconds: f64,
    cpus: f64,
    /// Each process (pid, start time) the last walk found, and its rate.
    tracks: std::collections::HashMap<(libc::pid_t, u64), Track>,
    /// The processes seen at the limit, in the order seen, as the last walk that found each
    /// one saw it.
    sighted: Vec<Sighting>,
}

impl CpuWatch {
    fn new(limits: &Limits) -> Self {
        // SAFETY: sysconf has no preconditions.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Self {
            ticks_per_second: if ticks > 0 { ticks as f64 } else { 100.0 },
            cpu_seconds: limits.cpu_seconds as f64,
            cpus: limits.cpus as f64,
            tracks: std::collections::HashMap::new(),
            sighted: Vec::new(),
        }
    }

    fn seconds(&self, ticks: u64) -> f64 {
        ticks as f64 / self.ticks_per_second
    }

    /// Takes the CPU time of every process of the tree as one walk found it at `at`.
    fn walked(&mut self, cpu: &[ProcessCpu], at: Instant) {
        let mut next = std::collections::HashMap::with_capacity(cpu.len());
        for process in cpu {
            let key = (process.pid, process.start);
            // The rate is taken over at least RATE_WINDOW: the baseline stays until it is
            // that old, and the last rate is carried meanwhile.
            let track = match self.tracks.get(&key) {
                None => Track {
                    base_ticks: process.ticks,
                    base_at: at,
                    rate: 0.0,
                },
                Some(track) => {
                    let elapsed = at.saturating_duration_since(track.base_at);
                    if elapsed >= RATE_WINDOW {
                        Track {
                            base_ticks: process.ticks,
                            base_at: at,
                            rate: self.seconds(process.ticks.saturating_sub(track.base_ticks))
                                / elapsed.as_secs_f64(),
                        }
                    } else {
                        *track
                    }
                }
            };
            let sighting = Sighting {
                pid: process.pid,
                start: process.start,
                ticks: process.ticks,
                at,
                rate: track.rate,
                missing_at: None,
            };
            if let Some(seen) = self
                .sighted
                .iter_mut()
                .find(|seen| (seen.pid, seen.start) == key)
            {
                *seen = sighting;
            } else if self.seconds(process.ticks)
                >= sighting_threshold(self.cpu_seconds, self.cpus, track.rate)
            {
                self.sighted.push(sighting);
            }
            next.insert(key, track);
        }
        self.tracks = next;
        // A process seen at the limit that this walk no longer found: when, once.
        for seen in &mut self.sighted {
            if seen.missing_at.is_none()
                && !cpu
                    .iter()
                    .any(|process| (process.pid, process.start) == (seen.pid, seen.start))
            {
                seen.missing_at = Some(at);
            }
        }
    }

    /// Whether a process seen at the limit has ended at it by `now`: a zombie whose own CPU
    /// time reached it, or a process that is gone and would have reached it at the rate it
    /// burnt when last seen, over at most the time until the first walk that missed it,
    /// allowing a tenth of that for the error of the rate. A process still alive has not.
    fn sighted_and_ended_at_the_limit(&self, now: Instant) -> bool {
        let at_the_limit = |seconds: f64| seconds + ENDED_AT_THE_LIMIT_SECONDS >= self.cpu_seconds;
        self.sighted
            .iter()
            .any(|seen| match process_stat(seen.pid) {
                Some(stat) if stat.start == seen.start && stat.state != b'Z' => false,
                Some(stat) if stat.start == seen.start => {
                    at_the_limit(self.seconds(limit_ticks(seen.pid, &stat)))
                }
                _ => {
                    let until = seen.missing_at.map_or(now, |missing| missing.min(now));
                    let window = until.saturating_duration_since(seen.at).as_secs_f64();
                    let burnt = seen.rate * window;
                    at_the_limit(self.seconds(seen.ticks) + burnt * (1.0 + RATE_ERROR))
                }
            })
    }
}

/// One process of the tree as a walk found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessCpu {
    pid: libc::pid_t,
    /// Its start time, in clock ticks after boot: with the pid, it names the process.
    start: u64,
    /// User and system time, in clock ticks.
    ticks: u64,
}

fn process_stat(pid: libc::pid_t) -> Option<Stat> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The CPU time of the process `pid`, in clock ticks, on the clock the kernel compares with
/// `RLIMIT_CPU`: its PROF clock, user plus system time as charged tick by tick to whichever
/// process runs at the tick. `/proc` gives the exact time instead, and beside a process that
/// wakes every 2 ms on the same CPU the two part: measured on WSL, the PROF clock read 60.0 s
/// at the kill of a 60 s limit while the exact time was 56.9 s. The clock of a zombie that
/// is not reaped can still be read; no permission is needed.
///
/// `stat` is what `/proc` said of `pid` just before. The clock counts only when `/proc`
/// still names the same process (its start time) after it was read; otherwise, or when the
/// clock cannot be read, the time of `stat`.
fn limit_ticks(pid: libc::pid_t, stat: &Stat) -> u64 {
    let Some(nanos) = prof_clock_nanos(pid) else {
        return stat.cpu_ticks;
    };
    if process_stat(pid).is_none_or(|after| after.start != stat.start) {
        return stat.cpu_ticks;
    }
    // SAFETY: sysconf has no preconditions.
    let per_second = u128::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|ticks| *ticks > 0)
        .unwrap_or(100);
    u64::try_from(nanos * per_second / 1_000_000_000).unwrap_or(u64::MAX)
}

/// The PROF CPU-time clock of the process `pid`, in nanoseconds: the clock id the kernel
/// builds from a process id (`(~pid) << 3`, low bits 0 for PROF; `clock_getcpuclockid`
/// hands out the same id with the bits for SCHED, the exact time).
fn prof_clock_nanos(pid: libc::pid_t) -> Option<u128> {
    const CPUCLOCK_PROF: libc::clockid_t = 0;
    let clock = (!pid << 3) | CPUCLOCK_PROF;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: passes a valid timespec for the kernel to fill.
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return None;
    }
    let seconds = u128::try_from(time.tv_sec).ok()?;
    let nanos = u128::try_from(time.tv_nsec).ok()?;
    Some(seconds * 1_000_000_000 + nanos)
}

fn process_limit(limits: &Limits, tasks: u64) -> String {
    format!(
        "process limit of {} reached ({tasks} tasks)",
        limits.max_processes
    )
}

impl Recentring {
    /// Sets the soft limit of every process of the job to what the user runs outside
    /// the job now plus the job's allowance, and says so once if the job cannot fork
    /// even then.
    fn apply(&mut self, group: libc::pid_t, usage: &TreeUsage, limits: &Limits) {
        let others = usage.others.saturating_add(self.unseen);
        let cap = nproc::recentred_cap(others, limits.max_processes, self.hard);
        for member in &usage.members {
            // The process may have gone since the walk and its id may belong to another
            // process by now. Only a process that is in the job's group and carries the
            // job's hard limit is touched. One forked a moment ago from a parent that
            // still had the old value is put right by the next round.
            // SAFETY: getpgid only reads.
            if unsafe { libc::getpgid(*member) } == group
                && process_limit_of(*member).is_ok_and(|(_, hard)| hard == self.hard)
            {
                let _ = set_process_limit_of(*member, cap, self.hard);
            }
        }
        if !self.reported
            && usage.tasks.saturating_add(1) < limits.max_processes
            && !a_fork_would_work_under(cap)
        {
            self.reported = true;
            report(format_args!(
                "the job cannot start another process or thread at the moment, although \
                 it runs only {} of the {} it may: its user runs more processes than the \
                 launcher can make room for (the user is close to its own limit, `ulimit \
                 -u`, or runs processes the launcher cannot see, as in other containers \
                 under the same user id)",
                usage.tasks, limits.max_processes
            ));
        }
    }
}

/// Whether a process of the job, whose soft `RLIMIT_NPROC` is `cap`, could fork now.
/// Asked of the kernel in a throwaway process, because only the kernel knows its count.
fn a_fork_would_work_under(cap: u64) -> bool {
    // SAFETY: the child only makes system calls and exits; the parent collects it.
    unsafe {
        let pid = libc::fork();
        if pid < 0 {
            // The launcher itself cannot fork: the user is at its own limit.
            return io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN);
        }
        if pid == 0 {
            libc::_exit(match nproc::fork_possible_under(cap) {
                Ok(false) => 1,
                _ => 0,
            });
        }
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
        !(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 1)
    }
}

/// The soft and hard `RLIMIT_NPROC` of the process `pid`.
fn process_limit_of(pid: libc::pid_t) -> io::Result<(u64, u64)> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: passes a valid rlimit struct for the kernel to fill.
    cvt(unsafe { libc::prlimit(pid, libc::RLIMIT_NPROC, std::ptr::null(), &mut limit) })?;
    Ok((limit.rlim_cur, limit.rlim_max))
}

/// Sets the soft `RLIMIT_NPROC` of the process `pid`, a process of the launcher's own
/// user. `hard` must be the hard limit it already has: only the soft limit moves.
fn set_process_limit_of(pid: libc::pid_t, soft: u64, hard: u64) -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: soft.min(hard) as libc::rlim_t,
        rlim_max: hard as libc::rlim_t,
    };
    // SAFETY: passes a valid rlimit struct; the old value is not asked for.
    cvt(unsafe { libc::prlimit(pid, libc::RLIMIT_NPROC, &limit, std::ptr::null_mut()) }).map(drop)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct TreeUsage {
    /// Processes and threads.
    tasks: u64,
    resident_bytes: u64,
    /// The processes of the group. Filled only together with `others`.
    members: Vec<libc::pid_t>,
    /// Tasks of the user asked for that are not in the group.
    others: u64,
    /// The CPU time of every process of the group.
    cpu: Vec<ProcessCpu>,
}

/// Adds up every process whose process group is `pgid`. With `others_of`, also lists
/// those processes and counts the tasks of that user outside the group.
fn tree_usage(pgid: libc::pid_t, others_of: Option<libc::uid_t>) -> TreeUsage {
    // SAFETY: sysconf has no preconditions.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0) as u64;
    let mut usage = TreeUsage::default();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return usage;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{name}/stat")) else {
            continue;
        };
        let Some(stat) = parse_stat(&stat) else {
            continue;
        };
        if stat.group == pgid {
            usage.tasks += stat.threads;
            usage.resident_bytes += stat.resident_pages * page_size;
            if let Ok(pid) = name.parse() {
                usage.cpu.push(ProcessCpu {
                    pid,
                    start: stat.start,
                    ticks: limit_ticks(pid, &stat),
                });
                if others_of.is_some() {
                    usage.members.push(pid);
                }
            }
        } else if let Some(uid) = others_of
            && entry.metadata().is_ok_and(|meta| meta.uid() == uid)
        {
            usage.others += stat.threads;
        }
    }
    usage
}

/// What the supervisor reads of one `/proc/<pid>/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    /// One letter: `R`, `S`, `Z` and so on.
    state: u8,
    group: libc::pid_t,
    /// User plus system time, in clock ticks.
    cpu_ticks: u64,
    threads: u64,
    /// Start time after boot, in clock ticks.
    start: u64,
    resident_pages: u64,
}

/// Reads `/proc/<pid>/stat`.
fn parse_stat(stat: &str) -> Option<Stat> {
    // The command name may contain spaces and parentheses; fields are counted after the
    // last closing one. See proc_pid_stat(5): state is field 3, pgrp 5, utime 14, stime 15,
    // num_threads 20, starttime 22, rss 24.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..]
        .split_ascii_whitespace()
        .collect();
    let field = |number: usize| fields.get(number - 3).copied();
    let number = |n: usize| field(n)?.parse::<u64>().ok();
    Some(Stat {
        state: *field(3)?.as_bytes().first()?,
        group: field(5)?.parse().ok()?,
        cpu_ticks: number(14)?.saturating_add(number(15)?),
        threads: number(20)?,
        start: number(22)?,
        resident_pages: number(24)?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn stat_lines_with_awkward_command_names_are_parsed() {
        let line = "4242 (a) b) c) S 1 777 777 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 9 0 12345 \
                    1000000 250 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 1 0 0 0 0 0";
        assert_eq!(
            parse_stat(line),
            Some(Stat {
                state: b'S',
                group: 777,
                cpu_ticks: 8,
                threads: 9,
                start: 12345,
                resident_pages: 250,
            })
        );
        assert_eq!(parse_stat("garbage"), None);
        assert_eq!(parse_stat("1 (x) S 1"), None);
    }

    /// The limit's clock is read for a process and for a zombie not yet reaped, and only for
    /// the process `/proc` named; otherwise `/proc`'s time stands.
    #[test]
    fn the_limit_clock_is_read_for_the_process_proc_named_and_for_a_zombie() {
        let _forks = crate::warm::tests::forks();
        // SAFETY: getpid cannot fail.
        let own = unsafe { libc::getpid() };
        assert!(prof_clock_nanos(own).is_some());
        // SAFETY: the child only spins and exits; the parent collects exactly that child.
        let child = unsafe {
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                let mut time = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                loop {
                    libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time);
                    if time.tv_sec >= 1 || time.tv_nsec >= 300_000_000 {
                        libc::_exit(0);
                    }
                }
            }
            pid
        };
        // Wait for it without reaping it.
        // SAFETY: a zeroed siginfo_t is valid for the kernel to fill; waits for the child.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            assert_eq!(
                libc::waitid(
                    libc::P_PID,
                    child as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT
                ),
                0
            );
        }
        let stat = process_stat(child).unwrap();
        assert_eq!(stat.state, b'Z');
        // The clock of a zombie stands still. It may read more or less than the exact time
        // /proc gives (the ticks went to whoever ran at them), so the two are not compared.
        let prof = prof_clock_nanos(child).unwrap();
        assert!(prof > 0);
        assert_eq!(prof_clock_nanos(child), Some(prof));
        // SAFETY: sysconf has no preconditions.
        let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u128;
        let ticks = limit_ticks(child, &stat);
        assert_eq!(u128::from(ticks), prof * per_second / 1_000_000_000);
        // A stat of another process (another start time) under the same id: /proc's time.
        let other = Stat {
            start: stat.start + 1,
            cpu_ticks: 123_456,
            ..stat
        };
        assert_eq!(limit_ticks(child, &other), 123_456);
        // SAFETY: reaps the child waited for above.
        unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };
        // A process that is gone: /proc's time.
        assert_eq!(prof_clock_nanos(child), None);
        assert_eq!(limit_ticks(child, &other), 123_456);
    }

    #[test]
    fn a_process_is_seen_at_its_limit_within_a_margin_with_a_floor() {
        // Four CPUs at 480 s: 2 s of margin.
        assert_eq!(sighting_threshold(480.0, 4.0, 0.0), 478.0);
        // A process that widened its mask to 32 CPUs: 9 s.
        assert_eq!(sighting_threshold(480.0, 4.0, 32.0), 471.0);
        // A small limit is not all margin: never below nine tenths of it.
        assert_eq!(sighting_threshold(5.0, 4.0, 1.0), 4.5);
        assert_eq!(sighting_threshold(1.0, 0.0, 0.0), 0.9);
    }

    #[test]
    fn the_walk_sights_a_process_once_and_by_its_start_time() {
        let limits = Limits {
            cpu_seconds: 5,
            cpus: 1,
            ..crate::Profile::Engine.default_limits()
        };
        let mut watch = CpuWatch::new(&limits);
        let tick = watch.ticks_per_second as u64;
        let at = Instant::now();
        let process = |pid, start, seconds: u64| ProcessCpu {
            pid,
            start,
            ticks: seconds * tick,
        };
        // Ids no process of this machine has with these start times: they are gone.
        let (spinner, sleeper, other) = (i32::MAX - 1, i32::MAX - 2, i32::MAX - 3);
        let sighted = |watch: &CpuWatch| -> Vec<libc::pid_t> {
            watch.sighted.iter().map(|seen| seen.pid).collect()
        };
        watch.walked(&[process(spinner, 1, 3), process(other, 1, 1)], at);
        assert!(watch.sighted.is_empty());
        // One CPU-second per second; the line at which it is seen is 4.5 s.
        watch.walked(
            &[process(spinner, 1, 4), process(other, 1, 1)],
            at + Duration::from_secs(1),
        );
        assert!(watch.sighted.is_empty());
        let half = |seconds: f64| ProcessCpu {
            pid: spinner,
            start: 1,
            ticks: (seconds * tick as f64) as u64,
        };
        watch.walked(&[half(4.9)], at + Duration::from_millis(1900));
        assert_eq!(sighted(&watch), [spinner]);
        // Seen once, kept up to date.
        watch.walked(&[half(4.95)], at + Duration::from_millis(1950));
        assert_eq!(sighted(&watch), [spinner]);
        // Gone 50 ms after the last walk at one CPU-second per second: it reached 5 s.
        assert!(watch.sighted_and_ended_at_the_limit(at + Duration::from_millis(2000)));
        // A process seen at 4.7 s that then slept (no CPU over its last walk) and is gone
        // ended below the limit, as one killed with the rest of a PID namespace does.
        let mut watch = CpuWatch::new(&limits);
        let sleeper_at = |seconds: f64| ProcessCpu {
            pid: sleeper,
            start: 1,
            ticks: (seconds * tick as f64) as u64,
        };
        watch.walked(&[sleeper_at(4.7)], at);
        watch.walked(&[sleeper_at(4.7)], at + Duration::from_millis(100));
        assert_eq!(sighted(&watch), [sleeper]);
        assert!(!watch.sighted_and_ended_at_the_limit(at + Duration::from_secs(5)));
        // A process still alive (this one) has not ended at the limit, whatever it used.
        // SAFETY: getpid cannot fail.
        let own = unsafe { libc::getpid() };
        let start = process_stat(own).unwrap().start;
        let mut watch = CpuWatch::new(&limits);
        watch.walked(
            &[ProcessCpu {
                pid: own,
                start,
                ticks: 9 * tick,
            }],
            at,
        );
        assert_eq!(sighted(&watch), [own]);
        assert!(!watch.sighted_and_ended_at_the_limit(at + Duration::from_secs(5)));
    }

    /// A process walked at `seconds` of CPU time at each of `times` (ms after `at`).
    fn walk_one(watch: &mut CpuWatch, at: Instant, pid: libc::pid_t, steps: &[(u64, f64)]) {
        let tick = watch.ticks_per_second;
        for (ms, seconds) in steps {
            watch.walked(
                &[ProcessCpu {
                    pid,
                    start: 1,
                    ticks: (seconds * tick).round() as u64,
                }],
                at + Duration::from_millis(*ms),
            );
        }
    }

    fn five_seconds() -> Limits {
        Limits {
            cpu_seconds: 5,
            cpus: 1,
            ..crate::Profile::Engine.default_limits()
        }
    }

    #[test]
    fn a_process_gone_is_reckoned_only_until_the_walk_that_missed_it() {
        let at = Instant::now();
        let gone = i32::MAX - 5;
        // Seen at 4.6 s of 5 burning one CPU, missing at the next walk 100 ms later, asked
        // 3 s later: it ended at 4.7 s at most, not at the limit.
        let mut watch = CpuWatch::new(&five_seconds());
        walk_one(&mut watch, at, gone, &[(0, 4.4), (100, 4.5), (200, 4.6)]);
        watch.walked(&[], at + Duration::from_millis(300));
        assert!(!watch.sighted_and_ended_at_the_limit(at + Duration::from_millis(3300)));
        // Last seen at 4.95 s burning one CPU, missing at the next walk: the limit.
        let mut watch = CpuWatch::new(&five_seconds());
        walk_one(&mut watch, at, gone, &[(0, 4.75), (100, 4.85), (200, 4.95)]);
        watch.walked(&[], at + Duration::from_millis(300));
        assert!(watch.sighted_and_ended_at_the_limit(at + Duration::from_millis(3300)));
    }

    #[test]
    fn the_rate_is_the_same_whether_the_walk_comes_every_10_or_every_100_ms() {
        let at = Instant::now();
        let pid = i32::MAX - 6;
        // One CPU from 4.0 s, walked every 10 ms and every 100 ms: up to 4.4 s neither is
        // seen, at 4.5 s both are, with the same rate.
        let often_steps = |last: u64| -> Vec<(u64, f64)> {
            (0..=last)
                .map(|i| (i * 10, 4.0 + i as f64 * 0.01))
                .collect()
        };
        let seldom_steps = |last: u64| -> Vec<(u64, f64)> {
            (0..=last)
                .map(|i| (i * 100, 4.0 + i as f64 * 0.1))
                .collect()
        };
        let mut often = CpuWatch::new(&five_seconds());
        walk_one(&mut often, at, pid, &often_steps(40));
        let mut seldom = CpuWatch::new(&five_seconds());
        walk_one(&mut seldom, at, pid, &seldom_steps(4));
        assert!(often.sighted.is_empty() && seldom.sighted.is_empty());
        let mut often = CpuWatch::new(&five_seconds());
        walk_one(&mut often, at, pid, &often_steps(50));
        let mut seldom = CpuWatch::new(&five_seconds());
        walk_one(&mut seldom, at, pid, &seldom_steps(5));
        let rate = |watch: &CpuWatch| watch.tracks[&(pid, 1)].rate;
        assert!((rate(&often) - 1.0).abs() < 0.02, "{}", rate(&often));
        assert!((rate(&seldom) - 1.0).abs() < 0.02, "{}", rate(&seldom));
        let seen = |watch: &CpuWatch| watch.sighted.iter().map(|s| s.pid).collect::<Vec<_>>();
        assert_eq!(seen(&often), [pid]);
        assert_eq!(seen(&seldom), [pid]);
    }

    #[test]
    fn the_last_process_id_moves_when_something_forks() {
        let _forks = crate::warm::tests::forks();
        let loadavg = File::open("/proc/loadavg").unwrap();
        let first = last_pid(&loadavg).unwrap();
        assert!(first > 0);
        let status = std::process::Command::new("/bin/true").status().unwrap();
        assert!(status.success());
        assert_ne!(last_pid(&loadavg), Some(first));
    }

    #[test]
    fn own_process_group_is_counted() {
        // SAFETY: getpgrp cannot fail.
        let usage = tree_usage(unsafe { libc::getpgrp() }, None);
        assert!(usage.tasks >= 1);
        assert!(usage.resident_bytes > 0);
        assert_eq!((usage.members.len(), usage.others), (0, 0));
    }

    #[test]
    fn the_users_tasks_outside_a_group_are_counted() {
        let _forks = crate::warm::tests::forks();
        // A child in a process group of its own: it is the group, the test is outside.
        // SAFETY: the child only makes system calls; the parent kills and collects it.
        unsafe {
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                libc::setpgid(0, 0);
                loop {
                    libc::pause();
                }
            }
            libc::setpgid(pid, pid);
            let usage = tree_usage(pid, Some(libc::getuid()));
            libc::kill(pid, libc::SIGKILL);
            let mut status = 0;
            libc::waitpid(pid, &mut status, 0);
            assert_eq!((usage.tasks, &usage.members), (1, &vec![pid]));
            // At least every thread of this test process.
            assert!(usage.others >= 1, "{usage:?}");
        }
    }

    #[test]
    fn a_process_can_read_and_move_its_own_soft_limit() {
        // SAFETY: getpid cannot fail.
        let own = unsafe { libc::getpid() };
        let (soft, hard) = process_limit_of(own).unwrap();
        assert!(soft <= hard);
        set_process_limit_of(own, soft, hard).unwrap();
        assert_eq!(process_limit_of(own).unwrap(), (soft, hard));
    }

    #[test]
    fn steady_forking_elsewhere_is_not_a_burst() {
        let mut signal = ForkSignal::default();
        let mut pid = 1000;
        assert_eq!(signal.tick(pid), (false, false));
        // A shell loop elsewhere: eight or nine new ids every tick, for five seconds.
        let mut bursts = 0;
        for tick in 0..500 {
            pid += 8 + tick % 2;
            let (forked, burst) = signal.tick(pid);
            assert!(forked);
            bursts += u32::from(burst);
        }
        assert!(bursts <= 4, "{bursts} bursts in steady activity");
        // Nothing for a tick is no burst either.
        assert_eq!(signal.tick(pid), (false, false));
        // A fork bomb on top of it stands out at once.
        pid += 400;
        assert_eq!(signal.tick(pid), (true, true));
    }

    #[test]
    fn a_burst_on_a_quiet_machine_is_seen_at_once() {
        let mut signal = ForkSignal::default();
        assert_eq!(signal.tick(500), (false, false));
        assert_eq!(signal.tick(503), (true, false));
        assert_eq!(signal.tick(503 + FORK_BURST), (true, true));
        // Ids that wrap around say that something forked, not how much.
        assert_eq!(signal.tick(301), (true, false));
    }
}
