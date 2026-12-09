//! Which CPUs a job is offered ([`crate::Limits::cpus`]).
//!
//! The mask is a hint for the size of the job's thread pools, for a library that sizes its
//! pool from it (measured: manifold3d's oneTBB starts 31 workers on 32 CPUs and 3 under a
//! 4-CPU mask; OpenCascade's own pool counts the machine's CPUs and is not narrowed), and a
//! courtesy to the rest of the machine. It is NOT a limit: the
//! job may widen it again with `sched_setaffinity`, and then only reaches its CPU-time
//! limit sooner. No seccomp rule touches it.
//!
//! The choice is made in the launcher, before the fork, by the pure function [`choose`];
//! the child only applies it. The order is: one thread per core before any second thread
//! of a core; then the highest maximum frequency; then the lowest CPU number. Where the
//! launcher can hold a lease ([`super::lease`]), it takes the best-ranked CPUs no other
//! job holds instead, so jobs started together are offered different CPUs ([`job_cpus`]).

/// What `/sys` says about one CPU, as far as it can be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CpuFacts {
    /// `cpufreq/cpuinfo_max_freq`, in kHz.
    pub max_freq_khz: Option<u64>,
    /// The physical core: `topology/physical_package_id` and `topology/core_id`.
    pub core: Option<(u64, u64)>,
}

/// The CPUs, in ascending order, to start a job on, given the CPUs the launcher may use
/// (`allowed`), the cap and what is known of each CPU. `None` leaves the mask alone: the cap
/// is 0, or `allowed` holds no more CPUs than the cap.
///
/// Order: one thread per core before any second thread of a core; then the highest maximum
/// frequency; then the lowest CPU number. A CPU whose core is unknown counts as a first
/// thread, one whose frequency is unknown as the slowest; so when `/sys` gives nothing the
/// lowest-numbered CPUs are taken.
pub(crate) fn choose(
    allowed: &[usize],
    cap: u64,
    facts: impl Fn(usize) -> CpuFacts,
) -> Option<Vec<usize>> {
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    if cap == 0 || allowed.len() <= cap {
        return None;
    }
    let ranked = ranked(allowed, facts);
    if ranked.len() <= cap {
        return None;
    }
    let mut chosen: Vec<usize> = ranked.into_iter().take(cap).collect();
    chosen.sort_unstable();
    Some(chosen)
}

/// Every CPU of `allowed`, once, in the order [`choose`] takes them.
pub(crate) fn ranked(allowed: &[usize], facts: impl Fn(usize) -> CpuFacts) -> Vec<usize> {
    let mut cpus: Vec<usize> = allowed.to_vec();
    cpus.sort_unstable();
    cpus.dedup();
    let known: Vec<(usize, CpuFacts)> = cpus.iter().map(|cpu| (*cpu, facts(*cpu))).collect();
    let mut ranked: Vec<(usize, u64, usize)> = known
        .iter()
        .map(|(cpu, fact)| {
            // How many allowed CPUs of the same core come before this one.
            let sibling = fact.core.map_or(0, |core| {
                known
                    .iter()
                    .filter(|(other, theirs)| other < cpu && theirs.core == Some(core))
                    .count()
            });
            (sibling, fact.max_freq_khz.unwrap_or(0), *cpu)
        })
        .collect();
    ranked.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    ranked.into_iter().map(|(_, _, cpu)| cpu).collect()
}

