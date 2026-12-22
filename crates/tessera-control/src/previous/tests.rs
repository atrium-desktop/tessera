use super::*;
use serde_json::json;
fn rows(s: &str) -> Vec<Value> {
    s.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn incident() -> Vec<Value> {
    rows(include_str!("fixtures/incident.jsonl"))
}
fn rapid() -> Vec<Value> {
    rows(include_str!("fixtures/rapid.jsonl"))
}
fn trace() -> Evidence {
    serde_json::from_value(json!({"boot_id":"boot","invocation_id":"first","pid":1910,"signal_us":17418871000_u64,"signal":9})).unwrap()
}
#[test]
fn restart_does_not_change_exit() {
    let rows = incident();
    for n in [5, 7] {
        let mut report = select("boot", &rows[..n]).unwrap();
        let mut extra = trace();
        extra.host_pressure_window_us = Some([16888000000, 17488000000]);
        classify(&mut report, &rows, Some(&extra));
        assert_eq!(
            report
                .observations
                .contains("host_pressure_window_spans_restart"),
            n == 7
        );
        assert_eq!(report.pid, Some(1910));
        assert_eq!(report.termination.signal.as_deref(), Some("SIGKILL"));
        assert_eq!(report.termination.unit_result.as_deref(), Some("signal"));
        assert_eq!(report.cause, "unknown_sigkill");
        assert_eq!(report.confidence, "unknown");
        assert!(report.missing_evidence.contains("signal_origin"));
        assert!(render(&report, false).unwrap().contains("PID 1910"));
        let j: Value = serde_json::from_str(&render(&report, true).unwrap()).unwrap();
        assert_eq!(j["pid"], 1910);
    }
}
#[test]
fn normal_logout_reused_pid_and_missing_ids() {
    let mut rows = rapid();
    rows[4]["MESSAGE"] = json!("sched[frame]: SIGXCPU demoted frame thread to SCHED_OTHER");
    let mut r = select("boot", &rows).unwrap();
    classify(&mut r, &rows, None);
    assert_eq!(r.invocation_id, "b");
    assert_eq!(r.termination.unit_result.as_deref(), Some("stopped"));
    assert_eq!(r.start_us, 13);
    assert!(r.observations.contains("sigxcpu_demoted"));
    assert_eq!(r.cause, "unknown");
    assert!(select("other", &rows).is_err());
    rows[3]["USER_INVOCATION_ID"] = Value::Null;
    assert_eq!(select("boot", &rows).unwrap().invocation_id, "b");
    rows[4]["_SYSTEMD_INVOCATION_ID"] = Value::Null;
    assert_eq!(select("boot", &rows).err(), Some("ambiguous_invocation"));
    let mut overlap = rapid();
    overlap.remove(2);
    assert_eq!(select("boot", &overlap).err(), Some("ambiguous_invocation"));
}
#[test]
fn victim_and_signal_identity_required() {
    let mut rows = incident();
    rows[1]["PROCESS_START_TICKS"] = json!("123");
    rows[1]["_SYSTEMD_CGROUP"] = json!("/user/tessera.service/host");
    let check = |extra: Option<&Evidence>, messages: &[Value], cause: &str| {
        let mut report = select("boot", &rows).unwrap();
        classify(&mut report, messages, extra);
        assert_eq!(report.cause, cause);
        assert_eq!(
            report.confidence,
            if cause == "unknown_sigkill" {
                "unknown"
            } else {
                "confirmed"
            }
        );
    };
    let kernel = |msg: &str| json!({"_BOOT_ID":"boot","__MONOTONIC_TIMESTAMP":"17418871000","_TRANSPORT":"kernel","MESSAGE":msg});
    let victim = kernel("Out of memory: Killed process 1910 (tessera) total-vm:0kB");
    check(None, std::slice::from_ref(&victim), "kernel_oom");
    check(
        None,
        &[kernel(
            "Memory cgroup out of memory: Killed process 1910 (tessera)",
        )],
        "cgroup_oom",
    );
    check(
        None,
        &[kernel("Out of memory: Killed process 1911 (helper)")],
        "unknown_sigkill",
    );
    check(
        None,
        &[kernel("memory.events oom_kill 1")],
        "unknown_sigkill",
    );
    check(
        None,
        &[
            json!({"_BOOT_ID":"boot","__MONOTONIC_TIMESTAMP":"17418871000","_SYSTEMD_UNIT":"systemd-oomd.service","MESSAGE":"Killed /user/tessera.service due to memory pressure"}),
        ],
        "userspace_oom",
    );
    let mut e = trace();
    e.realtime_hard_limit = Some(true);
    check(Some(&e), &[], "realtime_limit");
    check(Some(&e), &[victim], "unknown_sigkill");
    e.realtime_hard_limit = None;
    e.sender_pid = Some(42);
    check(Some(&e), &[], "external_signal");
    e.sender_comm = Some("systemd-oomd".into());
    check(Some(&e), &[], "userspace_oom");
    e.start_ticks = Some(42);
    check(Some(&e), &[], "unknown_sigkill");
    e.start_ticks = None;
    e.signal_us = Some(1);
    check(Some(&e), &[], "unknown_sigkill");
}
#[test]
fn limits_preserve_units() {
    let old = watchdog("(soft=500ms, hard=1000ms, SIGXCPU graceful demotion)").unwrap();
    assert_eq!(old.hard_us, 1_000_000);
    assert_eq!(old.inherited_soft_us, None);
    let new = watchdog(
        "(soft=500000us, hard=1000000us, inherited_soft=2000000us, inherited_hard=2000000us)",
    )
    .unwrap();
    assert_eq!(new.soft_us, 500000);
    assert_eq!(new.inherited_hard_us, Some(2000000));
}

#[test]
fn gpu_observations_require_explicit_session_and_stall() {
    let mut report = select("boot", &incident()).unwrap();
    let driver = |msg: &str| json!({"_BOOT_ID":"boot","__MONOTONIC_TIMESTAMP":"17380000000","_TRANSPORT":"kernel","MESSAGE":msg});
    observe_gpu(
        &mut report,
        &[
            driver("GPU reset in tessera [1911]"),
            driver("GPU reset in other-tessera [1910]"),
            driver("ring gfx timeout"),
        ],
    );
    assert!(report.observations.is_empty());
    observe_gpu(
        &mut report,
        &[
            driver("GPU reset in tessera [1910]"),
            driver("ring gfx timeout in tessera [1910]"),
        ],
    );
    assert_eq!(report.observations.len(), 2);
}

#[test]
fn demotion_error_is_only_a_hypothesis() {
    let mut rows = incident();
    let mut watchdog = rows[1].clone();
    watchdog["MESSAGE"] = json!("installed RLIMIT_RTTIME watchdog (soft=500ms, hard=1000ms)");
    rows.push(watchdog);
    rows[1]["MESSAGE"] = json!("SIGXCPU failed to demote frame thread");
    let mut report = select("boot", &rows).unwrap();
    classify(&mut report, &rows, None);
    assert_eq!(report.cause, "unknown_sigkill");
    assert_eq!(report.hypotheses[0].confidence, "suspected");
}
