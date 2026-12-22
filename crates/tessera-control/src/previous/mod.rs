//! Historical diagnostics. No socket, current process counters or raw journal output.
mod history;
mod journal;
#[cfg(test)]
mod tests;

use crate::CliError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const UNIT: &str = "tessera.service";
const START: &str = "7d4958e842da4a758f6c1cdc7b36dcc5";
const STARTED: &str = "39f53479d3a045ac8e11786248231fbf";
const STOP: &str = "9d1aaa27d60140bd96365438aad20286";

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}
fn time(row: &Value) -> Option<u64> {
    field(row, "__MONOTONIC_TIMESTAMP").parse().ok()
}
fn target(row: &Value) -> &str {
    field(row, "USER_INVOCATION_ID")
}
fn manager(row: &Value) -> bool {
    field(row, "USER_UNIT") == UNIT && field(row, "_COMM") == "systemd"
}
fn process(row: &Value) -> bool {
    field(row, "_SYSTEMD_USER_UNIT") == UNIT && field(row, "_COMM") == "tessera"
}
#[derive(Default, Serialize)]
struct Termination {
    signal: Option<String>,
    exit_status: Option<u32>,
    unit_result: Option<String>,
}
#[derive(Default, Serialize)]
struct Report {
    boot_id: String,
    invocation_id: String,
    pid: Option<u32>,
    start_us: u64,
    end_us: u64,
    exit_unix_us: Option<u64>,
    termination: Termination,
    cause: &'static str,
    confidence: &'static str,
    evidence: BTreeMap<&'static str, u64>,
    hypotheses: Vec<Hypothesis>,
    observations: BTreeSet<&'static str>,
    missing_evidence: BTreeSet<&'static str>,
    sources: BTreeMap<&'static str, &'static str>,
    watchdog: Option<Limits>,
    last_stall_us: Option<u64>,
    #[serde(skip)]
    stall_unix_us: Option<u64>,
    samples: Vec<history::Sample>,
    #[serde(skip)]
    group: String,
    start_ticks: Option<u64>,
    #[serde(skip)]
    restart: Option<u64>,
}

#[derive(Serialize)]
struct Hypothesis {
    cause: &'static str,
    confidence: &'static str,
}

#[derive(Default, Serialize)]
struct Limits {
    soft_us: u64,
    hard_us: u64,
    inherited_soft_us: Option<u64>,
    inherited_hard_us: Option<u64>,
}

fn watchdog(msg: &str) -> Option<Limits> {
    fn limit(msg: &str, key: &str) -> Option<u64> {
        let value = msg.split_once(key)?.1.split([',', ')', ' ']).next()?;
        if let Some(ms) = value.strip_suffix("ms") {
            ms.parse::<u64>().ok()?.checked_mul(1000)
        } else {
            value.strip_suffix("us")?.parse().ok()
        }
    }
    Some(Limits {
        soft_us: limit(msg, "(soft=")?,
        hard_us: limit(msg, "hard=")?,
        inherited_soft_us: limit(msg, "inherited_soft="),
        inherited_hard_us: limit(msg, "inherited_hard="),
    })
}