/// What `/sys/devices/system/cpu/cpu<n>` says of `cpu`; whatever cannot be read is `None`.
pub(crate) fn read_facts(cpu: usize) -> CpuFacts {
    let base = format!("/sys/devices/system/cpu/cpu{cpu}");
    let number = |path: &str| -> Option<u64> {
        std::fs::read_to_string(format!("{base}/{path}"))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    CpuFacts {
        max_freq_khz: number("cpufreq/cpuinfo_max_freq"),
        core: number("topology/core_id")
            .map(|core| (number("topology/physical_package_id").unwrap_or(0), core)),
    }
}

/// The CPUs the calling process may run on, or `None` when they cannot be read.
pub(crate) fn allowed() -> Option<Vec<usize>> {
    // SAFETY: a zeroed cpu_set_t is a valid empty set.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel fills a set of the size given.
    let result =
        unsafe { libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) };
    if result != 0 {
        return None;
    }
    let cpus: Vec<usize> = (0..libc::CPU_SETSIZE as usize)
        // SAFETY: CPU_ISSET reads a bit within the set's size.
        .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
        .collect();
    (!cpus.is_empty()).then_some(cpus)
}

/// The mask for a job with the cap `cap`, from this machine's `/sys`, and the lease that
/// holds its CPUs for as long as it lives (`super::lease`). `reach` are the paths the job
/// may open. `None` for the mask leaves the launcher's own mask to the job. Without a lease
/// (no usable lease folder, every layer taken, or any error on the way) the job gets the
/// mask it would get without leases; nothing here fails a job or waits.
pub(crate) fn job_cpus(
    cap: u64,
    reach: &[&std::path::Path],
) -> (Option<libc::cpu_set_t>, Option<super::lease::Lease>) {
    let Some(allowed) = allowed() else {
        return (None, None);
    };
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    let decided = decide(
        &allowed,
        cap,
        read_facts,
        || {
            super::lease::open(
                &super::lease::candidates(runtime.as_deref(), uid),
                uid,
                reach,
            )
        },
        super::lease::claim,
    );
    match decided {
        None => (None, None),
        Some((cpus, lease)) => (Some(set_of(&cpus)), lease),
    }
}

/// The CPUs for a job and its lease: those of a lease when one can be had from the file
/// `open` gives (claiming each slot with `claim`), else those of [`choose`] with no lease.
/// `None` where [`choose`] leaves the mask alone.
fn decide(
    allowed: &[usize],
    cap: u64,
    facts: impl Fn(usize) -> CpuFacts + Copy,
    open: impl FnOnce() -> Result<super::lease::Slots, super::lease::Off>,
    claim: impl FnMut(libc::c_int, u64, usize) -> std::io::Result<bool>,
) -> Option<(Vec<usize>, Option<super::lease::Lease>)> {
    let chosen = choose(allowed, cap, facts)?;
    let wanted = chosen.len();
    let lease = open()
        .ok()
        .and_then(|slots| slots.lease_by(&ranked(allowed, facts), wanted, claim).ok())
        .flatten();
    Some(match lease {
        Some(lease) => (lease.cpus.clone(), Some(lease)),
        None => (chosen, None),
    })
}

fn set_of(cpus: &[usize]) -> libc::cpu_set_t {
    // SAFETY: a zeroed cpu_set_t is a valid empty set.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    for cpu in cpus {
        // SAFETY: `cpu` came from a set of this size.
        unsafe { libc::CPU_SET(*cpu, &mut set) };
    }
    set
}

