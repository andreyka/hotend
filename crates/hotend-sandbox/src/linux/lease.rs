//! Leases on CPUs, so that jobs started at the same time are offered different CPUs.
//!
//! The mask a job starts on ([`super::affinity`]) is chosen by the same ranking for every
//! job, so without leases every job of a machine starts on the same few CPUs. A lease is a
//! claim on one CPU, held by the launcher for as long as its job runs: a job is offered the
//! best-ranked CPUs nobody else claims, then second claims, and so on.
//!
//! A claim is an exclusive write lock of an open file description (`F_OFD_SETLK`, never
//! waiting) on one byte of the file `hotend-cpus/slots` in the user's runtime folder: byte
//! `layer × 1024 + cpu`, where layer 0 is a CPU's first claim, layer 1 its second, up to
//! [`LAYERS`]. The kernel drops every lock of a description when its last descriptor is
//! closed, so a launcher that dies, even from SIGKILL, frees its CPUs. The descriptor is
//! opened close-on-exec, so the job never holds one; but a process forked while a lease is
//! open holds a copy of the descriptor until it execs or closes it, so the CPUs are free
//! when the last copy is closed, which can be a moment after the lease is dropped. The
//! launcher is single-threaded and forks only while it holds its lease (the job's first
//! process, which closes everything at its exec, and the watchdog, which closes everything
//! but its pipe at once), so in Hotend that moment ends before the lease does; a test
//! process whose other threads fork is where it shows. Nothing ever asks who holds a lock:
//! a claim is taken or it is not.
//!
//! The lease is a courtesy like the mask itself. When the folder cannot be trusted, or
//! every layer is taken, the job gets the mask it would have got without leases.
//!
//! The folder is `$XDG_RUNTIME_DIR/hotend-cpus`, or `/run/user/<uid>/hotend-cpus` when that
//! variable is unset or its folder does not pass the checks; never the home folder or
//! `/tmp`. Every check is made on descriptors, never on a path twice: the runtime folder
//! and `hotend-cpus` belong to the user and are closed to everyone else, `hotend-cpus` and
//! `slots` are no symbolic links, and `slots` is a regular file with one name. The launcher
//! never changes or removes what it finds; a folder that fails a check means no lease. A
//! folder the job could open (inside its job folder or a read-only path of its policy)
//! means no lease either, since a lock needs no write access.

use std::ffi::{CString, OsStr};
use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::unix::cvt;

/// How many claims one CPU can carry: with every layer taken (more than 64 jobs of four
/// CPUs on 32 CPUs) a job gets the mask it would get without leases.
pub(crate) const LAYERS: u64 = 8;

/// The byte of `slots` for CPU 0 of each layer: room for every CPU a `cpu_set_t` holds.
const LAYER_STRIDE: u64 = libc::CPU_SETSIZE as u64;

/// The folder in the runtime folder, and the file in it.
const FOLDER: &str = "hotend-cpus";
const SLOTS: &str = "slots";

/// Why a job takes no lease, in fixed words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Off {
    /// Neither `XDG_RUNTIME_DIR` nor `/run/user/<uid>` names a folder that exists.
    NoRuntimeFolder,
    /// A folder or the file belongs to another user.
    NotOwned,
    /// A folder is open to the group or to other users.
    OpenToOthers,
    /// `hotend-cpus` or `slots` is a symbolic link.
    Link,
    /// `hotend-cpus` is not a folder.
    NotAFolder,
    /// `slots` is not a regular file.
    NotAFile,
    /// `slots` has more than one name.
    MoreThanOneName,
    /// The job could open the folder.
    WithinReach,
    /// A system call failed; the step it was for.
    Failed(&'static str),
}

impl fmt::Display for Off {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntimeFolder => f.write_str(
                "no runtime folder: XDG_RUNTIME_DIR is unset or names no folder, and \
                 /run/user/<uid> does not exist",
            ),
            Self::NotOwned => f.write_str("the lease folder belongs to another user"),
            Self::OpenToOthers => f.write_str("the lease folder is open to other users"),
            Self::Link => f.write_str("the lease folder or its file is a symbolic link"),
            Self::NotAFolder => f.write_str("the lease folder is not a folder"),
            Self::NotAFile => f.write_str("the lease file is not a regular file"),
            Self::MoreThanOneName => f.write_str("the lease file has more than one name"),
            Self::WithinReach => f.write_str("the job could open the lease folder"),
            Self::Failed(step) => write!(f, "cannot {step}"),
        }
    }
}

