use serde::{Deserialize, Serialize};
use std::{fs, os::unix::fs::MetadataExt, path::Path, time::Instant};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Psi {
    pub some_avg10: Option<f64>,
    pub full_avg10: Option<f64>,
    pub some_total_us: Option<u64>,
    pub full_total_us: Option<u64>,
}
fn psi(s: &str) -> Psi {
    let mut out = Psi::default();
    for line in s.lines() {
        let mut parts = line.split_whitespace();
        let (avg, total) = match parts.next() {
            Some("some") => (&mut out.some_avg10, &mut out.some_total_us),
            Some("full") => (&mut out.full_avg10, &mut out.full_total_us),
            _ => continue,
        };
        for part in parts {
            if let Some(v) = part.strip_prefix("avg10=") {
                *avg = v.parse().ok();
            }
            if let Some(v) = part.strip_prefix("total=") {
                *total = v.parse().ok();
            }
        }
    }
    out
}
fn counter(s: &str, key: &str) -> Option<u64> {
    s.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        if parts.next()? != key {
            return None;
        }
        parts.next()?.parse().ok()
    })
}
fn delta(now: Option<u64>, old: Option<u64>) -> Option<u64> {
    now?.checked_sub(old?)
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Events {
    pub high: Option<u64>,
    pub oom: Option<u64>,
    pub oom_kill: Option<u64>,
    pub oom_group_kill: Option<u64>,
}
impl Events {
    fn parse(s: &str) -> Self {
        Self {
            high: counter(s, "high"),
            oom: counter(s, "oom"),
            oom_kill: counter(s, "oom_kill"),
            oom_group_kill: counter(s, "oom_group_kill"),
        }
    }
    fn change(&self, old: &Self) -> Self {
        Self {
            high: delta(self.high, old.high),
            oom: delta(self.oom, old.oom),
            oom_kill: delta(self.oom_kill, old.oom_kill),
            oom_group_kill: delta(self.oom_group_kill, old.oom_group_kill),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cgroup {
    pub inode: u64,
    pub current_bytes: Option<u64>,
    pub swap_current_bytes: Option<u64>,
    pub pressure: Option<Psi>,
    pub hierarchical: Option<Events>,
    pub local: Option<Events>,
    pub hierarchical_delta: Option<Events>,
    pub local_delta: Option<Events>,
    pub pgscan: Option<u64>,
    pub pgsteal: Option<u64>,
    pub throttled_us: Option<u64>,
    pub pgscan_delta: Option<u64>,
    pub pgsteal_delta: Option<u64>,
    pub throttled_delta_us: Option<u64>,
}
fn service_path(text: &str) -> Option<&Path> {
    let path = Path::new(text.lines().find_map(|l| l.strip_prefix("0::/"))?);
    path.ancestors().find(|p| {
        p.ends_with("tessera.service")
            && p.components()
                .all(|v| matches!(v, std::path::Component::Normal(_)))
    })
}
fn service(pid: u32) -> Option<Cgroup> {
    let membership = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let dir = Path::new("/sys/fs/cgroup").join(service_path(&membership)?);
    let inode = dir.metadata().ok()?.ino();
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let reclaim = read("memory.stat").unwrap_or_default();
    let cg = Cgroup {
        pgscan: counter(&reclaim, "pgscan"),
        pgsteal: counter(&reclaim, "pgsteal"),
        throttled_us: read("cpu.stat").and_then(|s| counter(&s, "throttled_usec")),
        inode,
        current_bytes: read("memory.current").and_then(|s| s.trim().parse().ok()),
        swap_current_bytes: read("memory.swap.current").and_then(|s| s.trim().parse().ok()),
        pressure: read("memory.pressure").map(|s| psi(&s)),
        hierarchical: read("memory.events").map(|s| Events::parse(&s)),
        local: read("memory.events.local").map(|s| Events::parse(&s)),
        ..Default::default()
    };
    if inode != dir.metadata().ok()?.ino() {
        return None;
    }
    Some(cg)
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pressure {
    pub memory: Option<Psi>,
    pub swap_in_pages_per_s: Option<f64>,
    pub swap_out_pages_per_s: Option<f64>,
    pub oom_kill_delta: Option<u64>,
    pub major_faults_delta: Option<u64>,
    pub service: Option<Cgroup>,
    pub rttime_soft_us: Option<u64>,
    pub rttime_hard_us: Option<u64>,
}
#[derive(Debug)]
pub(super) struct Baseline {
    pub identity: Option<(u32, u64)>,
    at: Instant,
    swap_in: Option<u64>,
    swap_out: Option<u64>,
    oom: Option<u64>,
    major: Option<u64>,
    service: Option<Cgroup>,
}
impl Baseline {
    pub fn read(pid: u32, stat: Option<&str>, start: Option<u64>) -> Self {
        let vm = fs::read_to_string("/proc/vmstat").unwrap_or_default();
        Self {
            identity: start.map(|v| (pid, v)),
            at: Instant::now(),
            swap_in: counter(&vm, "pswpin"),
            swap_out: counter(&vm, "pswpout"),
            oom: counter(&vm, "oom_kill"),
            major: stat.and_then(|s| {
                s.rsplit_once(')')?
                    .1
                    .split_whitespace()
                    .nth(9)?
                    .parse()
                    .ok()
            }),
            service: start.and_then(|_| service(pid)),
        }
    }
    pub fn change(&self, prev: Option<&Self>) -> Pressure {
        let mut out = Pressure {
            service: self.service.clone(),
            ..Default::default()
        };
        if let Some(p) = prev.filter(|p| p.identity == self.identity)
            && let Some(dt) = self
                .at
                .checked_duration_since(p.at)
                .filter(|d| !d.is_zero())
        {
            let rate = |v: Option<u64>| v.map(|pages| pages as f64 / dt.as_secs_f64());
            out.swap_in_pages_per_s = rate(delta(self.swap_in, p.swap_in));
            out.swap_out_pages_per_s = rate(delta(self.swap_out, p.swap_out));
            out.oom_kill_delta = delta(self.oom, p.oom);
            if self.identity.is_some() {
                out.major_faults_delta = delta(self.major, p.major);
            }
            if let (Some(c), Some(old)) = (&mut out.service, &p.service)
                && c.inode == old.inode
            {
                c.pgscan_delta = delta(c.pgscan, old.pgscan);
                c.pgsteal_delta = delta(c.pgsteal, old.pgsteal);
                c.throttled_delta_us = delta(c.throttled_us, old.throttled_us);
                c.hierarchical_delta = c
                    .hierarchical
                    .as_ref()
                    .zip(old.hierarchical.as_ref())
                    .map(|(v, p)| v.change(p));
                c.local_delta = c
                    .local
                    .as_ref()
                    .zip(old.local.as_ref())
                    .map(|(v, p)| v.change(p));
            }
        }
        out
    }
}
pub(super) fn sample(pid: u32, base: &Baseline, old: Option<&Baseline>) -> Pressure {
    let mut out = base.change(old);
    out.memory = fs::read_to_string("/proc/pressure/memory")
        .ok()
        .map(|s| psi(&s));
    if let Ok(s) = fs::read_to_string(format!("/proc/{pid}/limits"))
        && let Some(line) = s
            .lines()
            .find_map(|l| l.strip_prefix("Max realtime timeout"))
    {
        let mut fields = line.split_whitespace();
        out.rttime_soft_us = fields.next().and_then(|v| v.parse().ok());
        out.rttime_hard_us = fields.next().and_then(|v| v.parse().ok());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_fields_and_baselines() {
        assert_eq!(
            service_path("0::/user/tessera.service/tessera-host-12"),
            Some(Path::new("user/tessera.service"))
        );
        assert_eq!(service_path("1:memory:/legacy"), None);
        let partial = psi("some total=42\nfull avg10=2.5");
        assert_eq!(partial.some_total_us, Some(42));
        assert_eq!(partial.full_avg10, Some(2.5));
        assert_eq!(partial.full_total_us, None);
        let at = Instant::now();
        let make = |n| Baseline {
            identity: Some((1, 2)),
            at: at + std::time::Duration::from_secs(n),
            swap_in: Some(n * 2),
            swap_out: None,
            oom: Some(3 - n),
            major: Some(n),
            service: Some(Cgroup {
                inode: 1,
                pgscan: Some(n * 10),
                pgsteal: Some(n * 5),
                throttled_us: Some(n * 3),
                local: Some(Events::parse(&format!("high {n}"))),
                ..Default::default()
            }),
        };
        let p = make(0);
        let mut c = make(2);
        assert_eq!(p.change(None).swap_in_pages_per_s, None);
        let diff = c.change(Some(&p));
        assert_eq!(diff.swap_in_pages_per_s, Some(2.0));
        assert_eq!(diff.swap_out_pages_per_s, None);
        assert_eq!(diff.oom_kill_delta, None);
        let service = diff.service.unwrap();
        assert_eq!(service.local_delta.unwrap().high, Some(2));
        assert_eq!(service.pgscan_delta, Some(20));
        assert_eq!(service.pgsteal_delta, Some(10));
        assert_eq!(service.throttled_delta_us, Some(6));
        c.service.as_mut().unwrap().inode = 2;
        assert!(c.change(Some(&p)).service.unwrap().local_delta.is_none());
        c.identity = Some((1, 3));
        assert_eq!(c.change(Some(&p)).major_faults_delta, None);
        let old: super::super::HostMetricsSnapshot = serde_json::from_str("{}").unwrap();
        assert!(old.pressure.is_none());
    }
}
