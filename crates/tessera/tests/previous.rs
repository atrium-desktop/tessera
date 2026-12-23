#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Exercise argv, socket bypass and journal collection in a separate process.
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn previous_without_a_session() {
    let dir = std::env::temp_dir().join(format!("tessera-previous-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let journal = dir.join("journalctl");
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap()
        .trim()
        .replace('-', "");
    let fixture = include_str!("../../tessera-control/src/previous/fixtures/incident.jsonl")
        .replace("\"boot\"", &format!("\"{boot}\""));
    fs::write(dir.join("journal"), fixture).unwrap();
    fs::write(
        &journal,
        r#"#!/bin/sh
case "$*" in
  *USER_UNIT=tessera.service*'_COMM=systemd'*) /usr/bin/grep '"USER_UNIT"' journal ;;
  *_SYSTEMD_USER_UNIT=tessera.service*) /usr/bin/grep '"_SYSTEMD_USER_UNIT"' journal ;;
  *-k*) echo 'Permission denied' >&2; exit 1 ;;
  *) exit 0 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .env_clear()
            .env("PATH", &dir)
            .env("XDG_STATE_HOME", &dir)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let report: Value = serde_json::from_str(&run(&["--json", "doctor", "--previous"])).unwrap();
    assert_eq!(report["pid"], 1910);
    assert_eq!(report["cause"], "unknown_sigkill");
    assert_eq!(report["sources"]["kernel"], "permission_denied");
    assert_eq!(report["sources"]["oomd"], "zero");
    assert!(run(&["doctor", "--previous"]).contains("SIGKILL"));
    fs::write(
        dir.join("pressure.json"),
        serde_json::json!({
            "boot_id":boot,"pid":1910,"invocation_id":"first",
            "host_pressure_window_us":[16888000000_u64,17488000000_u64]
        })
        .to_string(),
    )
    .unwrap();
    let observed = run(&["doctor", "--previous", "--evidence", "pressure.json"]);
    assert!(observed.contains("host_pressure_window_spans_restart"));
    assert!(observed.contains("unknown_sigkill"));
    fs::remove_file(journal).unwrap();
    assert!(run(&["doctor", "--previous"]).contains("manager: unavailable"));
    fs::remove_dir_all(dir).unwrap();
}