/// Starts the calling process (and what it starts) on `set`. A courtesy: when the kernel
/// refuses it, the job runs on the mask it inherited.
pub(crate) fn apply(set: &libc::cpu_set_t) {
    // SAFETY: passes a valid set of the size given.
    let _ = unsafe { libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), set) };
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A 14900K as bare-metal Linux shows it: eight P-cores with two threads each (CPUs
    /// 0-15, siblings 2k and 2k+1, core ids 0, 4, ..., 28), two of them favoured at 6.0 GHz
    /// (cores 16 and 20: CPUs 8-11), the others at 5.7 GHz, and sixteen E-cores at 4.4 GHz
    /// (CPUs 16-31, one thread each).
    fn i9_14900k(cpu: usize) -> CpuFacts {
        if cpu < 16 {
            let core = (cpu / 2) as u64;
            CpuFacts {
                max_freq_khz: Some(if core == 4 || core == 5 {
                    6_000_000
                } else {
                    5_700_000
                }),
                core: Some((0, core * 4)),
            }
        } else {
            CpuFacts {
                max_freq_khz: Some(4_400_000),
                core: Some((0, 32 + (cpu - 16) as u64)),
            }
        }
    }

    /// A plain eight-core with two threads per core, siblings n and n+8, all at one speed.
    fn plain_8_core(cpu: usize) -> CpuFacts {
        CpuFacts {
            max_freq_khz: Some(4_200_000),
            core: Some((0, (cpu % 8) as u64)),
        }
    }

    /// WSL on that machine: no cpufreq, sixteen cores of two threads (siblings 2k, 2k+1).
    fn wsl(cpu: usize) -> CpuFacts {
        CpuFacts {
            max_freq_khz: None,
            core: Some((0, (cpu / 2) as u64)),
        }
    }

    fn all(count: usize) -> Vec<usize> {
        (0..count).collect()
    }

    #[test]
    fn a_14900k_gives_four_physical_cores_the_fastest_first() {
        // The two favoured cores' first threads, then the two lowest 5.7 GHz ones.
        assert_eq!(choose(&all(32), 4, i9_14900k), Some(vec![0, 2, 8, 10]));
        // The order that puts frequency before the thread of a core would take both threads
        // of the two favoured cores: two physical cores for four CPUs. Not chosen.
        let mut frequency_first: Vec<usize> = all(32);
        frequency_first.sort_by_key(|cpu| {
            let fact = i9_14900k(*cpu);
            (std::cmp::Reverse(fact.max_freq_khz), *cpu % 2, *cpu)
        });
        frequency_first.truncate(4);
        assert_eq!(frequency_first, [8, 10, 9, 11]);
        assert_ne!(choose(&all(32), 4, i9_14900k), Some(vec![8, 9, 10, 11]));
        // Every P-core's first thread before any E-core, every E-core before any second
        // thread.
        assert_eq!(
            choose(&all(32), 12, i9_14900k),
            Some(vec![0, 2, 4, 6, 8, 10, 12, 14, 16, 17, 18, 19])
        );
        assert_eq!(
            choose(&all(32), 26, i9_14900k).unwrap(),
            [0, 2, 4, 6, 8, 9, 10, 11, 12, 14]
                .into_iter()
                .chain(16..32)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_plain_eight_core_gives_one_thread_of_each_core() {
        assert_eq!(choose(&all(16), 4, plain_8_core), Some(vec![0, 1, 2, 3]));
        assert_eq!(
            choose(&all(16), 10, plain_8_core),
            Some(vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9])
        );
    }

    /// Any error on the way to a lease, from opening the lease file or from a claim, gives
    /// the job the CPUs it would get without leases, and no lease.
    #[test]
    fn an_error_on_the_way_to_a_lease_gives_the_choice_without_leases() {
        use super::super::lease::{self, Off};
        let runtime = lease::tests::runtime_folder();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let dirs = [runtime.path().to_path_buf()];
        let open = || lease::open(&dirs, uid, &[]);
        let failed =
            || -> std::io::Result<bool> { Err(std::io::Error::from_raw_os_error(libc::EIO)) };
        let without = Some(vec![0, 2, 4, 6]);
        let cpus = |decided: Option<(Vec<usize>, Option<lease::Lease>)>| {
            decided.map(|(cpus, lease)| (cpus, lease.is_some()))
        };
        assert_eq!(
            cpus(decide(
                &all(32),
                4,
                wsl,
                || Err(Off::Failed("open")),
                lease::claim
            )),
            without.clone().map(|cpus| (cpus, false))
        );
        assert_eq!(
            cpus(decide(&all(32), 4, wsl, open, |_, _, _| failed())),
            without.clone().map(|cpus| (cpus, false))
        );
        // An error after some claims were taken: those are dropped with the file.
        let mut taken = 0;
        let decided = decide(&all(32), 4, wsl, open, |fd, layer, cpu| {
            taken += 1;
            if taken > 2 {
                failed()
            } else {
                lease::claim(fd, layer, cpu)
            }
        });
        assert_eq!(cpus(decided), without.clone().map(|cpus| (cpus, false)));
        // Without errors: a lease, the next free CPUs beside one already held. The claims
        // dropped just above are free once no forked process holds a copy of their file.
        let held = lease::tests::once_free(
            || decide(&all(32), 4, wsl, open, lease::claim).unwrap(),
            |held| held.0 == [0, 2, 4, 6],
        );
        assert_eq!((held.0.clone(), held.1.is_some()), (vec![0, 2, 4, 6], true));
        let next = decide(&all(32), 4, wsl, open, lease::claim).unwrap();
        assert_eq!((next.0, next.1.is_some()), (vec![8, 10, 12, 14], true));
        // Where the mask is left alone, it stays alone.
        assert!(decide(&all(4), 4, wsl, open, lease::claim).is_none());
    }

    /// With no claim held, a lease takes exactly the CPUs the choice without leases takes.
    #[test]
    fn a_lease_with_nothing_held_is_the_choice_without_leases() {
        let nothing = std::collections::HashSet::new();
        type Facts<'a> = &'a dyn Fn(usize) -> CpuFacts;
        let masks: [(Facts<'_>, Vec<usize>); 5] = [
            (&i9_14900k, all(32)),
            (&plain_8_core, all(16)),
            (&wsl, all(32)),
            (&|_| CpuFacts::default(), vec![13, 3, 9, 5, 11, 7]),
            (&wsl, vec![1, 2, 3, 4, 5, 30, 31]),
        ];
        for (facts, mask) in masks {
            for cap in 1..mask.len() {
                let leased =
                    super::super::lease::tests::pick_against(&ranked(&mask, facts), cap, &nothing);
                assert_eq!(leased, choose(&mask, cap as u64, facts), "{mask:?} {cap}");
            }
        }
    }

    #[test]
    fn wsl_without_cpufreq_gives_one_thread_of_each_core() {
        assert_eq!(choose(&all(32), 4, wsl), Some(vec![0, 2, 4, 6]));
    }

    #[test]
    fn unreadable_sys_gives_the_lowest_numbered_cpus_of_the_mask() {
        let mask = [13, 3, 9, 5, 11, 7];
        assert_eq!(
            choose(&mask, 4, |_| CpuFacts::default()),
            Some(vec![3, 5, 7, 9])
        );
    }

    #[test]
    fn a_mask_no_larger_than_the_cap_or_a_cap_of_0_is_left_alone() {
        assert_eq!(choose(&[0, 1], 4, i9_14900k), None);
        assert_eq!(choose(&[0, 1, 2, 3], 4, i9_14900k), None);
        assert_eq!(choose(&all(32), 0, i9_14900k), None);
        // Only the allowed CPUs count as siblings: with CPU 0 not allowed, CPU 1 is the
        // first thread of its core.
        assert_eq!(choose(&[1, 2, 3, 4, 5], 2, wsl), Some(vec![1, 2]));
    }

    #[test]
    fn the_choice_is_the_same_whatever_the_order_of_the_mask() {
        let mut mask = all(32);
        mask.reverse();
        assert_eq!(choose(&mask, 4, i9_14900k), choose(&all(32), 4, i9_14900k));
    }

    #[test]
    fn this_machine_gives_a_mask_within_its_own() {
        let own = allowed().unwrap();
        let chosen = choose(&own, 2, read_facts);
        match chosen {
            None => assert!(own.len() <= 2),
            Some(chosen) => {
                assert_eq!(chosen.len(), 2);
                assert!(chosen.iter().all(|cpu| own.contains(cpu)));
            }
        }
    }
}
