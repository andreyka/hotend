//! Runs every launch of the `hotend-sandbox` launcher beside it as a warm start whose go
//! is already sent, so that tests written for cold starts run through the warm path
//! unchanged (debug builds honour `HOTEND_SANDBOX_BIN`):
//!
//! ```text
//! cargo build -p hotend-sandbox --examples
//! HOTEND_SANDBOX_BIN=$PWD/target/debug/examples/warm_launcher \
//!     cargo test -p hotend-sandbox --test limits
//! ```
//!
//! It puts the go on a fresh start channel, closes its own end, and replaces itself with
//! the launcher (same process id, same parent), adding `--start-fd`. The launcher reads the
//! go as soon as it watches the job: the job starts warm, at once, with the default idle
//! limit. Other commands (`probe`) are passed through untouched.

// A test helper: anything it cannot do is a broken test setup, said at once.
#![allow(clippy::expect_used)]

#[cfg(target_os = "linux")]
fn main() {
    use std::ffi::OsString;
    use std::io::Write;
    use std::os::fd::{IntoRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    let exe = std::env::current_exe().expect("the path of this program");
    let launcher = exe
        .parent()
        .and_then(|examples| examples.parent())
        .map(|dir| dir.join("hotend-sandbox"))
        .expect("the launcher beside the examples folder");
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|first| first == "run") {
        let (mut parent, child) = std::os::unix::net::UnixStream::pair().expect("a start channel");
        parent
            .write_all(&[hotend_sandbox::warm::GO])
            .expect("the go");
        drop(parent);
        let fd = OwnedFd::from(child).into_raw_fd();
        // SAFETY: clears close-on-exec on a descriptor this process owns, so that the
        // launcher receives it.
        assert!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } == 0);
        args.splice(1..1, ["--start-fd".into(), fd.to_string().into()]);
    }
    let error = std::process::Command::new(&launcher).args(args).exec();
    eprintln!("warm_launcher: cannot run {}: {error}", launcher.display());
    std::process::exit(125);
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("warm_launcher: warm starts exist on Linux only");
    std::process::exit(125);
}
