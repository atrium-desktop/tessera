//! The scheduling delegation ships where the kernel can honour it (ADR-0280).
//!
//! `[INV-ARCH-174]` A per-unit `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` /
//! `LimitRTTIME` is only a ceiling *request*: the kernel clamps it to the hard
//! limit of the unit that starts the unit, and that is the systemd user
//! manager. The grant must therefore ship as a drop-in for `user@.service`, it
//! must carry every limit the compositor's own unit requests, and the two files
//! must not drift apart — a limit missing from either place is a silent,
//! desktop-wide stall under load. Likewise, cgroup v2 `MemoryLow` and
//! `CPUWeight` guardrails must propagate through the ancestor slices so the
//! kernel honours them (ADR-0280, ADR-0305, ADR-0306).
//!
//! The compositor's startup verification and the wording of its diagnostic are
//! unit-tested in `crates/tessera/src/runtime/sched/delegation.rs`; this suite
//! pins the shipped contract that verification reports against.

const UNIT: &str = "data/systemd/user/tessera.service.in";
const DROP_IN: &str = "data/systemd/system/user@.service.d/50-tessera-compositor-limits.conf";
const SESSION_SLICE_DROP_IN: &str = "data/systemd/user/session.slice.d/50-tessera-compositor.conf";
const MEMORY_LOW_CHAIN: [&str; 5] = [
    "data/systemd/system/user.slice.d/50-tessera-compositor-memory.conf",
    "data/systemd/system/user-.slice.d/50-tessera-compositor-memory.conf",
    DROP_IN,
    SESSION_SLICE_DROP_IN,
    UNIT,
];
const MEMORY_LOW_VALUE: &str = "256M";
const LIMITS: [(&str, &str); 4] = [
    ("LimitRTPRIO", "50"),
    ("LimitNICE", "-15"),
    ("LimitMEMLOCK", "512M"),
    ("LimitRTTIME", "2000000"),
];
const SESSION_GUARDRAILS: [(&str, &str); 4] = [
    ("Slice", "session.slice"),
    ("CPUWeight", "1000"),
    ("MemoryLow", "256M"),
    ("ManagedOOMPreference", "omit"),
];
const LIFECYCLE_HOOKS: [(&str, &str); 4] = [
    ("PropagatesStopTo", "graphical-session.target"),
    ("OnSuccess", "tessera-shutdown.target"),
    ("OnFailure", "tessera-shutdown.target"),
    (
        "ExecStopPost",
        "-/usr/bin/systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XDG_SESSION_TYPE XDG_CURRENT_DESKTOP",
    ),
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
        DROP_IN.starts_with("data/systemd/system/"),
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
    // `user@.service` does not delegate the `io` cgroup v2 controller by
    // default, so `IOWeight=` on a user unit is a silent no-op (ADR-0306).
    assert_eq!(
        setting(&unit, "IOWeight"),
        None,
        "{UNIT} must not declare decorative IOWeight without delegated io controller"
    );
    // cgroup v2 evaluates `cpu.weight` only among siblings of the same parent,
    // so `session.slice` itself must carry `CPUWeight=1000` to beat `app.slice`.
    let session_slice = read(SESSION_SLICE_DROP_IN);
    assert_eq!(
        setting(&session_slice, "CPUWeight").as_deref(),
        Some("1000"),
        "{SESSION_SLICE_DROP_IN} must declare CPUWeight=1000 so session.slice beats sibling app.slice"
    );
}

#[test]
fn test_inv_arch_174_the_unit_tears_down_graphical_session_on_exit() {
    let unit = read(UNIT);
    for (key, value) in LIFECYCLE_HOOKS {
        assert_eq!(
            setting(&unit, key).as_deref(),
            Some(value),
            "{UNIT} must declare {key}={value} so direct `systemctl --user start tessera.service` exits cleanly"
        );
    }
}

#[test]
fn test_inv_arch_174_memory_low_propagates_across_the_entire_cgroup_v2_ancestor_chain() {
    // In cgroup v2, `memory.low` is clamped to the minimum across every
    // ancestor (`user.slice` -> `user-.slice` -> `user@.service` ->
    // `session.slice` -> `tessera.service`, ADR-0305). Dropping any link
    // silently clamps the compositor's reclaim floor to zero.
    for path in MEMORY_LOW_CHAIN {
        let content = read(path);
        assert_eq!(
            setting(&content, "MemoryLow").as_deref(),
            Some(MEMORY_LOW_VALUE),
            "{path} must declare MemoryLow={MEMORY_LOW_VALUE} so cgroup v2 memory protection is not clamped to 0"
        );
    }
}

#[test]
fn test_inv_arch_174_the_unit_template_parameterizes_exec_start() {
    let unit = read(UNIT);
    assert_eq!(
        setting(&unit, "ExecStart").as_deref(),
        Some("@bindir@/tessera"),
        "{UNIT} must parameterize ExecStart with @bindir@ instead of hardcoding /usr/bin"
    );
}

#[test]
fn test_inv_arch_174_units_never_grant_ambient_capabilities_to_user_sessions() {
    // `AmbientCapabilities=CAP_SYS_NICE` fails with EPERM on unprivileged
    // `systemd --user` units and leaks privilege to every user app / breaks
    // `bwrap` if placed on `user@.service` (ADR-0305).
    for path in [UNIT, DROP_IN] {
        let content = read(path);
        assert_eq!(
            setting(&content, "AmbientCapabilities"),
            None,
            "{path} must not declare AmbientCapabilities; use `setcap cap_sys_nice+ep` on the binary instead"
        );
    }
}
