//! Client-side host CPU, PSI, memory, and GPU telemetry sampler.
//!
//! All `/proc` and `/sys` reads live strictly in `tessera-control` (an
//! unprivileged external process) so the realtime compositor frame thread never
//! performs filesystem I/O or touches KMS planes to observe host pressure.

mod pressure;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

/// Point-in-time host and compositor-process resource snapshot sampled outside
/// the compositor.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostMetricsSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure: Option<pressure::Pressure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compositor_swap_kib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_ticks: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_busy_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_iowait_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub psi_cpu_some_avg10: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub psi_mem_some_avg10: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub psi_io_some_avg10: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_total_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_used_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_avail_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_used_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compositor_rss_kib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compositor_vmlck_kib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_thread: Option<FrameThreadMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_freq_cur_mhz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_freq_max_mhz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_busy_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compositor_gpu_render_pct: Option<f64>,
}

/// Linux scheduling actually applied to the compositor's thread-group
/// leader, which owns the runtime event and presentation loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameThreadMetrics {
    pub policy: u32,
    pub realtime_priority: u32,
    pub nice: i32,
    pub runqueue_wait_us: Option<u64>,
    pub runqueue_wait_delta_us: Option<u64>,
}

impl FrameThreadMetrics {
    pub fn policy_name(self) -> &'static str {
        match self.policy {
            0 => "OTHER",
            1 => "FIFO",
            2 => "RR",
            3 => "BATCH",
            5 => "IDLE",
            6 => "DEADLINE",
            7 => "EXT",
            _ => "unknown",
        }
    }
}

