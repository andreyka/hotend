//! Warm start: a job's program is started before the job is known and waits, fully
//! confined, for a start signal from the process that launched it.
//!
//! A warm launch is asked for per launch ([`crate::warm_command`]), never by default, and
//! only the Linux launcher carries it out. Everything below holds from the first
//! instruction of the program; the start signal (the "go") only starts the wall clock and
//! opens the job folder.
//!
//! # How each condition is met
//!
//! Each line names the code, the mutation that breaks it and the test that then fails
//! (`tests/warm.rs` unless a module is named).
//!
//! 1. **The wall limit counts from the go, enforced outside the sandbox.** The launcher's
//!    supervisor (`linux::supervisor`) owns the deadline: before the go it is the idle
//!    limit, after it the moment of the go plus `wall_seconds`. The program has no part in
//!    it. Mutation: the deadline after the go counted from the spawn instead. Fails:
//!    `the_wall_clock_counts_from_the_go` (the job dies before its go is answered).
//! 2. **The signal comes only from the launching parent, over a channel the program cannot
//!    write to, and is accepted once.** The channel is one end of a Unix stream socket
//!    pair: the parent keeps the other end, the launcher receives this one as an inherited
//!    descriptor (`--start-fd`) and checks that it is a Unix stream socket. Two barriers
//!    keep it from the program, each watched by its own test: the launcher marks it
//!    close-on-exec the moment it takes it (`linux::warm`), and the child sweeps every
//!    inherited descriptor above stdio to close-on-exec before `execve` (`linux::child`).
//!    The program cannot reach the launcher's descriptors through `/proc` either (Landlock
//!    scopes ptrace access, and the PID namespace hides the launcher). The first `g` is the
//!    go and is answered `s`; every later byte is refused, answered `r` and reported on
//!    stderr. Mutations and the tests that fail: close-on-exec removed alone,
//!    `the_start_channel_is_close_on_exec_where_it_is_taken` (`linux::warm`); the child's
//!    sweep removed alone, `an_inherited_descriptor_never_reaches_the_program` (cold and
//!    warm); every `g` accepted, `the_start_signal_is_accepted_once`. With both barriers
//!    gone, `the_program_holds_no_handle_on_the_start_channel` sees the socket.
//! 3. **A hard idle maximum kills a spare that never gets its go.** [`MAX_IDLE_SECONDS`]
//!    is the most any launch may ask for: the launcher refuses a larger `--idle-seconds`
//!    (`cli`) and the supervisor clamps to it again ([`idle_limit`]). A spare that has no
//!    go by then is killed (exit code 124). So a job lives at most the idle limit plus
//!    its unchanged wall limit. Mutation: the idle kill removed. Fails:
//!    `a_spare_without_its_go_is_killed_at_the_idle_limit`. Mutation: the hard maximum
//!    not applied. Fails: `idle_limits_never_pass_the_hard_maximum` (this module); the
//!    refusal of a larger request: `warm_options_are_checked` (`cli`).
//! 4. **Nothing of a job is readable before the go.** The forked child, after it has
//!    entered the job folder and before it confines itself, sets the folder's mode to
//!    `000` and checks that the file system kept it (`linux::child`); a folder whose file
//!    system ignores modes refuses the warm start (exit code 125). From then on the program
//!    can neither list, read nor add anything in it, and cannot change that: it holds no
//!    capability that overrides file modes, and its seccomp filter neutralises mode
//!    changes. The folder's owner outside the sandbox can still change the mode back; what
//!    holds is that an early write by the parent, or by anyone else, fails loudly unless
//!    they deliberately change the mode first. At the go the launcher puts the original back,
//!    and it does so on every way out (`linux::warm::Seal`). The program's arguments are the
//!    caller's fixed invocation; the job's inputs live in the sealed folder.
//!    Mutation: the folder not sealed. Fails:
//!    `nothing_of_the_job_is_readable_before_the_go`.
//! 5. **Limits are those of the cold path from the first instruction.** A warm launch
//!    carries the same [`crate::Policy`] as a cold one; only `--start-fd` and
//!    `--idle-seconds` are added (`warm_launcher_args`). The child confines itself with
//!    the same code and the same values, so memory, CPU, file, network and process limits
//!    count from the spawn; the supervisor watches memory, tasks and disk from the spawn.
//!    Mutation: a warm launch drops the memory limit. Fails:
//!    `a_warm_launch_carries_the_cold_policy_field_by_field` (`command`). From the first
//!    instruction: `limits_hold_before_the_go`. The existing limit tests run unchanged in
//!    warm mode through `examples/warm_launcher.rs`:
//!    `HOTEND_SANDBOX_BIN=target/debug/examples/warm_launcher cargo test -p
//!    hotend-sandbox --test limits`.
//! 6. **Opt-in per launch; the cold path is unchanged.** Without `--start-fd` the launcher
//!    takes the code path it always took: no new argument, no sealing, the deadline from
//!    the spawn. The existing sandbox tests pass without edits. Mutation: the cold path
//!    seals the job folder too. Fails: `filesystem_is_limited_to_the_job_folder`
//!    (`tests/isolation.rs`).
//! 7. **Linux only.** The macOS launcher is untouched: the default `Backend::run_warm`
//!    refuses, and [`crate::warm_command`] never asks a macOS launcher for a warm start: it
//!    returns a cold command and says why. Mutation: a warm request on macOS goes to the
//!    launcher. Fails (runs on Linux): `a_warm_request_on_macos_starts_cold` (`command`).
//!
//! # The start channel
//!
//! The parent writes one byte `g`. The launcher opens the job folder, starts the wall
//! clock and answers `s`. Any byte after that is answered `r`. If the
//! parent closes its end before the go, the spare is withdrawn: the launcher kills the tree
//! and exits with 128 + SIGHUP. Closing it after the go changes nothing.

