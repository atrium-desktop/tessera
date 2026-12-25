//! One interval, one set of endpoints and one evidence contract for all clients.
use super::{Mode, Result, Session, acceptance::Evidence};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};
use tessera_protocol::{PlaneInventory, PlaneRejectionStats};
use tessera_telemetry::DiagnosisReport;

type Counters = BTreeMap<(String, String, String), u64>;
type EngineMs = BTreeMap<String, BTreeMap<String, f64>>;

fn collect(counters: &mut Counters, info: &str) {
    let fields = info
        .lines()
        .filter_map(|s| s.split_once(':'))
        .map(|(k, v)| (k, v.trim()))
        .collect::<BTreeMap<_, _>>();
    let (Some(device), Some(id)) = (
        fields.get("drm-pdev").copied(),
        fields.get("drm-client-id").copied(),
    ) else {
        return;
    };
    for (key, value) in fields {
        let Some(engine) = key.strip_prefix("drm-engine-") else {
            continue;
        };
        let Some(ns) = value
            .strip_suffix(" ns")
            .and_then(|s| s.trim().parse::<u64>().ok())
        else {
            continue;
        };
        let entry = counters
            .entry((device.to_string(), id.to_string(), engine.into()))
            .or_default();
        *entry = (*entry).max(ns);
    }
}

fn counters(pid: u32) -> Result<Counters> {
    let mut values = Counters::new();
    let dir = format!("/proc/{pid}/fdinfo");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(values),
        Err(e) => return Err(format!("read_dir {dir}: {e}").into()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("readdir {dir}: {e}").into()),
        };
        match fs::read_to_string(entry.path()) {
            Ok(info) => collect(&mut values, &info),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("read {}: {e}", entry.path().display()).into()),
        }
    }
    Ok(values)
}
fn delta(before: Counters, after: &Counters) -> (EngineMs, &'static str) {
    if before.is_empty() && after.is_empty() {
        return (EngineMs::new(), "unavailable");
    }
    if before.keys().ne(after.keys()) {
        return (EngineMs::new(), "changed");
    }
    let mut result = EngineMs::new();
    for (key, start) in before {
        if let Some(ns) = after.get(&key).and_then(|end| end.checked_sub(start)) {
            *result.entry(key.0).or_default().entry(key.2).or_default() += ns as f64 / 1e6;
        } else {
            return (EngineMs::new(), "reset");
        }
    }
    (result, "complete")
}

#[derive(serde::Serialize)]
pub struct Observation {
    pub report: DiagnosisReport,
    sample_start_mono_ns: u64,
    sample_end_mono_ns: u64,
    sample_ms: f64,
    engine_status: BTreeMap<String, &'static str>,
    engine_ms: BTreeMap<String, EngineMs>,
    inventory: BTreeMap<String, PlaneInventory>,
    rejections_before: PlaneRejectionStats,
    rejections_after: PlaneRejectionStats,
}
impl Observation {
    pub fn emit(
        &self,
        session: &Session,
        mode: Mode,
        repetition: u32,
        phase: &str,
        details: Value,
    ) {
        let mut record = json!(self);
        record["schema_version"] = json!(2);
        record["mode"] = json!(mode);
        record["repetition"] = json!(repetition);
        record["phase"] = json!(phase);
        record["connector"] = json!(session.connector);
        record["geometry"] = json!(session.geometry);
        record["details"] = details;
        println!("{record}");
    }
}

fn validate(report: &DiagnosisReport) -> Result<()> {
    if report.dropped_events != 0 {
        return Err(Evidence::Incomplete(format!(
            "incomplete presentation trace, {} dropped events",
            report.dropped_events
        ))
        .into());
    }
    if report.submitted_by_path.values().sum::<u64>() != report.frames_submitted {
        return Err("inconsistent presentation counts".into());
    }
    Ok(())
}