fn parse_frame_thread(stat: &str) -> Option<(u64, FrameThreadMetrics)> {
    // A process name can contain spaces or right parentheses. The final
    // parenthesis terminates the comm field before numbered stat fields.
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace();
    let nice = fields.nth(16)?.parse().ok()?;
    let start_time = fields.nth(2)?.parse().ok()?;
    let realtime_priority = fields.nth(17)?.parse().ok()?;
    let policy = fields.next()?.parse().ok()?;
    Some((
        start_time,
        FrameThreadMetrics {
            policy,
            realtime_priority,
            nice,
            runqueue_wait_us: None,
            runqueue_wait_delta_us: None,
        },
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CpuTotals {
    total: u64,
    idle: u64,
    iowait: u64,
}

/// Stateful sampler that computes delta CPU% and delta compositor DRM render
/// engine% across successive ticks.
#[derive(Debug, Default)]
pub struct HostMetricsSampler {
    baseline: Option<pressure::Baseline>,
    prev_cpu: Option<CpuTotals>,
    prev_gpu_render: Option<(u32, Instant, RenderCounters)>,
    prev_frame_wait: Option<(u32, u64, u64)>,
}

impl HostMetricsSampler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sample current host CPU, PSI, memory, GPU frequency/busy, and
    /// compositor-process memory + DRM render engine utilization.
    pub fn sample(&mut self, compositor_pid: u32) -> HostMetricsSnapshot {
        let mut out = HostMetricsSnapshot::default();

        let stat = fs::read_to_string(format!("/proc/{compositor_pid}/stat")).ok();
        let parsed = stat.as_deref().and_then(parse_frame_thread);
        out.start_ticks = parsed.map(|v| v.0);
        let base = pressure::Baseline::read(compositor_pid, stat.as_deref(), out.start_ticks);
        if (base.identity.is_none() && compositor_pid != 0)
            || self.baseline.as_ref().and_then(|p| p.identity) != base.identity
        {
            self.prev_cpu = None;
            self.prev_frame_wait = None;
            self.prev_gpu_render = None;
        }
        let pressure = pressure::sample(compositor_pid, &base, self.baseline.as_ref());
        out.psi_mem_some_avg10 = pressure.memory.as_ref().and_then(|p| p.some_avg10);
        out.pressure = Some(pressure);
        self.baseline = Some(base);
        if let Ok(stat) = fs::read_to_string("/proc/stat")
            && let Some(curr) = parse_proc_stat_cpu(&stat)
        {
            if let Some(prev) = self.prev_cpu
                && let Some(total_delta) = curr.total.checked_sub(prev.total)
                && total_delta > 0
                && let Some(idle_delta) = curr.idle.checked_sub(prev.idle)
                && let Some(iowait_delta) = curr.iowait.checked_sub(prev.iowait)
                && let Some(busy_delta) = total_delta.checked_sub(idle_delta)
            {
                out.cpu_busy_pct = Some(round1((busy_delta as f64 * 100.0) / total_delta as f64));
                out.cpu_iowait_pct =
                    Some(round1((iowait_delta as f64 * 100.0) / total_delta as f64));
            }
            self.prev_cpu = Some(curr);
        }

        out.psi_cpu_some_avg10 = fs::read_to_string("/proc/pressure/cpu")
            .ok()
            .and_then(|s| parse_psi_some_avg10(&s));
        out.psi_io_some_avg10 = fs::read_to_string("/proc/pressure/io")
            .ok()
            .and_then(|s| parse_psi_some_avg10(&s));

        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            let mem = parse_meminfo(&meminfo);
            out.mem_total_mib = mem.total_mib;
            out.mem_used_mib = mem.used_mib;
            out.mem_avail_mib = mem.avail_mib;
            out.swap_used_mib = mem.swap_used_mib;
        }

        let previous_render = self.prev_gpu_render.take();
        if compositor_pid > 0 {
            if let Some((start_time, mut frame)) = parsed {
                if let Some(wait_ns) =
                    fs::read_to_string(format!("/proc/{compositor_pid}/schedstat"))
                        .ok()
                        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
                {
                    frame.runqueue_wait_us = Some(wait_ns / 1_000);
                    if let Some((pid, start, previous)) = self.prev_frame_wait
                        && (pid, start) == (compositor_pid, start_time)
                    {
                        frame.runqueue_wait_delta_us =
                            wait_ns.checked_sub(previous).map(|delta| delta / 1_000);
                    }
                    self.prev_frame_wait = Some((compositor_pid, start_time, wait_ns));
                }
                out.frame_thread = Some(frame);
            }
            if let Ok(status) = fs::read_to_string(format!("/proc/{compositor_pid}/status")) {
                let (rss, vmlck) = parse_proc_status_mem(&status);
                out.compositor_swap_kib =
                    status.lines().find_map(|l| parse_kib_field(l, "VmSwap:"));
                out.compositor_rss_kib = rss;
                out.compositor_vmlck_kib = vmlck;
            }
            if let Some(counters) = read_compositor_drm_render_ns(compositor_pid) {
                let now = Instant::now();
                if let Some((prev_pid, prev_at, prev)) = previous_render
                    && prev_pid == compositor_pid
                    && let Some(delta_ns) = render_delta(&prev, &counters)
                {
                    let wall_ns = now.saturating_duration_since(prev_at).as_nanos();
                    if wall_ns > 0 {
                        let pct = ((delta_ns as f64 * 100.0) / wall_ns as f64).min(100.0);
                        out.compositor_gpu_render_pct = Some(round1(pct));
                    }
                }
                self.prev_gpu_render = Some((compositor_pid, now, counters));
            }
        }

        let gpu = read_drm_gpu_sysfs(Path::new("/sys/class/drm"));
        out.gpu_freq_cur_mhz = gpu.cur_mhz;
        out.gpu_freq_max_mhz = gpu.max_mhz;
        out.gpu_busy_pct = gpu.busy_pct;

        out
    }
}

pub(super) fn start_ticks(pid: u32) -> Option<u64> {
    parse_frame_thread(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?).map(|v| v.0)
}
impl HostMetricsSnapshot {
    pub fn pressure_line(&self) -> String {
        let Some(p) = &self.pressure else {
            return String::new();
        };
        let fmt = |v: Option<u64>| v.map_or("n/a".into(), |n| n.to_string());
        let rate = |v: Option<f64>| v.map_or("n/a".into(), |n| format!("{n:.1}"));
        let cg = p.service.as_ref();
        format!(
            "memory full avg10 {}% | swap in/out {}/{} pages/s | host OOM kills Δ {} | process swap {} KiB, major faults Δ {} | service memory/swap {}/{} B",
            rate(p.memory.as_ref().and_then(|v| v.full_avg10)),
            rate(p.swap_in_pages_per_s),
            rate(p.swap_out_pages_per_s),
            fmt(p.oom_kill_delta),
            fmt(self.compositor_swap_kib),
            fmt(p.major_faults_delta),
            fmt(cg.and_then(|c| c.current_bytes)),
            fmt(cg.and_then(|c| c.swap_current_bytes))
        )
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn parse_proc_stat_cpu(text: &str) -> Option<CpuTotals> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|tok| tok.parse::<u64>().ok())
        .collect();
    if fields.len() < 4 {
        return None;
    }
    let idle = fields[3].saturating_add(fields.get(4).copied().unwrap_or(0));
    let iowait = fields.get(4).copied().unwrap_or(0);
    let total = fields.iter().copied().fold(0u64, u64::saturating_add);
    Some(CpuTotals {
        total,
        idle,
        iowait,
    })
}

fn parse_psi_some_avg10(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.starts_with("some "))?;
    for token in line.split_whitespace().skip(1) {
        if let Some(val) = token.strip_prefix("avg10=") {
            return val.parse::<f64>().ok();
        }
    }
    None
}

