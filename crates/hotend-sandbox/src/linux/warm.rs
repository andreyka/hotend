//! The launcher's side of a warm start ([`crate::warm`]): the start channel it receives
//! from its parent, and the seal on the job folder that the go lifts.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use crate::unix::cvt;

/// The launcher's end of the start channel: a Unix stream socket inherited from the
/// parent, close-on-exec and non-blocking from the moment the launcher takes it.
pub(crate) struct StartChannel {
    fd: OwnedFd,
}

/// What one look at the start channel found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Received {
    /// Nothing new.
    Nothing,
    /// These bytes, in order.
    Bytes(Vec<u8>),
    /// The parent closed its end.
    Closed,
}

impl StartChannel {
    /// Takes the inherited descriptor `fd`, which must be a Unix stream socket. On success
    /// the launcher owns it; a descriptor that is not one is left alone and refused.
    pub fn take(fd: RawFd) -> io::Result<Self> {
        // SAFETY: fstat fills a zeroed plain-data struct; a closed descriptor fails.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        cvt(unsafe { libc::fstat(fd, &mut stat) })?;
        if stat.st_mode & libc::S_IFMT != libc::S_IFSOCK {
            return Err(io::Error::other("the start channel is not a socket"));
        }
        let option = |name: libc::c_int| -> io::Result<libc::c_int> {
            let mut value: libc::c_int = 0;
            let mut length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: passes a valid integer and its length for the kernel to fill.
            cvt(unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    name,
                    (&raw mut value).cast(),
                    &mut length,
                )
            })?;
            Ok(value)
        };
        if option(libc::SO_DOMAIN)? != libc::AF_UNIX || option(libc::SO_TYPE)? != libc::SOCK_STREAM
        {
            return Err(io::Error::other(
                "the start channel is not a Unix stream socket",
            ));
        }
        // SAFETY: the descriptor is open (fstat succeeded) and from here on owned by this
        // value alone: the parent handed it to the launcher and nothing else here uses it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: plain fcntl calls on a descriptor this process owns.
        unsafe {
            cvt(libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC))?;
            let flags = cvt(libc::fcntl(fd.as_raw_fd(), libc::F_GETFL))?;
            cvt(libc::fcntl(
                fd.as_raw_fd(),
                libc::F_SETFL,
                flags | libc::O_NONBLOCK,
            ))?;
        }
        Ok(Self { fd })
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.fd)
    }

    /// Reads what has arrived, without waiting.
    pub fn receive(&self) -> Received {
        let mut buffer = [0u8; 64];
        // SAFETY: reads into a valid buffer of the given length from a descriptor this
        // process owns.
        let read = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                libc::MSG_DONTWAIT,
            )
        };
        match read {
            0 => Received::Closed,
            n if n > 0 => Received::Bytes(buffer[..n as usize].to_vec()),
            _ => match io::Error::last_os_error().raw_os_error() {
                Some(libc::EAGAIN | libc::EINTR) => Received::Nothing,
                // A broken connection is a closed one.
                _ => Received::Closed,
            },
        }
    }

    /// Answers the parent, best effort: a parent that has gone does not stop the job, and
    /// never raises SIGPIPE.
    pub fn answer(&self, byte: u8) {
        // SAFETY: writes one byte from a valid buffer to a descriptor this process owns.
        unsafe {
            libc::send(
                self.fd.as_raw_fd(),
                [byte].as_ptr().cast(),
                1,
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            );
        }
    }
}

/// The job folder's mode while the spare waits: no access by mode. The program cannot
/// change it (no capability, and seccomp neutralises mode changes); the folder's owner
/// outside the sandbox can, so an early write by anyone fails loudly unless they change
/// the mode on purpose first. The forked child sets it (`super::child::seal_job_folder`);
/// the launcher puts the original back.
pub(crate) const SEALED_MODE: libc::mode_t = 0;

/// The job folder's original mode, put back at the go and on every way out. It is changed
/// through the launcher's own handle on the folder (`/proc/self/fd/<pin>`), so it reaches
/// the folder the job was given even if its path has been renamed since.
pub(crate) struct Seal {
    /// A handle of its own on the job folder, so it outlives the launcher's other ones.
    folder: OwnedFd,
    mode: libc::mode_t,
    open: bool,
}

impl Seal {
    /// Records the mode of the folder behind `pin`, the launcher's handle on the job folder
    /// (`super::fs::pin`).
    pub fn record(pin: BorrowedFd<'_>) -> io::Result<Self> {
        let folder = pin.try_clone_to_owned()?;
        // SAFETY: fstat fills a zeroed plain-data struct from a descriptor this process
        // owns.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        cvt(unsafe { libc::fstat(folder.as_raw_fd(), &mut stat) })?;
        Ok(Self {
            folder,
            mode: stat.st_mode & 0o7777,
            open: false,
        })
    }