// The client supplies a marker in its own units (commit, decode count or
// liveness). Each invocation measures exactly one interval.
pub fn sample<T>(
    session: &mut Session,
    seconds: u32,
    clients: &[(&str, u32)],
    mut marker: impl FnMut() -> Result<T>,
) -> Result<(Observation, T, T)> {
    session.check_environment()?;
    let before = session.frame()?;
    let pid = before.compositor_pid;
    let snapshot = || {
        std::iter::once(("compositor", pid))
            .chain(clients.iter().copied())
            .map(|(name, pid)| Ok((name, counters(pid)?)))
            .collect::<Result<Vec<_>>>()
    };
    let first = marker()?;
    let sample_start_mono_ns = tessera_wayland::monotonic_ns();
    let a = snapshot()?;
    let report = session.diagnose(seconds)?;
    let b = snapshot()?;
    let sample_end_mono_ns = tessera_wayland::monotonic_ns();
    if sample_start_mono_ns == 0 || sample_end_mono_ns <= sample_start_mono_ns {
        return Err(Evidence::Incomplete("invalid monotonic sample interval".into()).into());
    }
    let sample_ms = (sample_end_mono_ns - sample_start_mono_ns) as f64 / 1e6;
    let last = marker()?;
    let after = session.frame()?;
    if after.compositor_pid != pid {
        return Err("compositor changed during measurement".into());
    }
    validate(&report)?;
    session.check_environment()?;
    let mut engine_ms = BTreeMap::new();
    let mut engine_status = BTreeMap::new();
    for ((name, a), (_, b)) in a.into_iter().zip(b) {
        let (values, status) = delta(a, &b);
        engine_ms.insert(name.to_owned(), values);
        engine_status.insert(name.to_owned(), status);
    }
    Ok((
        Observation {
            report,
            sample_start_mono_ns,
            sample_end_mono_ns,
            sample_ms,
            engine_ms,
            engine_status,
            inventory: before.plane_inventory,
            rejections_before: before.plane_rejections,
            rejections_after: after.plane_rejections,
        },
        first,
        last,
    ))
}

#[test]
fn aliases_resets_and_disappearing_clients_are_not_double_counted() {
    let mut a = Counters::new();
    let mut b = Counters::new();
    for (snapshot, values) in [
        (&mut a, vec![(1, 4), (1, 5), (2, 8), (3, 20)]),
        (&mut b, vec![(1, 10), (2, 1), (4, 50)]),
    ] {
        for (id, n) in values {
            collect(
                snapshot,
                &format!("drm-pdev: dev\ndrm-client-id: {id}\ndrm-engine-render: {n} ns"),
            );
        }
    }
    assert_eq!(delta(a.clone(), &b), (EngineMs::new(), "changed"));
    a.retain(|key, _| key.1 != "3");
    b.retain(|key, _| key.1 != "4");
    assert_eq!(delta(a.clone(), &b), (EngineMs::new(), "reset"));
    a.retain(|key, _| key.1 == "1");
    b.retain(|key, _| key.1 == "1");
    let (values, status) = delta(a, &b);
    assert_eq!(status, "complete");
    assert_eq!(values["dev"]["render"], 5e-6);
    assert_eq!(delta(Counters::new(), &Counters::new()).1, "unavailable");
}

#[cfg(test)]
pub fn test_snapshot() -> tessera_telemetry::FlightSnapshot {
    use tessera_telemetry::{DiagnosticProfile, FlightEvent, FlightSnapshot, FramePathCode};
    let profile = DiagnosticProfile::DirectScanout;
    FlightSnapshot {
        lease_id: 1,
        facets: profile.facets(),
        started_mono_us: 0,
        snapshot_mono_us: 10,
        active: false,
        triggered: false,
        triggered_mono_us: None,
        dropped_events: 0,
        events: vec![FlightEvent::frame_submitted(
            1,
            2,
            3,
            FramePathCode::Composited,
        )],
    }
}

#[test]
fn trace_loss_and_inconsistent_counts_fail_the_interval() {
    use tessera_telemetry::{DiagnosticProfile, diagnose_snapshot};
    let mut report = diagnose_snapshot(DiagnosticProfile::DirectScanout, &test_snapshot());
    assert!(validate(&report).is_ok());
    report.dropped_events = 1;
    assert!(validate(&report).is_err());
    report.dropped_events = 0;
    report.frames_submitted += 1;
    assert!(validate(&report).is_err());
}
