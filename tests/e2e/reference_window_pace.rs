//! Drive the same shm binary used on VT2, one presentation at a time.
//! The oracle reads pixels from the compositor and does not use client logs.
use std::fs;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::poll::wait_until;
use serde_json::Value;
use tessera_desktop::output::{OutputGeometry, OutputMode};
use tessera_wayland::{PresentedSurfaces, Server};

use super::pace_client::Probe;

fn picture(server: &Server) -> Option<(usize, u64, usize)> {
    let frames = server.toplevel_frames();
    let [f] = frames.as_slice() else { return None };
    assert_eq!((f.width, f.height), (256, 128));
    let mut number = 0;
    for bit in 0..20 {
        let pixel = 4 * (60 * f.width as usize + 18 + 10 * bit);
        match f.pixels[pixel..pixel + 3] {
            [255, 255, 255] => number |= 1 << bit,
            [0, 0, 0] => (),
            ref rgb => panic!("invalid frame marker at bit {bit}: {rgb:?}"),
        }
    }
    Some((f.id, f.generation, number))
}

fn start(work: &Path, count: usize) -> (Server, Probe, PathBuf) {
    let trace = work.join("client.jsonl");
    let mut server = Server::new_without_listener().unwrap();
    server.set_output_geometry(OutputGeometry {
        mode: OutputMode {
            width: 640,
            height: 480,
            refresh_mhz: 120_000,
        },
        ..Default::default()
    });
    let socket = OwnedFd::from(server.connect_client().unwrap());
    let child = Probe(
        Command::new(env!("CARGO_BIN_EXE_tessera-window-pace"))
            .args(["--frames", &count.to_string()])
            .env("WAYLAND_SOCKET", "0")
            .env_remove("WAYLAND_DISPLAY")
            .env("XDG_RUNTIME_DIR", work)
            .stdin(Stdio::from(socket))
            .stdout(fs::File::create(&trace).unwrap())
            .stderr(fs::File::create(work.join("client.stderr")).unwrap())
            .spawn()
            .unwrap(),
    );
    (server, child, trace)
}

fn records(trace: &Path) -> Vec<Value> {
    fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn numbered_pixels_follow_visible_callbacks_through_final_feedback() {
    const COUNT: usize = 18; // Cross four bit boundaries and reuse the buffer pool.
    // Run the production logger in a private process. Setting its global
    // filter or redirecting stderr in the suite would race unrelated tests.
    const WORK: &str = "TESSERA_TEST_WINDOW_PACE_DIR";
    if let Some(work) = std::env::var_os(WORK) {
        tessera_env::init("warn");
        drive_numbered_pixels(Path::new(&work), COUNT);
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let trace = work.path().join("compositor.log");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "reference_window_pace::numbered_pixels_follow_visible_callbacks_through_final_feedback", "--nocapture"])
        .env(WORK, work.path())
        .env("RUST_LOG", "warn,tessera::app_frame=trace,tessera::scanout=trace")
        .env("TESSERA_LOG_FORMAT", "json")
        .stderr(fs::File::create(&trace).unwrap())
        .output().unwrap();
    assert!(
        child.status.success(),
        "{}",
        fs::read_to_string(&trace).unwrap()
    );
    let result = Command::new("python3")
        .arg("-B")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/analyze-window-pace.py"))
        .arg(trace)
        .arg("--reference")
        .arg(work.path().join("client.jsonl"))
        .args(["--wayland-only", "--refresh-mhz", "120000"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let summary: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(summary["scope"], "wayland");
    assert_eq!(summary["frames"], COUNT);
}

fn drive_numbered_pixels(work: &Path, count: usize) {
    let (mut server, mut child, _) = start(work, count);
    let start_ms = server.monotonic_ms();
    let mut generation = None;
    for expected in 1..=count {
        let mut sampled = None;
        assert!(
            wait_until(Duration::from_secs(3), || {
                server.dispatch();
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "client exited before frame {expected}: {}",
                    fs::read_to_string(work.join("client.stderr")).unwrap()
                );
                sampled = picture(&server);
                sampled.is_some_and(|(_, g, _)| Some(g) != generation)
            }),
            "missing frame {expected}"
        );
        let (surface, next_generation, number) = sampled.unwrap();
        assert_eq!(number, expected);
        generation = Some(next_generation);
        if expected == 5 {
            // Dispatch the socket while withholding feedback and callback.
            // The previous pixels and generation must persist across polls.
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(1));
                server.dispatch();
                assert_eq!(picture(&server), sampled);
            }
        }
        server.acknowledge_presented_surface_damage([&surface], false);
        let callbacks = server.send_frame_callbacks(
            start_ms.wrapping_add((expected * 1000 / 120) as u32),
            PresentedSurfaces::Sampled {
                ids: &[surface],
                drew_preview_sources: false,
            },
        );
        assert_eq!(callbacks, usize::from(expected < count));
        server.release_retired_buffers_on_outputs(None, &[]);
    }
    assert!(
        wait_until(Duration::from_secs(3), || {
            server.dispatch();
            child.0.try_wait().unwrap().is_some_and(|s| {
                assert!(s.success());
                true
            })
        }),
        "client did not finish after its final presentation"
    );
}

#[test]
fn a_disconnect_preserves_the_outstanding_commit() {
    let work = tempfile::tempdir().unwrap();
    let (mut server, mut child, trace) = start(work.path(), 8);
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        picture(&server).is_some_and(|(_, _, n)| n == 1)
    }));
    // The same interruption used by the VT runner on timeout. No callback or
    // feedback has been delivered for the outstanding first picture.
    drop(server);
    assert!(wait_until(Duration::from_secs(3), || child
        .0
        .try_wait()
        .unwrap()
        .is_some()));
    assert!(!child.0.wait().unwrap().success());
    let rows = records(&trace);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["frames"], 8);
    assert_eq!(rows[0]["submitted"], 1);
    assert_eq!(rows[0]["completed"], 0);
    assert_eq!(rows[1]["serial"], 1);
    assert!(rows[1]["commit_ns"].is_u64());
    assert!(rows[1]["received_ns"].is_null());
}