/// The runtime folders to try, in order: `XDG_RUNTIME_DIR` when it is an absolute path,
/// then `/run/user/<uid>`.
pub(crate) fn candidates(xdg_runtime_dir: Option<&OsStr>, uid: libc::uid_t) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(dir) = xdg_runtime_dir.map(Path::new)
        && dir.is_absolute()
    {
        found.push(dir.to_path_buf());
    }
    found.push(PathBuf::from(format!("/run/user/{uid}")));
    found
}

/// The open `slots` file, checked, before any claim.
pub(crate) struct Slots(OwnedFd);

/// The CPUs a job holds, for as long as this lives.
pub(crate) struct Lease {
    /// Holds every claim; closing it releases them all.
    _slots: OwnedFd,
    /// The CPUs, in ascending order; always as many as were asked for.
    pub cpus: Vec<usize>,
}

/// Opens the lease file in the first of `runtime_dirs` that passes every check, as the
/// user `uid`. `reach` are the paths the job may open (its folder and the read-only paths
/// of its policy, canonical); a lease folder within or around one of them, or around a
/// fixed path every job may read, is refused, and then no other folder is tried: the
/// policy is what stands in the way. Otherwise the error is that of the first folder tried.
pub(crate) fn open(
    runtime_dirs: &[PathBuf],
    uid: libc::uid_t,
    reach: &[&Path],
) -> Result<Slots, Off> {
    let mut first = None;
    for dir in runtime_dirs {
        match open_in(dir, uid, reach) {
            Ok(slots) => return Ok(slots),
            Err(Off::WithinReach) => return Err(Off::WithinReach),
            Err(off) => {
                first.get_or_insert(off);
            }
        }
    }
    Err(first.unwrap_or(Off::NoRuntimeFolder))
}

/// Whether leases can be had on this machine, as far as can be told without a policy and
/// without creating or claiming anything: the state of the first runtime folder that
/// passes the checks, with its lease folder and file where they exist already.
pub(crate) fn state(runtime_dirs: &[PathBuf], uid: libc::uid_t) -> Result<(), Off> {
    let mut first = None;
    for dir in runtime_dirs {
        match state_in(dir, uid) {
            Ok(()) => return Ok(()),
            Err(off) => {
                first.get_or_insert(off);
            }
        }
    }
    Err(first.unwrap_or(Off::NoRuntimeFolder))
}

fn state_in(runtime_dir: &Path, uid: libc::uid_t) -> Result<(), Off> {
    let runtime = open_runtime(runtime_dir, uid)?;
    let folder = match open_entry(&runtime, FOLDER, libc::O_RDONLY, Off::NotAFolder) {
        Ok(folder) => folder,
        Err(None) => return Ok(()),
        Err(Some(off)) => return Err(off),
    };
    check_folder(&folder, uid)?;
    match open_entry(&folder, SLOTS, libc::O_RDONLY, Off::NotAFile) {
        Ok(slots) => check_file(&slots, uid),
        Err(None) => Ok(()),
        Err(Some(off)) => Err(off),
    }
}

/// Opens `name` under `dir` without following a link and without blocking: `Err(None)`
/// when it does not exist.
fn open_entry(
    dir: &OwnedFd,
    name: &str,
    access: libc::c_int,
    wrong: Off,
) -> Result<OwnedFd, Option<Off>> {
    let name = CString::new(name).map_err(|_| Some(Off::Failed("name the lease file")))?;
    // SAFETY: opens a valid C string under a descriptor this process owns.
    let fd = cvt(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            access | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    })
    .map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => None,
        _ => Some(link_or(e, wrong, "open the lease folder")),
    })?;
    // SAFETY: `fd` was just opened and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens the runtime folder and checks it.