    /// Puts the original mode back. Done once; later calls change nothing.
    pub fn open(&mut self) -> io::Result<()> {
        if self.open {
            return Ok(());
        }
        let path = std::ffi::CString::new(format!("/proc/self/fd/{}", self.folder.as_raw_fd()))
            .map_err(io::Error::other)?;
        // SAFETY: `path` is a valid C string naming this process's own descriptor.
        cvt(unsafe { libc::chmod(path.as_ptr(), self.mode) })?;
        self.open = true;
        Ok(())
    }
}

impl Drop for Seal {
    fn drop(&mut self) {
        if let Err(e) = self.open() {
            crate::error::report(format_args!(
                "the job folder could not be given its permissions back: {e}"
            ));
        }
    }
}

/// What the supervisor needs for a warm job.
pub(crate) struct Warm {
    pub channel: StartChannel,
    /// How long the spare may wait for its go ([`crate::warm::idle_limit`]).
    pub idle: Duration,
    pub seal: Seal,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::IntoRawFd;
    use std::os::unix::fs::PermissionsExt;

    /// No unit test forks while this one's socket pair exists ([`crate::warm::tests::forks`]),
    /// and it waits a moment for the closed state rather than reading once: a copy of the
    /// parent's end held by a forked child delays `Closed` until that child execs or exits.
    #[test]
    fn only_a_unix_stream_socket_is_taken_as_the_start_channel() {
        let _forks = crate::warm::tests::forks();
        let (read, write) = crate::unix::pipe().unwrap();
        assert!(StartChannel::take(read.as_raw_fd()).is_err());
        assert!(StartChannel::take(write.as_raw_fd()).is_err());
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(StartChannel::take(file.as_raw_fd()).is_err());
        let datagram = std::os::unix::net::UnixDatagram::pair().unwrap();
        assert!(StartChannel::take(datagram.0.as_raw_fd()).is_err());
        assert!(StartChannel::take(1 << 20).is_err());

        let (mut parent, launcher) = std::os::unix::net::UnixStream::pair().unwrap();
        let channel = StartChannel::take(launcher.into_raw_fd()).unwrap();
        assert_eq!(channel.receive(), Received::Nothing);
        parent.write_all(b"g").unwrap();
        assert_eq!(channel.receive(), Received::Bytes(b"g".to_vec()));
        channel.answer(b's');
        let mut answer = [0u8; 1];
        parent.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"s");
        drop(parent);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            match channel.receive() {
                Received::Closed => break,
                Received::Nothing if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => panic!("the closed channel read {other:?}"),
            }
        }
        // An answer to a parent that has gone neither fails nor raises SIGPIPE.
        channel.answer(b'r');
    }

    /// One of the two barriers between the program and the start channel: the launcher
    /// makes its end close-on-exec the moment it takes it. (The other, the child's sweep of
    /// every inherited descriptor, is `an_inherited_descriptor_never_reaches_the_program`
    /// in `tests/warm.rs`.)
    #[test]
    fn the_start_channel_is_close_on_exec_where_it_is_taken() {
        let (_parent, launcher) = std::os::unix::net::UnixStream::pair().unwrap();
        let fd = launcher.into_raw_fd();
        let close_on_exec =
            // SAFETY: reads the flags of a descriptor this test owns.
            |fd: RawFd| unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC != 0;
        // As the parent hands it over: inheritable.
        // SAFETY: clears the flags of a descriptor this test owns.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        assert!(!close_on_exec(fd));
        let channel = StartChannel::take(fd).unwrap();
        assert!(close_on_exec(channel.as_fd().as_raw_fd()));
    }

    #[test]
    fn the_seal_puts_the_original_mode_back_once_and_when_dropped() {
        let job = tempfile::tempdir().unwrap();
        std::fs::set_permissions(job.path(), std::fs::Permissions::from_mode(0o750)).unwrap();
        let (pin, _) = super::super::fs::pin(job.path(), &[]).unwrap();
        let mode = || std::fs::metadata(job.path()).unwrap().permissions().mode() & 0o7777;
        let mut seal = Seal::record(std::os::fd::AsFd::as_fd(&pin)).unwrap();
        std::fs::set_permissions(job.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
        seal.open().unwrap();
        assert_eq!(mode(), 0o750);
        // Once open, a later change by the job's owner is left alone.
        std::fs::set_permissions(job.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        seal.open().unwrap();
        assert_eq!(mode(), 0o700);
        drop(seal);
        assert_eq!(mode(), 0o700);

        // A seal that was never opened opens when dropped.
        let seal = Seal::record(std::os::fd::AsFd::as_fd(&pin)).unwrap();
        std::fs::set_permissions(job.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
        drop(seal);
        assert_eq!(mode(), 0o700);
    }
}