#[derive(Debug, Default, PartialEq, Eq)]
struct MemSummary {
    total_mib: Option<u64>,
    used_mib: Option<u64>,
    avail_mib: Option<u64>,
    swap_used_mib: Option<u64>,
}

fn parse_meminfo(text: &str) -> MemSummary {
    let mut total_kib = None;
    let mut avail_kib = None;
    let mut swap_total_kib = None;
    let mut swap_free_kib = None;

    for line in text.lines() {
        if let Some(v) = parse_kib_field(line, "MemTotal:") {
            total_kib = Some(v);
        } else if let Some(v) = parse_kib_field(line, "MemAvailable:") {
            avail_kib = Some(v);
        } else if let Some(v) = parse_kib_field(line, "SwapTotal:") {
            swap_total_kib = Some(v);
        } else if let Some(v) = parse_kib_field(line, "SwapFree:") {
            swap_free_kib = Some(v);
        }
    }

    let used_mib = match (total_kib, avail_kib) {
        (Some(t), Some(a)) => Some(t.saturating_sub(a) / 1024),
        _ => None,
    };
    let swap_used_mib = match (swap_total_kib, swap_free_kib) {
        (Some(t), Some(f)) => Some(t.saturating_sub(f) / 1024),
        _ => None,
    };
    MemSummary {
        total_mib: total_kib.map(|k| k / 1024),
        used_mib,
        avail_mib: avail_kib.map(|k| k / 1024),
        swap_used_mib,
    }
}

fn parse_proc_status_mem(text: &str) -> (Option<u64>, Option<u64>) {
    let mut rss = None;
    let mut vmlck = None;
    for line in text.lines() {
        if let Some(v) = parse_kib_field(line, "VmRSS:") {
            rss = Some(v);
        } else if let Some(v) = parse_kib_field(line, "VmLck:") {
            vmlck = Some(v);
        }
    }
    (rss, vmlck)
}

fn parse_kib_field(line: &str, prefix: &str) -> Option<u64> {
    let rest = line.strip_prefix(prefix)?;
    rest.split_whitespace().next()?.parse::<u64>().ok()
}

// DRM client IDs are device-local. Drivers without a PCI address retain
// the legacy single-device key. Unidentified clients cannot be deduplicated.
#[derive(Debug, PartialEq, Eq, Hash)]
struct DrmClient {
    device: Option<String>,
    id: u64,
}

type RenderCounters = HashMap<DrmClient, u64>;

