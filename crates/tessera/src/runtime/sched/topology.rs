//! CPU discovery and frame placement.
/// Probe the set of *online* logical CPUs from `sched_getaffinity`.
pub(super) fn detect_online_cpus() -> Option<Vec<usize>> {
    #[cfg(target_os = "linux")]
    {
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::cpu_set_t>();
        if unsafe { libc::sched_getaffinity(0, size, &mut set) } != 0 {
            return None;
        }
        let max = CPU_SETSIZE;
        let cpus = (0..max)
            .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
            .collect::<Vec<_>>();
        if cpus.is_empty() { None } else { Some(cpus) }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ();
        None
    }
}

#[cfg(target_os = "linux")]
pub(super) const CPU_SETSIZE: usize = libc::CPU_SETSIZE as usize;

/// Query the hardware capacity score for a logical CPU on Linux.
///
/// 1. Reads `/sys/devices/system/cpu/cpu{cpu}/cpu_capacity` (EAS/heterogeneous capacity,
///    where P-cores are 1024, standard E-cores ~741, and low-power SoC E-cores ~294).
/// 2. If unavailable, reads `/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq`.
/// 3. Returns 1000 as neutral baseline when sysfs attributes are absent.
#[cfg(target_os = "linux")]
fn query_cpu_score(cpu: usize) -> u64 {
    let capacity_path = format!("/sys/devices/system/cpu/cpu{cpu}/cpu_capacity");
    if let Ok(content) = std::fs::read_to_string(capacity_path)
        && let Ok(cap) = content.trim().parse::<u64>()
    {
        return cap;
    }
    let freq_path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq");
    if let Ok(content) = std::fs::read_to_string(freq_path)
        && let Ok(freq) = content.trim().parse::<u64>()
    {
        return freq;
    }
    1000
}

#[cfg(not(target_os = "linux"))]
fn query_cpu_score(_cpu: usize) -> u64 {
    1000
}

/// Avoid CPU 0 when possible and prefer the highest reported capacity.
/// The affinity mask is in ascending order, so ties favor the lowest index.
pub(super) fn preferred_frame_cpu(available: &[usize]) -> usize {
    select_frame_cpu(available, query_cpu_score)
}

fn select_frame_cpu(available: &[usize], score_cpu: impl Fn(usize) -> u64) -> usize {
    available
        .iter()
        .copied()
        .filter(|&cpu| cpu != 0)
        .max_by_key(|&cpu| (score_cpu(cpu), std::cmp::Reverse(cpu)))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_prefers_capacity_then_lowest_nonzero_index() {
        let scores = [120, 50, 100, 100, 20];
        assert_eq!(select_frame_cpu(&[0, 1, 2, 3, 4], |cpu| scores[cpu]), 2);
    }
}
