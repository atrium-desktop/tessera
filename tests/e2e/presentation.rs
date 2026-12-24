//! Exercise the same transition timeline as the optional physical probe.
//! No media player, DRM card, video file or Python extension is required.
use crate::common::driver::{AutomationBackend, DesktopDriver, DriverConfig, ManagedChild};
use std::{process::Command, time::Duration};

fn exercise(mode: &str, layout: &str, desktop: Option<&DesktopDriver>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera-presentation"));
    cmd.args([mode, "--layout", layout]);
    if let Some(desktop) = desktop {
        cmd.arg("--socket")
            .arg(desktop.ipc_socket())
            .arg("--display")
            .arg(desktop.runtime_dir().join(desktop.wayland_display()))
            .args([
                "--expect-path",
                "composited",
                "--covered-path",
                "composited",
            ]);
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    cmd.stderr(log.reopen().unwrap());
    let result = ManagedChild::output(&mut cmd, Duration::from_secs(45));
    let stderr = std::fs::read_to_string(log.path()).unwrap();
    let output = result.unwrap_or_else(|err| panic!("{err}: {stderr}"));
    let verdict: serde_json::Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
    assert_eq!(verdict["status"], "PASS");
    assert_eq!(verdict["mode"], mode);
    assert_eq!(
        verdict["session"],
        if desktop.is_some() {
            "borrowed"
        } else {
            "headless"
        }
    );
    assert_eq!(verdict["power"].is_object(), mode == "bench");
    let records = String::from_utf8(output).unwrap();
    let mut lines = records.lines();
    let mut previous_end = 0;
    let mapped = (mode == "bench").then_some("mapped");
    for phase in mapped
        .into_iter()
        .chain(["clear", "opaque", "alpha", "restored"])
    {
        let row: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(row["schema_version"], 2);
        let start = row["sample_start_mono_ns"].as_u64().unwrap();
        let end = row["sample_end_mono_ns"].as_u64().unwrap();
        assert!(previous_end < start && start < end);
        previous_end = end;
        assert!((row["sample_ms"].as_f64().unwrap() - (end - start) as f64 / 1e6).abs() < 1e-6);
        assert!(!row["connector"].as_str().unwrap().is_empty());
        assert!(row["engine_status"]["compositor"].is_string());
        assert_eq!(row["mode"], mode);
        assert_eq!(row["details"]["scene"]["layout"], layout);
        assert_eq!(row["details"]["scene"]["format"], "shm");
        assert_eq!(row["phase"], phase);
        assert_eq!(row["report"]["dropped_events"], 0);
        assert_eq!(row["report"]["triggered"], false);
        assert_eq!(row["report"]["profile"], "pacing");
        assert_eq!(row["report"]["duration_ms"], 1000);
        assert_eq!(
            row["details"]["commits"].as_u64().unwrap() == 0,
            phase == "mapped"
        );
    }
    assert!(lines.next().is_none());
}

#[test]
fn bench_separates_stationary_mapping_from_playback() {
    exercise("bench", "child", None);
}

#[test]
fn synchronized_video_and_controls_survive_capture_and_remapping() {
    exercise("test", "child", None);
}

#[test]
fn full_size_child_on_transparent_root() {
    exercise("test", "layer", None);
}

#[test]
fn cropped_child_respects_source_and_parent_boundaries() {
    exercise("test", "cropped", None);
}

#[test]
fn demo_leaves_the_borrowed_desktop_running() {
    let mut desktop = DesktopDriver::spawn_isolated(DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "1280x720@60@1.0".into(),
        pace: Duration::ZERO,
    })
    .unwrap();
    exercise("demo", "child", Some(&desktop));
    desktop.frame_stats().unwrap();
    exercise("test", "root", Some(&desktop));
    desktop.check_presentation().unwrap();
    desktop.quit().unwrap();
}

#[test]
fn absent_optional_browser_skips_but_invalid_requests_fail() {
    let dir = tempfile::tempdir().unwrap();
    for (args, code, status) in [
        (vec!["chrome", "--browser", "./missing"], 77, "SKIP"),
        (vec!["test", "--browser", "./missing"], 1, "FAIL"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera-presentation"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.stdout.is_empty());
        assert_eq!(output.status.code(), Some(code));
        let summary: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(summary["status"], status);
        assert!(summary["reason"].is_string());
    }
}