// Walk in journal monotonic order. A second start without a stop makes
// anonymous terminal events ambiguous until the manager disambiguates them.
fn select(boot: &str, rows: &[Value]) -> Result<Report, &'static str> {
    let mut events: Vec<_> = rows
        .iter()
        .filter(|r| field(r, "_BOOT_ID") == boot && time(r).is_some())
        .collect();
    events.sort_by_key(|r| time(r));
    let mut open = BTreeMap::<String, u64>::new();
    let mut closed = BTreeSet::new();
    let mut selected: Result<Report, _> = Err("no_completed_invocation");
    let mut anonymous = None;
    for r in &events {
        let Some(t) = time(r) else {
            continue;
        };
        if process(r) {
            let id = field(r, "_SYSTEMD_INVOCATION_ID");
            if closed.contains(id) {
                continue;
            }
            if !id.is_empty() && !open.contains_key(id) {
                open.insert(id.into(), anonymous.take().unwrap_or(t));
            }
            continue;
        }
        if !manager(r) {
            continue;
        }
        let id = target(r);
        let kind = field(r, "MESSAGE_ID");
        if matches!(kind, START | STARTED) {
            if let Ok(prev) = &mut selected {
                prev.restart.get_or_insert(t);
            }
            if id.is_empty() {
                if kind == START || open.is_empty() {
                    anonymous = Some(t);
                }
            } else {
                open.entry(id.into())
                    .or_insert(anonymous.take().unwrap_or(t));
            }
            continue;
        }
        let message = field(r, "MESSAGE");
        let main = message.starts_with("tessera.service: Main process exited");
        let result = field(r, "UNIT_RESULT");
        if !main && result.is_empty() && kind != STOP {
            continue;
        }
        if let Ok(prev) = &mut selected
            && prev.restart.is_none()
            && (id.is_empty() || id == prev.invocation_id)
            && !main
            && open.is_empty()
            && anonymous.is_none()
        {
            if !result.is_empty() {
                prev.termination.unit_result = Some(result.into());
            }
            continue;
        }
        if closed.contains(id) {
            // A late stop for an earlier lifetime must not replace a newer exit.
            continue;
        }
        let matched = if id.is_empty() {
            if open.len() != 1 || anonymous.is_some() {
                selected = Err("ambiguous_invocation");
                continue;
            }
            let Some(only) = open.keys().next() else {
                selected = Err("ambiguous_invocation");
                continue;
            };
            only.clone()
        } else {
            id.to_owned()
        };
        let Some(start) = open.remove(&matched) else {
            selected = Err("missing_invocation_start");
            continue;
        };
        closed.insert(matched.clone());
        if start >= t {
            selected = Err("ambiguous_invocation");
            continue;
        }
        let mut term = Termination::default();
        if main {
            let status = field(r, "EXIT_STATUS").parse::<u32>().ok().or_else(|| {
                message
                    .split_once("status=")?
                    .1
                    .split('/')
                    .next()?
                    .parse()
                    .ok()
            });
            let code = field(r, "EXIT_CODE");
            let code = if code.is_empty() {
                message
                    .split_once("code=")
                    .and_then(|(_, rest)| rest.split(',').next())
                    .unwrap_or_default()
            } else {
                code
            };
            match code {
                "killed" | "dumped" => {
                    term.signal = status.map(|s| match s {
                        9 => "SIGKILL".into(),
                        11 => "SIGSEGV".into(),
                        15 => "SIGTERM".into(),
                        6 => "SIGABRT".into(),
                        _ => format!("signal {s}"),
                    })
                }
                "exited" => term.exit_status = status,
                _ => {}
            }
        }
        if !result.is_empty() {
            term.unit_result = Some(result.into());
        } else if kind == STOP {
            term.unit_result = Some("stopped".into());
        }
        selected = Ok(Report {
            boot_id: boot.into(),
            invocation_id: matched,
            start_us: start,
            end_us: t,
            exit_unix_us: field(r, "__REALTIME_TIMESTAMP").parse().ok(),
            termination: term,
            ..Default::default()
        });
    }
    let mut report = selected?;
    if report.termination.signal.is_none()
        && report.termination.exit_status.is_none()
        && report.termination.unit_result.as_deref() != Some("stopped")
    {
        report.missing_evidence.insert("main_exit_status");
    }
    let mut identities = BTreeSet::new();
    let mut starts = BTreeSet::new();
    for r in events {
        let Some(t) = time(r) else {
            continue;
        };
        if !process(r)
            || field(r, "_SYSTEMD_INVOCATION_ID") != report.invocation_id
            || !(report.start_us..=report.end_us).contains(&t)
        {
            continue;
        }
        let Ok(pid) = field(r, "_PID").parse::<u32>() else {
            continue;
        };
        identities.insert(pid);
        if let Ok(start) = field(r, "PROCESS_START_TICKS").parse::<u64>() {
            starts.insert(start);
        }
        let group = field(r, "_SYSTEMD_CGROUP");
        if group.split('/').any(|v| v == UNIT) {
            report.group = group.into();
        }
        let msg = field(r, "MESSAGE");
        if msg.contains("installed RLIMIT_RTTIME watchdog") {
            report.watchdog = watchdog(msg);
        }
        if msg.contains("SIGXCPU failed to demote") {
            report.observations.insert("sigxcpu_demotion_failed");
        }
        if msg.contains("SIGXCPU demoted") {
            report.observations.insert("sigxcpu_demoted");
        }
        if msg.contains("frame render/presentation took") {
            report.last_stall_us = Some(t);
            report.stall_unix_us = field(r, "__REALTIME_TIMESTAMP").parse().ok();
        }
    }
    if identities.len() == 1 && starts.len() <= 1 {
        report.pid = identities.first().copied();
        report.start_ticks = starts.first().copied();
    } else {
        report.missing_evidence.insert("unique_process_identity");
        report.group.clear();
        report.watchdog = None;
        report.observations.clear();
        report.last_stall_us = None;
        report.stall_unix_us = None;
    }
    Ok(report)
}