fn open_runtime(runtime_dir: &Path, uid: libc::uid_t) -> Result<OwnedFd, Off> {
    let path =
        CString::new(runtime_dir.as_os_str().as_bytes()).map_err(|_| Off::NoRuntimeFolder)?;
    // SAFETY: opens a valid C string; the result is checked.
    let runtime = cvt(unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })
    .map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) | Some(libc::ENOTDIR) => Off::NoRuntimeFolder,
        _ => Off::Failed("open the runtime folder"),
    })?;
    // SAFETY: `runtime` was just opened and is owned by nothing else.
    let runtime = unsafe { OwnedFd::from_raw_fd(runtime) };
    check_folder(&runtime, uid)?;
    Ok(runtime)
}

/// The lease file: a regular file of the user `uid` with one name.
fn check_file(slots: &OwnedFd, uid: libc::uid_t) -> Result<(), Off> {
    let stat = fstat(slots)?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(Off::NotAFile);
    }
    if stat.st_uid != uid {
        return Err(Off::NotOwned);
    }
    if stat.st_nlink != 1 {
        return Err(Off::MoreThanOneName);
    }
    Ok(())
}

/// The paths every job may open whatever its policy (`super::fs`).
fn fixed_reach() -> Vec<&'static Path> {
    super::fs::SYSTEM_READ_ONLY
        .iter()
        .chain(&super::fs::PROC_READ_ONLY)
        .chain(&super::fs::DEVICES_READ_ONLY)
        .chain(&["/dev/null"])
        .map(Path::new)
        .collect()
}

fn open_in(runtime_dir: &Path, uid: libc::uid_t, reach: &[&Path]) -> Result<Slots, Off> {
    let runtime = open_runtime(runtime_dir, uid)?;
    // Before anything is created: the lease folder would be within the job's reach.
    let real = std::fs::read_link(format!("/proc/self/fd/{}", runtime.as_raw_fd()))
        .map_err(|_| Off::Failed("find the runtime folder"))?
        .join(FOLDER);
    if reaches(&real, reach) || reaches(&real, &fixed_reach()) {
        return Err(Off::WithinReach);
    }

    let name = CString::new(FOLDER).map_err(|_| Off::Failed("name the lease folder"))?;
    // SAFETY: creates a folder by a valid C string under a descriptor this process owns.
    let made = unsafe { libc::mkdirat(runtime.as_raw_fd(), name.as_ptr(), 0o700) };
    if made != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
        return Err(Off::Failed("create the lease folder"));
    }
    // SAFETY: as above; the result is checked. No O_DIRECTORY: with it a symbolic link
    // fails as "not a folder", and the kind is checked on the descriptor anyway. O_NONBLOCK
    // keeps a planted FIFO from blocking.
    let folder = cvt(unsafe {
        libc::openat(
            runtime.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    })
    .map_err(|e| link_or(e, Off::NotAFolder, "open the lease folder"))?;
    // SAFETY: `folder` was just opened and is owned by nothing else.
    let folder = unsafe { OwnedFd::from_raw_fd(folder) };
    check_folder(&folder, uid)?;

    let name = CString::new(SLOTS).map_err(|_| Off::Failed("name the lease file"))?;
    // SAFETY: as above; the result is checked. O_NONBLOCK keeps a planted FIFO from
    // blocking; it is refused below.
    let slots = cvt(unsafe {
        libc::openat(
            folder.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR
                | libc::O_CREAT
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | libc::O_NOCTTY
                | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    })
    .map_err(|e| link_or(e, Off::NotAFile, "open the lease file"))?;
    // SAFETY: `slots` was just opened and is owned by nothing else.
    let slots = unsafe { OwnedFd::from_raw_fd(slots) };
    check_file(&slots, uid)?;
    Ok(Slots(slots))
}

/// A folder of the lease: the user `uid`'s own, closed to everyone else.
fn check_folder(folder: &OwnedFd, uid: libc::uid_t) -> Result<(), Off> {
    let stat = fstat(folder)?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(Off::NotAFolder);
    }
    if stat.st_uid != uid {
        return Err(Off::NotOwned);
    }
    if stat.st_mode & 0o077 != 0 {
        return Err(Off::OpenToOthers);
    }
    Ok(())
}

fn fstat(fd: &OwnedFd) -> Result<libc::stat, Off> {
    // SAFETY: a zeroed stat is valid for the kernel to fill.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fills `stat` from a descriptor this process owns.
    cvt(unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) })
        .map_err(|_| Off::Failed("read the lease folder"))?;
    Ok(stat)
}

