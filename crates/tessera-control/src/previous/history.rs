//! Opt-in, single-invocation ring owned by the external diagnostic client.
use super::*;
use crate::sys_metrics::{self, HostMetricsSampler, HostMetricsSnapshot};
use rustix::time::{ClockId, clock_gettime};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const SLOTS: u64 = 300;
const MAX: u64 = 8192;
#[derive(Serialize, Deserialize)]
pub(super) struct Sample {
    boot_id: String,
    invocation_id: String,
    pid: u32,
    pub at_us: u64,
    pub host: HostMetricsSnapshot,
}
fn root() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))?;
    Some(state.join("tessera/session-pressure"))
}
fn validate(dir: &Path) -> io::Result<()> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != fs::metadata("/proc/self")?.uid()
    {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(())
}
fn save(dir: &Path, s: &Sample) -> io::Result<()> {
    let bytes = serde_json::to_vec(s)?;
    if bytes.len() > MAX as usize {
        return Err(io::Error::other("oversize sample"));
    }
    let tmp = dir.join(".pending");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    fs::rename(tmp, dir.join((s.at_us / 1_000_000 % SLOTS).to_string()))
}
fn read(path: &Path) -> Option<Sample> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}
fn scan(dir: &Path, r: &mut Report) -> io::Result<()> {
    validate(dir)?;
    let mut ticks = r.start_ticks;
    for i in 0..SLOTS {
        let path = dir.join(i.to_string());
        if !path.exists() {
            continue;
        }
        let Some(s) = read(&path) else {
            r.missing_evidence.insert("damaged_sample");
            continue;
        };
        if s.boot_id != r.boot_id
            || s.invocation_id != r.invocation_id
            || Some(s.pid) != r.pid
            || !(r.start_us..=r.end_us).contains(&s.at_us)
        {
            continue;
        }
        let Some(start) = s.host.start_ticks else {
            continue;
        };
        if *ticks.get_or_insert(start) != start {
            r.missing_evidence.insert("process_start_mismatch");
            r.samples.clear();
            return Ok(());
        }
        r.samples.push(s);
    }
    r.start_ticks = ticks;
    r.samples.sort_by_key(|s| s.at_us);
    if let Some(stall) = r.last_stall_us
        && r.samples.iter().any(|s| {
            s.at_us.abs_diff(stall) <= 1_000_000
                && s.host
                    .pressure
                    .as_ref()
                    .and_then(|p| p.memory.as_ref())
                    .and_then(|m| m.full_avg10)
                    .is_some_and(|v| v > 0.0)
        })
    {
        r.observations.insert("host_memory_full_avg10_near_stall");
    }
    Ok(())
}
pub(super) fn load(r: &mut Report) {
    let status = match root().map(|dir| scan(&dir, r)) {
        Some(Ok(())) if r.samples.is_empty() => "zero",
        Some(Ok(())) => "available",
        Some(Err(e)) if e.kind() == io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "unavailable",
    };
    r.sources.insert("history", status);
}
fn unit() -> Option<(u32, String)> {
    let output = std::process::Command::new("systemctl")
        .args([
            "--user",
            "show",
            UNIT,
            "-p",
            "MainPID",
            "-p",
            "InvocationID",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let pid = text
        .lines()
        .find_map(|l| l.strip_prefix("MainPID="))?
        .parse()
        .ok()?;
    let id = text.lines().find_map(|l| l.strip_prefix("InvocationID="))?;
    (pid != 0 && id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| (pid, id.to_owned()))
}
pub(super) fn record(boot_id: String) -> Result<String, CliError> {
    let unavailable = || CliError::Io("no stable running tessera.service invocation".into());
    let (pid, invocation_id) = unit().ok_or_else(unavailable)?;
    let start = sys_metrics::start_ticks(pid).ok_or_else(unavailable)?;
    if unit() != Some((pid, invocation_id.clone())) {
        return Err(unavailable());
    }
    let dir = root().ok_or_else(|| CliError::Fs("state directory unavailable".into()))?;
    let fs_error = |e: io::Error| CliError::Fs(e.to_string());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(fs_error)?;
    validate(&dir).map_err(fs_error)?;
    let lock = fs::File::open(&dir).map_err(fs_error)?;
    lock.try_lock().map_err(|e| CliError::Fs(e.to_string()))?;
    let mut sampler = HostMetricsSampler::new();
    loop {
        let host = sampler.sample(pid);
        if host.start_ticks != Some(start) || sys_metrics::start_ticks(pid) != Some(start) {
            break;
        }
        let now = clock_gettime(ClockId::Monotonic);
        let at_us = now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000;
        save(
            &dir,
            &Sample {
                boot_id: boot_id.clone(),
                invocation_id: invocation_id.clone(),
                pid,
                at_us,
                host,
            },
        )
        .map_err(fs_error)?;
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pressure_near_stall_does_not_turn_a_stop_into_a_kill() {
        let dir = std::env::temp_dir().join(format!("tessera-stall-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let sample: Sample = serde_json::from_value(serde_json::json!({
            "boot_id":"b","invocation_id":"a","pid":4,"at_us":1_200_000,
            "host":{"start_ticks":123,"pressure":{"memory":{"full_avg10":4.2}}}
        }))
        .unwrap();
        save(&dir, &sample).unwrap();
        let mut report = Report {
            boot_id: "b".into(),
            invocation_id: "a".into(),
            pid: Some(4),
            last_stall_us: Some(1_100_000),
            end_us: 2_000_000,
            termination: Termination {
                unit_result: Some("stopped".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        scan(&dir, &mut report).unwrap();
        classify(&mut report, &[], None);
        assert!(
            report
                .observations
                .contains("host_memory_full_avg10_near_stall")
        );
        assert_eq!(report.cause, "unknown");
        assert!(report.termination.signal.is_none());
        let mut reused = Report {
            boot_id: "b".into(),
            invocation_id: "a".into(),
            pid: Some(4),
            start_ticks: Some(999),
            end_us: 2_000_000,
            ..Default::default()
        };
        scan(&dir, &mut reused).unwrap();
        assert!(reused.samples.is_empty());
        assert!(reused.missing_evidence.contains("process_start_mismatch"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ring_is_private_bounded_and_tolerates_damage() {
        let dir = std::env::temp_dir().join(format!("tessera-history-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let mut s = Sample {
            boot_id: "b".into(),
            invocation_id: "a".into(),
            pid: 3,
            at_us: 0,
            host: HostMetricsSnapshot {
                start_ticks: Some(22),
                ..Default::default()
            },
        };
        for n in 0..SLOTS + 5 {
            s.at_us = n * 1_000_000;
            save(&dir, &s).unwrap();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), SLOTS as usize);
        assert_eq!(dir.join("0").metadata().unwrap().mode() & 0o777, 0o600);
        fs::write(dir.join("0"), "{").unwrap();
        let mut r = Report {
            boot_id: "b".into(),
            invocation_id: "a".into(),
            pid: Some(3),
            end_us: u64::MAX,
            ..Default::default()
        };
        scan(&dir, &mut r).unwrap();
        assert_eq!(r.samples.len(), 299);
        assert_eq!(r.samples[0].at_us, 5_000_000);
        fs::remove_dir_all(dir).unwrap();
    }
}