#[derive(Deserialize)]
struct Evidence {
    boot_id: String,
    invocation_id: String,
    pid: u32,
    start_ticks: Option<u64>,
    signal_us: Option<u64>,
    signal: Option<u32>,
    sender_pid: Option<u32>,
    sender_comm: Option<String>,
    realtime_hard_limit: Option<bool>,
    host_pressure_window_us: Option<[u64; 2]>,
}

// Only accept a task explicitly named on the same driver line. A device-wide
// reset elsewhere on the host cannot identify this session.
fn observe_gpu(report: &mut Report, rows: &[Value]) {
    let (Some(pid), Some(stall)) = (report.pid, report.last_stall_us) else {
        return;
    };
    let task = format!("tessera [{pid}]");
    for r in rows {
        let Some(t) = time(r) else { continue };
        if field(r, "_BOOT_ID") != report.boot_id
            || field(r, "_TRANSPORT") != "kernel"
            || !(report.start_us..=report.end_us).contains(&t)
            || t.abs_diff(stall) > 5_000_000
        {
            continue;
        }
        let msg = field(r, "MESSAGE");
        if !msg
            .split_once(&task)
            .is_some_and(|(prefix, _)| prefix.ends_with(' '))
        {
            continue;
        }
        if msg.contains("GPU reset") {
            report.observations.insert("gpu_reset_near_stall");
        }
        if msg.contains("ring ") && msg.contains(" timeout") {
            report.observations.insert("driver_timeout_near_stall");
        }
    }
}

fn classify(report: &mut Report, rows: &[Value], extra: Option<&Evidence>) {
    report.confidence = "unknown";
    report.cause = "unknown";
    let mut causes = BTreeSet::new();
    observe_gpu(report, rows);
    let near = |t: u64| {
        (report.start_us.max(report.end_us.saturating_sub(5_000_000))..=report.end_us).contains(&t)
    };
    if let Some(e) = extra.filter(|e| {
        e.boot_id == report.boot_id
            && e.invocation_id == report.invocation_id
            && Some(e.pid) == report.pid
            && !report.missing_evidence.contains("process_start_mismatch")
            && !matches!((e.start_ticks, report.start_ticks), (Some(a), Some(b)) if a != b)
    }) {
        report.sources.insert("supplement", "matched");
        if let Some([lo, hi]) = e.host_pressure_window_us
            && lo <= report.end_us
            && report.restart.is_some_and(|t| t <= hi)
        {
            report
                .observations
                .insert("host_pressure_window_spans_restart");
        }
        if report.termination.signal.as_deref() == Some("SIGKILL")
            && e.signal == Some(9)
            && let Some(at) = e.signal_us.filter(|t| near(*t))
        {
            if e.realtime_hard_limit == Some(true) {
                report.evidence.insert("hard_limit_trace", at);
                causes.insert("realtime_limit");
            }
            if e.sender_pid.is_some_and(|p| p > 0) {
                report.evidence.insert("sender_trace", at);
                causes.insert(match e.sender_comm.as_deref() {
                    Some("systemd-oomd" | "earlyoom" | "oomd") => "userspace_oom",
                    _ => "external_signal",
                });
            }
        }
    } else if extra.is_some() {
        report.missing_evidence.insert("supplement_identity");
    }
    if report.termination.signal.as_deref() != Some("SIGKILL") {
        return;
    }
    for r in rows {
        if field(r, "_BOOT_ID") != report.boot_id {
            continue;
        }
        let Some(t) = time(r).filter(|&t| near(t)) else {
            continue;
        };
        if matches!((field(r,"PROCESS_START_TICKS").parse::<u64>().ok(),report.start_ticks),(Some(a),Some(b)) if a!=b)
        {
            continue;
        }
        let msg = field(r, "MESSAGE");
        if field(r, "_TRANSPORT") == "kernel" {
            if let Some((prefix, victim)) = msg.split_once("Killed process ")
                && let Some(pid) = report.pid
                && victim.starts_with(&format!("{pid} (tessera)"))
            {
                if prefix.ends_with("Memory cgroup out of memory: ") {
                    report.evidence.insert("memcg_victim", t);
                    causes.insert("cgroup_oom");
                } else if prefix.ends_with("Out of memory: ") {
                    report.evidence.insert("kernel_victim", t);
                    causes.insert("kernel_oom");
                }
            }
        } else if field(r, "_SYSTEMD_UNIT") == "systemd-oomd.service"
            && let Some(rest) = msg.strip_prefix("Killed ")
            && let Some((group, _)) = rest.split_once(" due to ")
            && group.starts_with('/')
            && group != "/"
            && (report.group == group
                || report
                    .group
                    .strip_prefix(group)
                    .is_some_and(|tail| tail.starts_with('/')))
        {
            report.evidence.insert("oomd_group_kill", t);
            causes.insert("userspace_oom");
        }
    }
    if causes.len() == 1
        && let Some(cause) = causes.pop_first()
    {
        report.cause = cause;
        report.confidence = "confirmed";
    } else {
        report.cause = "unknown_sigkill";
        report.missing_evidence.insert("signal_origin");
        if causes.len() > 1 {
            report.observations.insert("conflicting_sources");
        } else if report.watchdog.is_some()
            && report.observations.contains("sigxcpu_demotion_failed")
            && !report.observations.contains("sigxcpu_demoted")
        {
            report.hypotheses.push(Hypothesis {
                cause: "realtime_limit",
                confidence: "suspected",
            });
        }
    }
}