/// What a failed `openat` with `O_NOFOLLOW` means: a symbolic link (`ELOOP`), the wrong
/// kind of entry (`wrong`), or a failure of `step`.
fn link_or(error: io::Error, wrong: Off, step: &'static str) -> Off {
    match error.raw_os_error() {
        Some(libc::ELOOP) => Off::Link,
        Some(libc::ENOTDIR) | Some(libc::EISDIR) => wrong,
        _ => Off::Failed(step),
    }
}

/// Whether the folder `folder` is within one of `paths`, or one of them within it: either
/// way a job that may open that path could open the lease file. Both are canonical.
pub(crate) fn reaches(folder: &Path, paths: &[&Path]) -> bool {
    paths
        .iter()
        .any(|path| folder.starts_with(path) || path.starts_with(folder))
}

impl Slots {
    /// Claims `cap` CPUs of `ranked` (best first): the lease, or `None` when every layer
    /// is taken. The claims of a lease that came out short are dropped with the file.
    #[cfg(test)]
    pub(crate) fn lease(self, ranked: &[usize], cap: usize) -> io::Result<Option<Lease>> {
        self.lease_by(ranked, cap, claim)
    }

    /// [`Slots::lease`] with the claim of one slot given: `claim(fd, layer, cpu)`.
    pub(crate) fn lease_by(
        self,
        ranked: &[usize],
        cap: usize,
        mut claim: impl FnMut(libc::c_int, u64, usize) -> io::Result<bool>,
    ) -> io::Result<Option<Lease>> {
        let fd = self.0.as_raw_fd();
        let cpus = pick(ranked, cap, |layer, cpu| claim(fd, layer, cpu))?;
        Ok(cpus.map(|cpus| Lease {
            _slots: self.0,
            cpus,
        }))
    }
}

/// Claims byte `layer × 1024 + cpu` of the file behind `fd`: true when this description
/// now holds it, false when another one does. Never waits.
pub(crate) fn claim(fd: libc::c_int, layer: u64, cpu: usize) -> io::Result<bool> {
    // SAFETY: a zeroed flock is valid; l_pid must be 0 for an open file description lock.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock.l_start = (layer * LAYER_STRIDE + cpu as u64) as libc::off_t;
    lock.l_len = 1;
    // SAFETY: passes a valid flock for a descriptor the caller owns.
    if unsafe { libc::fcntl(fd, libc::F_OFD_SETLK, &lock) } == 0 {
        return Ok(true);
    }
    match io::Error::last_os_error() {
        e if matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EACCES)) => Ok(false),
        e => Err(e),
    }
}