fn parse_drm_fdinfo_render(text: &str) -> Option<(DrmClient, u64)> {
    let mut device = None;
    let mut id = None;
    let mut render_ns = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("drm-pdev:") {
            device = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("drm-client-id:") {
            id = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix("drm-engine-render:") {
            render_ns = rest.trim().strip_suffix(" ns")?.trim().parse().ok();
        }
    }
    Some((DrmClient { device, id: id? }, render_ns?))
}

// A new client's lifetime, a retired client or a reset counter cannot
// contribute a meaningful delta across this interval. Resume on the next tick.
fn render_delta(previous: &RenderCounters, current: &RenderCounters) -> Option<u64> {
    if previous.len() != current.len() {
        return None;
    }
    current.iter().try_fold(0u64, |sum, (client, &now)| {
        sum.checked_add(now.checked_sub(*previous.get(client)?)?)
    })
}

fn read_compositor_drm_render_ns(pid: u32) -> Option<RenderCounters> {
    let dir = fs::read_dir(format!("/proc/{pid}/fdinfo")).ok()?;
    let mut counters = RenderCounters::new();
    for entry in dir.flatten() {
        if let Ok(content) = fs::read_to_string(entry.path())
            && let Some((client, ns)) = parse_drm_fdinfo_render(&content)
        {
            counters.entry(client).or_insert(ns);
        }
    }
    (!counters.is_empty()).then_some(counters)
}

#[derive(Debug, Default)]
struct DrmGpuSysfs {
    cur_mhz: Option<u32>,
    max_mhz: Option<u32>,
    busy_pct: Option<f64>,
}

fn read_drm_gpu_sysfs(drm_root: &Path) -> DrmGpuSysfs {
    let mut out = DrmGpuSysfs::default();
    let Ok(entries) = fs::read_dir(drm_root) else {
        return out;
    };
    let mut cards: Vec<_> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            s.starts_with("card") && !s.contains('-')
        })
        .collect();
    cards.sort_by_key(|e| e.file_name());

    for card in cards {
        let base = card.path();
        // Intel i915 / xe GT0 frequency paths.
        let cur = read_u32(&base.join("gt/gt0/rps_cur_freq_mhz"))
            .or_else(|| read_u32(&base.join("gt_cur_freq_mhz")))
            .or_else(|| read_u32(&base.join("device/tile0/gt0/freq0/cur_freq")));
        let max = read_u32(&base.join("gt/gt0/rps_max_freq_mhz"))
            .or_else(|| read_u32(&base.join("gt_max_freq_mhz")))
            .or_else(|| read_u32(&base.join("device/tile0/gt0/freq0/max_freq")));
        // AMD amdgpu busy percentage.
        let busy = read_u32(&base.join("device/gpu_busy_percent")).map(|v| v as f64);

        if cur.is_some() || busy.is_some() {
            out.cur_mhz = cur;
            out.max_mhz = max;
            out.busy_pct = busy;
            break;
        }
    }
    out
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sched_stat_uses_numbered_fields_even_with_parentheses_in_comm() {
        let mut fields = ["0"; 39];
        fields[0] = "S";
        fields[16] = "-10";
        fields[19] = "12345";
        fields[37] = "9";
        fields[38] = "1";
        let stat = format!("37 (parent ) child) {}", fields.join(" "));
        let (start, frame) = parse_frame_thread(&stat).unwrap();
        assert_eq!(start, 12345);
        assert_eq!(frame.policy_name(), "FIFO");
        assert_eq!(frame.nice, -10);
        assert_eq!(frame.realtime_priority, 9);
    }

    #[test]
    fn parses_proc_stat_psi_meminfo_status_and_drm_fdinfo() {
        let stat = "cpu  1000 100 300 8000 600 0 0 0 0 0\ncpu0 500 50 150 4000 300 0 0 0 0 0\n";
        let cpu = parse_proc_stat_cpu(stat).unwrap();
        assert_eq!(cpu.total, 10_000);
        assert_eq!(cpu.idle, 8_600);
        assert_eq!(cpu.iowait, 600);

        let psi = "some avg10=12.34 avg60=5.67 avg300=1.23 total=999\nfull avg10=0.00\n";
        assert_eq!(parse_psi_some_avg10(psi), Some(12.34));

        let mem = "MemTotal:       32768000 kB\nMemAvailable:   24576000 kB\nSwapTotal:      16384000 kB\nSwapFree:       15360000 kB\n";
        let summary = parse_meminfo(mem);
        assert_eq!(summary.total_mib, Some(32_000));
        assert_eq!(summary.avail_mib, Some(24_000));
        assert_eq!(summary.used_mib, Some(8_000));
        assert_eq!(summary.swap_used_mib, Some(1_000));

        let status = "Name:\ttessera\nVmLck:\t  111784 kB\nVmRSS:\t  439540 kB\n";
        assert_eq!(
            parse_proc_status_mem(status),
            (Some(439_540), Some(111_784))
        );

        let fdinfo = "pos:\t0\ndrm-client-id:\t42\ndrm-engine-render:\t66738921496 ns\n";
        assert_eq!(
            parse_drm_fdinfo_render(fdinfo),
            Some((
                DrmClient {
                    device: None,
                    id: 42
                },
                66_738_921_496
            ))
        );
    }

    #[test]
    fn render_time_tracks_device_and_client_across_samples() {
        let client = |pci: &str, ns: u64| {
            parse_drm_fdinfo_render(&format!(
                "drm-pdev: {pci}\ndrm-client-id: 1\ndrm-engine-render: {ns} ns\n"
            ))
            .unwrap()
        };
        let before = RenderCounters::from([client("a", 42), client("b", 5), client("a", 42)]);
        let after = RenderCounters::from([client("a", 44), client("b", 8)]);
        assert_eq!(render_delta(&before, &after), Some(5));
        assert_eq!(render_delta(&after, &before), None);
        assert_eq!(
            render_delta(&before, &RenderCounters::from([client("a", 45)])),
            None
        );
        assert_eq!(
            render_delta(
                &before,
                &RenderCounters::from([client("a", 45), client("c", 100)])
            ),
            None
        );
        assert!(parse_drm_fdinfo_render("drm-engine-render: 15 ns").is_none());
        assert!(parse_drm_fdinfo_render("drm-client-id: 1\ndrm-engine-render: 15 ms").is_none());
    }
}
