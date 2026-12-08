//! The scheduling delegation ships where the kernel can honour it (ADR-0280).
//!
//! `[INV-ARCH-174]` A per-unit `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` is
//! only a ceiling *request*: the kernel clamps it to the hard limit of the unit
//! that starts the unit, and that is the systemd user manager. The grant must
//! therefore ship as a drop-in for `user@.service`, it must carry every limit
//! the compositor's own unit requests, and the two files must not drift apart —
//! a limit missing from either place is a silent, desktop-wide stall under load.
//!
//! The compositor's startup verification and the wording of its diagnostic are
//! unit-tested in `crates/tessera/src/runtime/sched/delegation.rs`; this suite
//! pins the shipped contract that verification reports against.

const UNIT: &str = "system/lib/systemd/user/tessera.service";
const DROP_IN: &str = "system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf";
const LIMITS: [(&str, &str); 3] = [
    ("LimitRTPRIO", "50"),
    ("LimitNICE", "-15"),
    ("LimitMEMLOCK", "infinity"),
];
const SESSION_GUARDRAILS: [(&str, &str); 5] = [
    ("Slice", "session.slice"),
    ("CPUWeight", "1000"),
    ("IOWeight", "1000"),
    ("MemoryLow", "256M"),
    ("ManagedOOMPreference", "omit"),
];

fn read(relative: &str) -> String {
    let path = crate::common::workspace_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

/// One `Key=Value` assignment from a unit file, ignoring comments.
fn setting(unit: &str, key: &str) -> Option<String> {
    unit.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#') && !line.starts_with(';'))
        .filter_map(|line| line.split_once('='))
        .find(|(name, _)| name.trim() == key)
        .map(|(_, value)| value.trim().to_owned())
}

#[test]
fn test_inv_arch_174_the_user_manager_drop_in_grants_every_limit_the_compositor_requests() {
    let drop_in = read(DROP_IN);
    let unit = read(UNIT);
    for (key, value) in LIMITS {
        assert_eq!(
            setting(&drop_in, key).as_deref(),
            Some(value),
            "{DROP_IN} must grant {key}={value}; a per-unit limit cannot exceed the user \
             manager's hard limits"
        );
        assert_eq!(
            setting(&unit, key).as_deref(),
            Some(value),
            "{UNIT} must keep requesting {key}={value} next to the code that relies on it"
        );
    }
}

#[test]
fn test_inv_arch_174_the_delegation_attaches_to_the_vendor_system_unit() {
    // A drop-in under the *user* unit search path never loads, and one owned by
    // the package under `/etc` would shadow the administrator's own overrides.
    assert!(
        DROP_IN.starts_with("system/lib/systemd/system/"),
        "the delegation is a system-unit drop-in, not a user-unit one"
    );
    assert!(
        DROP_IN.contains("user@.service.d/"),
        "the delegation must attach to the user manager template"
    );
}

#[test]
fn test_inv_arch_174_the_unit_explains_that_it_only_requests_the_limits() {
    // The comment is load-bearing: without it the next reader "fixes" a
    // delegation problem by editing the unit, which cannot work (ADR-0280).
    let unit = read(UNIT);
    assert!(
        unit.contains("user@.service.d/50-tessera-compositor-limits.conf"),
        "{UNIT} must point at the drop-in that actually grants the limits"
    );
}

#[test]
fn test_inv_arch_174_the_unit_declares_session_cgroup_guardrails() {
    let unit = read(UNIT);
    for (key, value) in SESSION_GUARDRAILS {
        assert_eq!(
            setting(&unit, key).as_deref(),
            Some(value),
            "{UNIT} must declare {key}={value} so app.slice workloads cannot starve the compositor"
        );
    }
}