fn boot_id() -> Result<String, CliError> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|id| id.trim().replace('-', ""))
        .map_err(|e| CliError::Io(e.to_string()))
}

pub(super) fn previous(json: bool, path: Option<&std::path::Path>) -> Result<String, CliError> {
    let extra = if let Some(path) = path {
        use std::io::Read;
        let file = std::fs::File::open(path).map_err(|e| CliError::Fs(e.to_string()))?;
        let mut bytes = Vec::new();
        file.take(8193)
            .read_to_end(&mut bytes)
            .map_err(|e| CliError::Fs(e.to_string()))?;
        if bytes.len() > 8192 {
            return Err(CliError::Io("evidence exceeds 8 KiB".into()));
        }
        let extra = serde_json::from_slice(&bytes).map_err(|e| CliError::Io(e.to_string()))?;
        Some(extra)
    } else {
        None
    };
    let r = journal::collect(&boot_id()?, extra.as_ref());
    render(&r, json)
}
pub(super) fn record() -> Result<String, CliError> {
    history::record(boot_id()?)
}

fn render(r: &Report, json: bool) -> Result<String, CliError> {
    if json {
        if r.invocation_id.is_empty() {
            let gap = serde_json::json!({"boot_id":r.boot_id,"invocation_id":null,"missing_evidence":r.missing_evidence,"sources":r.sources,"cause":"unknown","confidence":"unknown"});
            return Ok(gap.to_string());
        }
        return serde_json::to_string_pretty(r).map_err(|e| CliError::Io(e.to_string()));
    }
    let mut out = format!("Boot {}\n", r.boot_id);
    if r.invocation_id.is_empty() {
        out.push_str("No uniquely identified completed invocation\n");
    } else {
        out.push_str(&format!(
            "{} invocation {} | PID {} | monotonic {}..{} µs\n",
            UNIT,
            r.invocation_id,
            r.pid.map_or("unknown".into(), |p| p.to_string()),
            r.start_us,
            r.end_us
        ));
        out.push_str(&format!(
            "Termination {} | result {} | cause {} ({})\n",
            r.termination
                .signal
                .clone()
                .or_else(|| r.termination.exit_status.map(|s| format!("exit {s}")))
                .unwrap_or("unrecorded".into()),
            r.termination.unit_result.as_deref().unwrap_or("unknown"),
            r.cause,
            r.confidence
        ));
        if let Some(t) = r.last_stall_us {
            out.push_str(&format!("Last frame warning at {t} µs\n"));
        }
        if let Some(w) = &r.watchdog {
            if let (Some(soft), Some(hard)) = (w.inherited_soft_us, w.inherited_hard_us) {
                out.push_str(&format!("Inherited RTTIME soft/hard {soft}/{hard} µs\n"));
            }
            out.push_str(&format!(
                "RTTIME soft/hard {}/{} µs\n",
                w.soft_us, w.hard_us
            ));
        }
        for s in &r.samples {
            out.push_str(&format!("{} µs {}\n", s.at_us, s.host.pressure_line()));
        }
    }
    for (k, v) in &r.sources {
        out.push_str(&format!("{k}: {v}\n"));
    }
    for (kind, t) in &r.evidence {
        out.push_str(&format!("Evidence: {kind} at {t} µs\n"));
    }
    for h in &r.hypotheses {
        out.push_str(&format!("Hypothesis: {} ({})\n", h.cause, h.confidence));
    }
    for v in &r.observations {
        out.push_str(&format!("Observed: {v}\n"));
    }
    for v in &r.missing_evidence {
        out.push_str(&format!("Missing: {v}\n"));
    }
    Ok(out)
}