/// The CPUs a lease takes, in ascending order: layer by layer, each CPU of `ranked` (best
/// first) whose slot `claim` gets, until `cap` are held; `None` when fewer than `cap`
/// could be had in all [`LAYERS`]. A CPU is never taken twice. With nothing held this is
/// the first `cap` CPUs of the ranking, as without leases.
pub(crate) fn pick(
    ranked: &[usize],
    cap: usize,
    mut claim: impl FnMut(u64, usize) -> io::Result<bool>,
) -> io::Result<Option<Vec<usize>>> {
    let mut chosen: Vec<usize> = Vec::with_capacity(cap);
    'layers: for layer in 0..LAYERS {
        for &cpu in ranked {
            if chosen.len() == cap {
                break 'layers;
            }
            if (cpu as u64) < LAYER_STRIDE && !chosen.contains(&cpu) && claim(layer, cpu)? {
                chosen.push(cpu);
            }
        }
    }
    if cap == 0 || chosen.len() < cap {
        return Ok(None);
    }
    chosen.sort_unstable();
    Ok(Some(chosen))
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::collections::HashSet;
    use std::os::unix::fs::PermissionsExt;

    /// The CPUs `pick` takes against a fixed table of held slots `(layer, cpu)`.
    pub(crate) fn pick_against(
        ranked: &[usize],
        cap: usize,
        held: &HashSet<(u64, usize)>,
    ) -> Option<Vec<usize>> {
        pick(ranked, cap, |layer, cpu| Ok(!held.contains(&(layer, cpu)))).unwrap()
    }

    /// WSL's ranking of 32 CPUs (siblings 2k and 2k+1): every even CPU, then every odd one.
    fn wsl_ranked() -> Vec<usize> {
        (0..32).step_by(2).chain((1..32).step_by(2)).collect()
    }

    #[test]
    fn lease_prefers_first_threads_then_siblings_then_the_least_claimed() {
        let ranked = wsl_ranked();
        let held = |slots: &[(u64, usize)]| slots.iter().copied().collect::<HashSet<_>>();
        assert_eq!(pick_against(&ranked, 4, &held(&[])), Some(vec![0, 2, 4, 6]));
        // A first job holds 0, 2, 4, 6: the next takes the next four first threads.
        assert_eq!(
            pick_against(&ranked, 4, &held(&[(0, 0), (0, 2), (0, 4), (0, 6)])),
            Some(vec![8, 10, 12, 14])
        );
        // Every first thread is claimed: the siblings.
        let firsts: Vec<(u64, usize)> = (0..32).step_by(2).map(|cpu| (0, cpu)).collect();
        assert_eq!(
            pick_against(&ranked, 4, &held(&firsts)),
            Some(vec![1, 3, 5, 7])
        );
        // Every CPU is claimed once: second claims, best ranked first.
        let mut all: Vec<(u64, usize)> = (0..32).map(|cpu| (0, cpu)).collect();
        assert_eq!(
            pick_against(&ranked, 4, &held(&all)),
            Some(vec![0, 2, 4, 6])
        );
        // ... skipping one already claimed twice.
        all.push((1, 0));
        assert_eq!(
            pick_against(&ranked, 4, &held(&all)),
            Some(vec![2, 4, 6, 8])
        );
        // A free slot in a lower layer is taken before a higher layer is scanned.
        let mut gap = all.clone();
        gap.retain(|slot| *slot != (0, 31));
        assert_eq!(
            pick_against(&ranked, 4, &held(&gap)),
            Some(vec![2, 4, 6, 31])
        );
    }

    #[test]
    fn a_lease_has_exactly_cap_cpus_or_is_none() {
        let ranked = wsl_ranked();
        // Every slot of every layer held but three: no lease, never three CPUs.
        let mut held: HashSet<(u64, usize)> = (0..LAYERS)
            .flat_map(|layer| (0..32).map(move |cpu| (layer, cpu)))
            .collect();
        for slot in [(7, 3), (7, 9), (5, 20)] {
            held.remove(&slot);
        }
        assert_eq!(pick_against(&ranked, 4, &held), None);
        assert_eq!(pick_against(&ranked, 3, &held), Some(vec![3, 9, 20]));
        // A CPU free in several layers is still taken once.
        let one_cpu: HashSet<(u64, usize)> = (0..LAYERS)
            .flat_map(|layer| (1..32).map(move |cpu| (layer, cpu)))
            .collect();
        assert_eq!(pick_against(&ranked, 2, &one_cpu), None);
        assert_eq!(pick_against(&ranked, 1, &one_cpu), Some(vec![0]));
        // Whatever is held, a lease has cap CPUs, all different.
        for cap in 1..=8 {
            for skip in 0..64 {
                let held: HashSet<(u64, usize)> = (0..LAYERS)
                    .flat_map(|layer| (0..32).map(move |cpu| (layer, cpu)))
                    .filter(|(layer, cpu)| (*layer as usize * 32 + cpu) % 64 != skip)
                    .collect();
                if let Some(cpus) = pick_against(&ranked, cap, &held) {
                    let distinct: HashSet<usize> = cpus.iter().copied().collect();
                    assert_eq!((cpus.len(), distinct.len()), (cap, cap));
                }
            }
        }
        assert_eq!(pick_against(&ranked, 0, &HashSet::new()), None);
    }

    #[test]
    fn the_runtime_folder_is_xdg_runtime_dir_then_run_user() {
        assert_eq!(
            candidates(Some(OsStr::new("/run/user/1000")), 1000),
            [
                PathBuf::from("/run/user/1000"),
                PathBuf::from("/run/user/1000")
            ]
        );
        assert_eq!(
            candidates(Some(OsStr::new("/somewhere/else")), 7),
            [
                PathBuf::from("/somewhere/else"),
                PathBuf::from("/run/user/7")
            ]
        );
        // A relative or missing variable: only /run/user/<uid>.
        assert_eq!(
            candidates(Some(OsStr::new("relative")), 7),
            [PathBuf::from("/run/user/7")]
        );
        assert_eq!(candidates(None, 7), [PathBuf::from("/run/user/7")]);
    }

    #[test]
    fn a_folder_within_or_around_a_reachable_path_is_within_reach() {
        let folder = Path::new("/run/user/1000/hotend-cpus");
        let reach = |paths: &[&str]| -> bool {
            let paths: Vec<&Path> = paths.iter().map(Path::new).collect();
            reaches(folder, &paths)
        };
        assert!(reach(&["/run/user/1000"]));
        assert!(reach(&["/run"]));
        assert!(reach(&["/run/user/1000/hotend-cpus"]));
        assert!(reach(&["/run/user/1000/hotend-cpus/slots"]));
        assert!(!reach(&["/run/user/1000/other", "/usr", "/run/user/100"]));
        assert!(!reach(&["/run/user/1000/hotend-cpus2"]));
        assert!(!reach(&[]));
    }

    /// A runtime folder of the tests' own: a fresh 0700 folder under TMPDIR.
    pub(crate) fn runtime_folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn uid() -> libc::uid_t {
        // SAFETY: getuid cannot fail.
        unsafe { libc::getuid() }
    }

    fn open_one(dir: &Path) -> Result<Slots, Off> {
        open(&[dir.to_path_buf()], uid(), &[])
    }

    /// What `take` gives once `free` holds of it, taken again (each miss dropped first) until
    /// it does or five seconds have passed; then the last one, for the caller's assertion to
    /// refuse. A dropped lease is free once the last copy of its descriptor is closed, and a
    /// process another thread of this test binary forks holds a copy until it execs or
    /// exits. Every test that expects dropped claims back waits through this.
    pub(crate) fn once_free<T>(mut take: impl FnMut() -> T, free: impl Fn(&T) -> bool) -> T {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let taken = take();
            if free(&taken) || std::time::Instant::now() >= until {
                return taken;
            }
            drop(taken);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A lease of four CPUs, once it is `want` (see [`once_free`]).
    fn lease_once_free(dir: &Path, ranked: &[usize], want: &[usize]) -> Lease {
        once_free(
            || open_one(dir).unwrap().lease(ranked, 4).unwrap().unwrap(),
            |lease| lease.cpus == want,
        )
    }

    /// A forked child that waits on a pipe before its exec, holding a copy of every
    /// descriptor. It is let go on every path, an assertion that fails first included, and
    /// it goes on by itself if the parent's end closes, so no child is left holding them.
    struct HeldChild {
        pid: libc::pid_t,
        go: Option<OwnedFd>,
    }

    impl HeldChild {
        fn fork() -> Self {
            let mut ends = [0; 2];
            // SAFETY: makes a pipe into a valid array of two descriptors.
            cvt(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) }).unwrap();
            // SAFETY: both ends were just made and are owned here only.
            let (wait_end, go_end) =
                unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
            let program = CString::new("/bin/true").unwrap();
            let argv = [program.as_ptr(), std::ptr::null()];
            // SAFETY: the child calls only close, read, execv and _exit, which are safe
            // after a fork.
            let pid = cvt(unsafe { libc::fork() }).unwrap();
            if pid == 0 {
                let mut byte = 0u8;
                // SAFETY: closes its copy of the parent's end (so a parent that is gone ends
                // the wait), reads one byte into a valid buffer, then replaces or ends this
                // process.
                unsafe {
                    libc::close(go_end.as_raw_fd());
                    libc::read(wait_end.as_raw_fd(), (&raw mut byte).cast(), 1);
                    libc::execv(program.as_ptr(), argv.as_ptr());
                    libc::_exit(127);
                }
            }
            drop(wait_end);
            Self {
                pid,
                go: Some(go_end),
            }
        }

        /// Lets the child go on to its exec and waits for it; its wait status.
        fn release(&mut self) -> i32 {
            if let Some(go) = self.go.take() {
                // SAFETY: writes one byte from a valid buffer to a pipe this process owns.
                unsafe { libc::write(go.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
            }
            let mut status = 0;
            // SAFETY: waits for this process's own child.
            unsafe { libc::waitpid(self.pid, &raw mut status, 0) };
            status
        }
    }

    impl Drop for HeldChild {
        fn drop(&mut self) {
            if self.go.is_some() {
                self.release();
            }
        }
    }

    #[test]
    fn two_leases_are_disjoint_and_a_closed_one_is_free_again() {
        let runtime = runtime_folder();
        let ranked = wsl_ranked();
        let first = open_one(runtime.path())
            .unwrap()
            .lease(&ranked, 4)
            .unwrap()
            .unwrap();
        assert_eq!(first.cpus, [0, 2, 4, 6]);
        let second = open_one(runtime.path())
            .unwrap()
            .lease(&ranked, 4)
            .unwrap()
            .unwrap();
        assert_eq!(second.cpus, [8, 10, 12, 14]);
        drop(first);
        // Free again once no forked process holds a copy of its descriptor.
        let third = lease_once_free(runtime.path(), &ranked, &[0, 2, 4, 6]);
        assert_eq!(third.cpus, [0, 2, 4, 6]);
        // The folder and the file as the launcher made them.
        let folder = runtime.path().join(FOLDER);
        let mode = |path: &Path| {
            std::fs::symlink_metadata(path)
                .unwrap()
                .permissions()
                .mode()
        };
        assert_eq!(mode(&folder) & 0o777, 0o700);
        assert_eq!(mode(&folder.join(SLOTS)) & 0o777, 0o600);
        drop((second, third));
    }

    #[test]
    fn a_dropped_lease_stays_claimed_while_a_forked_process_holds_its_descriptor() {
        let runtime = runtime_folder();
        let ranked = wsl_ranked();
        let first = open_one(runtime.path())
            .unwrap()
            .lease(&ranked, 4)
            .unwrap()
            .unwrap();
        assert_eq!(first.cpus, [0, 2, 4, 6]);
        // The child holds a copy of every descriptor, the lease's too, until its exec.
        let mut child = HeldChild::fork();
        drop(first);
        // The child still holds the description: its CPUs are not free.
        let second = open_one(runtime.path())
            .unwrap()
            .lease(&ranked, 4)
            .unwrap()
            .unwrap();
        assert_eq!(second.cpus, [8, 10, 12, 14]);
        // Let the child go on to its exec, which closes its copy.
        let status = child.release();
        assert!(
            libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
            "{status}"
        );
        let third = lease_once_free(runtime.path(), &ranked, &[0, 2, 4, 6]);
        assert_eq!(third.cpus, [0, 2, 4, 6]);
        drop((second, third));
    }

    #[test]
    fn the_lease_file_is_closed_at_exec() {
        let runtime = runtime_folder();
        let lease = open_one(runtime.path())
            .unwrap()
            .lease(&wsl_ranked(), 2)
            .unwrap()
            .unwrap();
        // SAFETY: reads the flags of a descriptor this process owns.
        let flags = unsafe { libc::fcntl(lease._slots.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "{flags}");
    }

    #[test]
    fn a_missing_runtime_folder_falls_back_to_the_next_and_then_to_none() {
        let runtime = runtime_folder();
        let missing = runtime.path().join("missing");
        assert_eq!(
            open(std::slice::from_ref(&missing), uid(), &[]).err(),
            Some(Off::NoRuntimeFolder)
        );
        assert!(open(&[missing, runtime.path().to_path_buf()], uid(), &[]).is_ok());
        assert_eq!(open(&[], uid(), &[]).err(), Some(Off::NoRuntimeFolder));
    }

    #[test]
    fn a_linked_lease_folder_is_not_used_and_its_target_is_untouched() {
        let runtime = runtime_folder();
        let target = runtime_folder();
        std::os::unix::fs::symlink(target.path(), runtime.path().join(FOLDER)).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::Link));
        assert!(std::fs::read_dir(target.path()).unwrap().next().is_none());
    }

    #[test]
    fn a_linked_lease_file_is_not_used_and_its_target_is_untouched() {
        let runtime = runtime_folder();
        let folder = runtime.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let target = runtime.path().join("elsewhere");
        std::os::unix::fs::symlink(&target, folder.join(SLOTS)).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::Link));
        assert!(!target.exists());
    }

    #[test]
    fn a_lease_folder_open_to_others_is_not_used() {
        let runtime = runtime_folder();
        let folder = runtime.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::OpenToOthers));
        assert!(!folder.join(SLOTS).exists());
        // A runtime folder open to others is not used either.
        let open_runtime = runtime_folder();
        std::fs::set_permissions(open_runtime.path(), std::fs::Permissions::from_mode(0o750))
            .unwrap();
        assert_eq!(open_one(open_runtime.path()).err(), Some(Off::OpenToOthers));
        assert!(!open_runtime.path().join(FOLDER).exists());
    }

    #[test]
    fn a_lease_file_that_is_not_a_regular_file_or_has_two_names_is_not_used() {
        let runtime = runtime_folder();
        let folder = runtime.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fifo = CString::new(folder.join(SLOTS).as_os_str().as_bytes()).unwrap();
        // SAFETY: creates a FIFO by a valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(open_one(runtime.path()).err(), Some(Off::NotAFile));
        std::fs::remove_file(folder.join(SLOTS)).unwrap();
        std::fs::create_dir(folder.join(SLOTS)).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::NotAFile));
        std::fs::remove_dir(folder.join(SLOTS)).unwrap();
        // A second name: someone else's view of the same file.
        std::fs::write(folder.join(SLOTS), "").unwrap();
        std::fs::hard_link(folder.join(SLOTS), runtime.path().join("other-name")).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::MoreThanOneName));
        std::fs::remove_file(runtime.path().join("other-name")).unwrap();
        assert!(open_one(runtime.path()).is_ok());
    }

    #[test]
    fn a_lease_folder_of_another_user_is_not_used() {
        if uid() != 0 {
            eprintln!("SKIPPED: only root can give a folder to another user");
            return;
        }
        let runtime = runtime_folder();
        let folder = runtime.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::chown(&folder, Some(65534), Some(65534)).unwrap();
        assert_eq!(open_one(runtime.path()).err(), Some(Off::NotOwned));
    }

    #[test]
    fn a_lease_folder_the_job_could_open_is_not_used() {
        let runtime = runtime_folder();
        let real = std::fs::canonicalize(runtime.path()).unwrap();
        assert_eq!(
            open(std::slice::from_ref(&real), uid(), &[real.as_path()]).err(),
            Some(Off::WithinReach)
        );
        // Refused before anything was made.
        assert!(!real.join(FOLDER).exists());
        let slots = real.join(FOLDER).join(SLOTS);
        assert_eq!(
            open(std::slice::from_ref(&real), uid(), &[slots.as_path()]).err(),
            Some(Off::WithinReach)
        );
        assert!(!real.join(FOLDER).exists());
        // No other folder is tried then: the policy stands in the way, not the folder.
        let other = runtime_folder();
        assert_eq!(
            open(
                &[real.clone(), other.path().to_path_buf()],
                uid(),
                &[real.as_path()]
            )
            .err(),
            Some(Off::WithinReach)
        );
        assert!(!other.path().join(FOLDER).exists());
        let elsewhere = real.join("elsewhere");
        assert!(open(std::slice::from_ref(&real), uid(), &[elsewhere.as_path()]).is_ok());
    }

    #[test]
    fn the_state_creates_nothing_and_names_a_bad_folder() {
        let runtime = runtime_folder();
        assert_eq!(state(&[runtime.path().to_path_buf()], uid()), Ok(()));
        assert!(!runtime.path().join(FOLDER).exists());
        // With the folder and the file as a lease leaves them.
        let lease = open_one(runtime.path())
            .unwrap()
            .lease(&wsl_ranked(), 2)
            .unwrap()
            .unwrap();
        assert_eq!(state(&[runtime.path().to_path_buf()], uid()), Ok(()));
        drop(lease);
        let linked = runtime_folder();
        let target = runtime_folder();
        std::os::unix::fs::symlink(target.path(), linked.path().join(FOLDER)).unwrap();
        assert_eq!(state(&[linked.path().to_path_buf()], uid()), Err(Off::Link));
        let missing = runtime.path().join("missing");
        assert_eq!(state(&[missing], uid()), Err(Off::NoRuntimeFolder));
    }
}
