//! Local CAD capacity. The worker receives a number, never access to the
//! host's settings. Read headroom again when planning the next job or spare.

use std::path::Path;

const MIB: u64 = 1024 * 1024;
const RESERVE_MB: u64 = 2048;
const NORMAL_SECONDS: u64 = 15 * 60;
const SERIAL_SECONDS: u64 = 30 * 60;
/// Largest engine deadline. Four CPUs for this long fit the sandbox's CPU cap.
pub(crate) const MAX_SECONDS: u64 = 6 * 3600;

fn cgroup_headroom(root: &Path, membership: &str) -> Option<u64> {
    // On cgroup v2 MemAvailable can still describe the entire host. A parent
    // slice can also be tighter than the container's immediate cgroup.
    let group = membership.lines().find_map(|s| s.strip_prefix("0::/"))?;
    let mut path = root.to_owned();
    for component in Path::new(group).components() {
        let std::path::Component::Normal(name) = component else {
            return None;
        };
        path.push(name);
    }
    let mut least = None;
    loop {
        let read = |name| {
            std::fs::read_to_string(path.join(name))
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        };
        if let (Some(limit), Some(used)) = (read("memory.max"), read("memory.current")) {
            let free = limit.saturating_sub(used) / MIB;
            least = Some(least.map_or(free, |old: u64| old.min(free)));
        }
        if path == root || !path.pop() {
            break;
        }
    }
    least
}

pub(crate) fn available_mb() -> Option<u64> {
    let host = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|info| {
            let line = info.lines().find_map(|s| s.strip_prefix("MemAvailable:"))?;
            Some(line.split_whitespace().next()?.parse::<u64>().ok()? / 1024)
        });
    let group = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|s| cgroup_headroom(Path::new("/sys/fs/cgroup"), &s));
    host.into_iter().chain(group).min()
}

fn capacity(cpus: usize, free_mb: Option<u64>) -> usize {
    let worker = hotend_sandbox::Profile::Engine.default_limits();
    // Keep the existing ceiling on large hosts. Even on a small machine one
    // job can try, with its usual hard memory limit and cancellation path.
    if cpus as u64 >= 2 * worker.cpus
        && free_mb.is_none_or(|mb| mb >= 2 * worker.memory_mb + RESERVE_MB)
    {
        2
    } else {
        1
    }
}

pub(crate) fn slots() -> usize {
    capacity(
        std::thread::available_parallelism().map_or(1, usize::from),
        available_mb(),
    )
}

fn budget(slots: usize, requested: Option<&str>) -> u64 {
    let automatic = if slots == 1 {
        SERIAL_SECONDS
    } else {
        NORMAL_SECONDS
    };
    requested
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&seconds| seconds > 0)
        .map_or(automatic, |seconds| seconds.min(MAX_SECONDS))
}

pub(crate) fn geometry_seconds() -> u64 {
    budget(
        slots(),
        std::env::var("HOTEND_GEOMETRY_SECONDS").ok().as_deref(),
    )
}

/// A model can require a build, several measurements and a revision. Keep a
/// final backstop for the whole conversation, including stalled tool calls.
pub(crate) fn run_seconds() -> u64 {
    (2 * 3600).max(2 * geometry_seconds())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn small_hosts_serialize_and_get_longer_jobs() {
        for (cpus, mb, jobs, seconds) in [
            (32, Some(10_240), 2, 900),
            (8, None, 2, 900),
            (7, Some(32_768), 1, 1800),
            (2, None, 1, 1800),
            (16, Some(10_239), 1, 1800),
            (1, Some(0), 1, 1800),
        ] {
            assert_eq!(capacity(cpus, mb), jobs);
            assert_eq!(budget(jobs, None), seconds);
        }
    }

    #[test]
    fn explicit_deadlines_are_bounded() {
        assert_eq!(budget(1, Some(" 75 ")), 75);
        assert_eq!(budget(2, Some("7200")), 7200);
        assert_eq!(budget(2, Some("9999999")), MAX_SECONDS);
        for invalid in ["0", "-1", "3.5", "", "disabled"] {
            assert_eq!(budget(1, Some(invalid)), 1800);
        }
    }

    #[test]
    fn memory_is_limited_by_the_tightest_container_or_parent() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        let child = root.join("job");
        std::fs::create_dir(&child).unwrap();
        let headroom = || cgroup_headroom(root, "0::/job\n");
        assert_eq!(headroom(), None);
        std::fs::write(root.join("memory.max"), (6 * MIB).to_string()).unwrap();
        std::fs::write(root.join("memory.current"), MIB.to_string()).unwrap();
        std::fs::write(child.join("memory.max"), "max\n").unwrap();
        std::fs::write(child.join("memory.current"), "0\n").unwrap();
        assert_eq!(headroom(), Some(5));
        std::fs::write(child.join("memory.max"), (9 * MIB).to_string()).unwrap();
        assert_eq!(headroom(), Some(5));
        std::fs::write(child.join("memory.current"), (10 * MIB).to_string()).unwrap();
        assert_eq!(headroom(), Some(0));
        assert_eq!(cgroup_headroom(root, "0::/../foo"), None);
    }
}