/// The most seconds a spare may wait for its go. No launch can ask for more.
pub const MAX_IDLE_SECONDS: u64 = 180;

/// The byte the parent sends as the go.
pub const GO: u8 = b'g';
/// The launcher's answer to the go: the folder is open and the wall clock runs.
pub const STARTED: u8 = b's';
/// The launcher's answer to any byte after the go, or to a byte that is not the go.
pub const REFUSED: u8 = b'r';

/// A warm launch as the launcher received it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarmOptions {
    /// The inherited descriptor of the launcher's end of the start channel.
    pub start_fd: i32,
    /// Seconds the spare may wait for its go; at most [`MAX_IDLE_SECONDS`].
    pub idle_seconds: u64,
}

/// The idle limit the supervisor applies: what was asked for, never more than
/// [`MAX_IDLE_SECONDS`].
pub fn idle_limit(requested_seconds: u64) -> std::time::Duration {
    std::time::Duration::from_secs(requested_seconds.min(MAX_IDLE_SECONDS))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Held by every unit test of the crate that forks, and by the start-channel test of
    /// `linux::warm` while its socket pair exists. A forked child holds a copy of every
    /// descriptor of the test process until it execs or exits, and a copy of the parent's
    /// end keeps the launcher's end from reading as closed.
    pub(crate) fn forks() -> std::sync::MutexGuard<'static, ()> {
        static FORKS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        FORKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn idle_limits_never_pass_the_hard_maximum() {
        assert_eq!(idle_limit(1).as_secs(), 1);
        assert_eq!(idle_limit(MAX_IDLE_SECONDS).as_secs(), MAX_IDLE_SECONDS);
        assert_eq!(idle_limit(MAX_IDLE_SECONDS + 1).as_secs(), MAX_IDLE_SECONDS);
        assert_eq!(idle_limit(u64::MAX).as_secs(), MAX_IDLE_SECONDS);
    }
}
